"""Tests of release-files.py and of the release workflow without macOS (#1958): python3 -m unittest discover -s .github/scripts -p 'test_*.py'"""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest

HERE = pathlib.Path(__file__).parent
SCRIPT = HERE / "release-files.py"
WORKFLOW = (HERE.parent / "workflows" / "release.yml").read_text()

LINUX = [f"tripletrail-1.2.3-{arch}-unknown-linux-gnu.tar.gz" for arch in ("x86_64", "aarch64")]
WINDOWS = ["tripletrail-1.2.3-x86_64-pc-windows-msvc.zip"]
MACOS = [f"tripletrail-1.2.3-{arch}-apple-darwin.tar.gz" for arch in ("aarch64", "x86_64")]


def job(name):
    """The text of a job of the workflow."""
    return re.search(rf"^  {name}:\n(.*?)(?=^  \S|\Z)", WORKFLOW, re.M | re.S)[1]


def step(job_name, name):
    """The `run` script of a job's step."""
    found = re.search(rf"^      - name: {re.escape(name)}\n(.*?)(?=^      (?:-|#) |\Z)", job(job_name), re.M | re.S)
    return textwrap.dedent(re.search(r"^        run: \|\n((?:          .*\n|\n)+)", found[1], re.M)[1])


def runs(job_name, results, event="push", cancelled=False):
    """Whether the job runs, by its `if`, when the jobs before it ended as `results` says."""
    condition = " ".join(re.search(r"^    if: >-\n((?:      .*\n)+)", job(job_name), re.M)[1].split())
    condition = re.sub(r"needs\.([\w-]+)\.result", lambda m: repr(results.get(m[1], "success")), condition)
    condition = re.sub(r"vars\.\w+", "'true'", condition)
    condition = condition.replace("needs.check.outputs.version", "'1.2.3'")
    condition = condition.replace("github.event_name", repr(event)).replace("cancelled()", str(cancelled))
    condition = re.sub(r"contains\((.*?), (.*?)\)", r"(\2 in \1)", condition)
    condition = re.sub(r"!(?!=)", " not ", condition).replace("&&", "and").replace("||", "or")
    return eval(condition.strip(), {"__builtins__": {}})  # noqa: S307 (the repository's own workflow)


class Conditions(unittest.TestCase):
    AFTER = ("upgrade-fixture", "publish-pypi", "publish-npm")

    def test_a_release_goes_ahead_when_macos_got_no_machine(self):
        for macos in ("success", "cancelled"):
            self.assertTrue(runs("release", {"macos": macos}))
        for name in self.AFTER:
            self.assertTrue(runs(name, {"macos": "cancelled", "python-wheels": "cancelled"}), name)

    def test_a_build_that_fails_stops_it(self):
        for broken in ({"macos": "failure"}, {"macos": "skipped"}, {"windows": "failure"},
                       {"windows": "cancelled"}, {"linux": "failure"}, {"linux": "cancelled"}, {"check": "failure"}):
            self.assertFalse(runs("release", broken), broken)
        for name in self.AFTER:
            for release in ("skipped", "failure", "cancelled"):
                self.assertFalse(runs(name, {"release": release}), (name, release))

    def test_a_cancelled_run_never_publishes(self):
        for results in ({}, {"macos": "cancelled"}):
            for name in ("release", *self.AFTER):
                self.assertFalse(runs(name, results, cancelled=True), (name, results))

    def test_a_dry_run_publishes_nothing_and_may_leave_platforms_out(self):
        self.assertTrue(runs("release", {"macos": "skipped", "windows": "skipped"}, "workflow_dispatch"))
        for name in ("publish-pypi", "publish-npm"):
            self.assertFalse(runs(name, {}, "workflow_dispatch"), name)


