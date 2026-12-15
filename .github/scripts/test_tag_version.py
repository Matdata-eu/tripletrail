"""Tests of tag-version.sh (#1209): python3 -m unittest discover -s .github/scripts -p 'test_*.py'"""

import os
import pathlib
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("tag-version.sh")

MANIFEST = """\
[workspace]
members = ["crates/a"]

[workspace.package]
version = "{v}"
edition = "2024"

[workspace.dependencies]
serde = "1.0.200"
"""


def run(version, ref_type=None, ref_name=None):
    """Runs the script on a workspace at `version` for a push of `ref_name`; (exit code, out, err)."""
    with tempfile.TemporaryDirectory() as d:
        manifest = pathlib.Path(d, "Cargo.toml")
        manifest.write_text(MANIFEST.format(v=version))
        env = {k: v for k, v in os.environ.items() if not k.startswith("GITHUB_REF")}
        if ref_type:
            env["GITHUB_REF_TYPE"] = ref_type
            env["GITHUB_REF_NAME"] = ref_name
        p = subprocess.run(["sh", str(SCRIPT), str(manifest)], env=env, capture_output=True, text=True)
        return p.returncode, p.stdout.strip(), p.stderr.strip()


class TagVersion(unittest.TestCase):
    def test_a_tag_of_the_workspace_version_is_taken(self):
        self.assertEqual(run("0.4.2", "tag", "v0.4.2"), (0, "0.4.2", ""))
        self.assertEqual(run("1.0.0-rc.1", "tag", "v1.0.0-rc.1")[:2], (0, "1.0.0-rc.1"))

    def test_a_tag_of_another_version_is_refused(self):
        code, out, err = run("1.1.0", "tag", "v0.4.2")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("::error::tag v0.4.2, but Cargo.toml is at version 1.1.0", err)

    def test_a_development_version_is_never_released(self):
        code, out, err = run("1.1.0-dev", "tag", "v1.1.0-dev")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("is a development version", err)
        code, out, err = run("0.5.0-dev", "tag", "v0.4.2")
        self.assertEqual((code, out), (1, ""))
        self.assertIn("at the development version 0.5.0-dev: set the release's version first", err)

    def test_a_branch_gets_the_workspace_version(self):
        self.assertEqual(run("1.1.0-dev", "branch", "main"), (0, "1.1.0-dev", ""))
        self.assertEqual(run("1.1.0-dev"), (0, "1.1.0-dev", ""))

    def test_the_repository_manifest_has_a_version(self):
        p = subprocess.run(["sh", str(SCRIPT)], capture_output=True, text=True,
                           env={k: v for k, v in os.environ.items() if not k.startswith("GITHUB_REF")})
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertRegex(p.stdout.strip(), r"^\d+\.\d+\.\d+")


if __name__ == "__main__":
    unittest.main()