class Steps(unittest.TestCase):
    """The workflow's own steps, with `gh` and `npm` that keep their state in files."""

    GH = """
        import json, os, pathlib, subprocess, sys
        args, state = sys.argv[1:], pathlib.Path(os.environ["STATE"])
        release = json.loads(state.read_text()) if state.exists() else None
        def value(flag):
            return args[args.index(flag) + 1]
        if args[0] == "api":
            assert args[1] == "repos/o/r/actions/runs/7/attempts/2/jobs?per_page=100", args[1]
            jq = ["jq", "-r", value("--jq")]
            sys.exit(subprocess.run(jq, input=os.environ["JOBS"], text=True).returncode)
        if args[:2] == ["pr", "list"]:
            print(os.environ.get("OPEN_PR", ""))
            sys.exit()
        if args[:2] == ["release", "view"]:
            if release is None:
                sys.exit(1)
            print(release["body"])
            sys.exit()
        files = [pathlib.Path(a).name for a in args if a.startswith("dist/")]
        if args[:2] == ["release", "create"]:
            release = {"files": [], "edits": 0}
        if args[:2] == ["release", "edit"]:
            release["edits"] += 1
        release["files"] = sorted({*release["files"], *files})
        if "--notes-file" in args:
            with open(value("--notes-file"), newline="") as f:
                release["body"] = f.read()
        release["prerelease"] = release.get("prerelease", False) or "--prerelease" in args
        state.write_text(json.dumps(release))
    """

    NPM = """
        import os, sys
        with open(os.environ["STATE"], "a") as f:
            f.write(" ".join(sys.argv[1:]) + "\\n")
        if sys.argv[1] == "view":
            if os.environ["ON_NPM"] not in sys.argv[2]:
                sys.exit("npm error code E404")
            print(os.environ["ON_NPM"])
    """

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = pathlib.Path(folder.name)
        self.state = self.root / "state"
        scripts = self.root / ".github" / "scripts"
        scripts.mkdir(parents=True)
        for script in (SCRIPT, HERE / "upgrade-fixtures.sh"):
            shutil.copy(script, scripts)
        (self.root / "bin").mkdir()
        for name, code in (("gh", self.GH), ("npm", self.NPM)):
            path = self.root / "bin" / name
            path.write_text(f"#!{sys.executable}\n{textwrap.dedent(code)}")
            path.chmod(0o755)
        (self.root / "notes.md").write_text("The notes.\n")

    def run_step(self, job_name, name, version="1.2.3", **env):
        env = {
            "PATH": f"{self.root / 'bin'}:{os.environ['PATH']}", "STATE": str(self.state), "VERSION": version,
            "GITHUB_REF_NAME": f"v{version}", "GITHUB_REPOSITORY": "o/r", "GITHUB_OUTPUT": str(self.root / "output"), **env,
        }
        # As GitHub runs a step without a `shell`.
        return subprocess.run([shutil.which("bash"), "-e", "-c", step(job_name, name)],
                              cwd=self.root, env=env, capture_output=True, text=True)

    def publish(self, files, version="1.2.3"):
        shutil.rmtree(self.root / "dist", ignore_errors=True)
        (self.root / "dist").mkdir()
        for file in files:
            (self.root / "dist" / file.replace("1.2.3", version)).write_text("")
        missing = self.run_step("release", "Files that are missing", version)
        if missing.returncode == 0:
            done = self.run_step("release", "Publish the release", version)
            self.assertEqual(done.returncode, 0, done.stderr)
        return missing

    def release(self):
        return json.loads(self.state.read_text())

    def test_the_missing_files_are_named_and_a_second_run_adds_them(self):
        log = self.publish(LINUX + WINDOWS).stdout
        body = self.release()["body"]
        for file in MACOS:
            self.assertIn(f"::{file}: GitHub had no macOS machine", log)
            self.assertIn(f"> - `{file}`\n", body)
        self.assertEqual(log.count("::warning"), 2)
        self.assertTrue(body.endswith("\n\nThe notes.\n"), body)

        self.assertEqual(self.publish(LINUX + WINDOWS + MACOS).stdout, "")
        self.assertEqual(self.release()["body"].strip(), "The notes.")
        self.assertEqual(self.release()["files"], sorted(LINUX + WINDOWS + MACOS))

    def test_one_missing_file_is_named_alone(self):
        self.publish(LINUX + WINDOWS + MACOS[:1])
        self.assertIn(MACOS[1], self.release()["body"])
        self.assertNotIn(MACOS[0], self.release()["body"])

    def test_a_text_written_on_github_stays(self):
        text = "Written by hand.\r\n\r\nTwo lines."
        self.state.write_text(json.dumps({"files": [], "edits": 0, "body": text}))
        self.publish(LINUX + WINDOWS)
        self.publish(LINUX + WINDOWS)
        self.assertEqual(self.release()["body"].count("follow later"), 1)
        self.assertIn("Written by hand.", self.release()["body"])
        self.publish(LINUX + WINDOWS + MACOS)
        self.assertEqual(self.release()["body"].split(), text.split())

    def test_a_complete_release_is_as_before(self):
        self.publish(LINUX + WINDOWS + MACOS, "1.2.3-rc.1")
        self.assertEqual(self.release()["body"], "The notes.\n")
        self.assertTrue(self.release()["prerelease"])
        # One made on GitHub's page without a text gets the notes, one with a text is not edited.
        for text, edits in (("", 1), ("Mine.", 0)):
            self.state.write_text(json.dumps({"files": [], "edits": 0, "body": text}))
            self.publish(LINUX + WINDOWS + MACOS)
            self.assertEqual(self.release()["edits"], edits, text)
            self.assertEqual(self.release()["body"].strip(), text or "The notes.")

    def test_no_release_without_linux_or_windows(self):
        for file in LINUX + WINDOWS:
            done = self.publish([f for f in LINUX + WINDOWS + MACOS if f != file])
            self.assertEqual(done.returncode, 1)
            self.assertIn(f"::error::{file} was not built", done.stderr)
            self.assertFalse(self.state.exists())

    def test_a_macos_build_that_ran_out_of_time_stops_the_release(self):
        """GitHub cancels it as it cancels a job without a machine; the jobs as its API lists them."""
        steps = [{"name": "Set up job"}, {"name": "Build"}]
        linux = {"name": "linux", "runner_id": 8, "steps": steps}
        for macos, goes_on in (
            ([{"name": "macos", "runner_id": 0, "steps": []}], True),
            ([{"name": "macos", "runner_id": None, "steps": []}], True),
            ([{"name": "macos", "runner_id": 9, "steps": steps}], False),
            ([{"name": "macos", "runner_id": 9, "steps": []}], False),
            ([], False),
        ):
            done = self.run_step("release", "macOS got no machine", GITHUB_RUN_ID="7", GITHUB_RUN_ATTEMPT="2",
                                 JOBS=json.dumps({"jobs": [linux, *macos]}))
            self.assertEqual(done.returncode == 0, goes_on, (macos, done.stdout, done.stderr))
            self.assertEqual("::error title=No release::The job macos" in done.stdout, not goes_on)
        # Before anything is published, and only when the macOS job was cancelled.
        release = job("release")
        self.assertLess(release.index("macOS got no machine"), release.index("Publish the release"))
        self.assertIn("name: macOS got no machine\n        if: github.event_name == 'push' && needs.macos.result == 'cancelled'\n", release)

    def test_the_wheels_that_are_missing_are_named(self):
        dist = self.root / "dist"
        dist.mkdir()
        for tag in ("manylinux_2_28_x86_64", "manylinux_2_28_aarch64", "win_amd64"):
            (dist / f"tripletrail-1.2.3-cp39-abi3-{tag}.whl").write_text("")
        log = self.run_step("publish-pypi", "Missing wheels").stdout
        self.assertEqual(log.count("::warning"), 1)
        self.assertIn("The macosx wheel was not built", log)

    def test_npm_gets_a_version_once(self):
        for on_npm, published in (("1.2.3", 0), ("1.2.2", 1)):
            self.state.unlink(missing_ok=True)
            done = self.run_step("publish-npm", "Publish", ON_NPM=on_npm)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertEqual(self.state.read_text().count("publish "), published)

    def test_the_fixture_is_made_once(self):
        upgrade = self.root / "crates" / "tripletrail-server" / "tests" / "upgrade"
        (upgrade / "fixtures").mkdir(parents=True)
        (upgrade / "formats.tsv").write_text("1.2.2\t1\n")

        def there(**env):
            output = self.root / "output"
            output.write_text("")
            done = self.run_step("upgrade-fixture", "Is it there already?", **env)
            self.assertEqual(done.returncode, 0, done.stderr)
            return output.read_text() == "yes=true\n"

        self.assertFalse(there())
        self.assertTrue(there(OPEN_PR="12"))
        (upgrade / "fixtures" / "1.2.3" / "data").mkdir(parents=True)
        (upgrade / "formats.tsv").write_text("1.2.2\t1\n1.2.3\t1\n")
        self.assertTrue(there())


if __name__ == "__main__":
    unittest.main()
