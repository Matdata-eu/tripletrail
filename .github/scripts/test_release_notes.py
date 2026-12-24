"""Tests of release-notes.sh's list of commits: python3 -m unittest discover -s .github/scripts -p 'test_*.py'"""

import pathlib
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("release-notes.sh")


class CommitsSince(unittest.TestCase):
    """main has v0.1.0; v0.2.0 and v0.2.1 are on a branch, as the releases are; main goes on."""

    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.root = pathlib.Path(self.dir.name)
        self.git("init", "-q", "-b", "main")
        (self.root / "CHANGELOG.md").write_text("# Changelog\n")
        self.git("add", ".")
        self.commit("feat: one", "v0.1.0")
        self.commit("feat: two")
        self.git("switch", "-q", "-c", "release/0.2.x")
        self.commit("chore(release): v0.2.0", "v0.2.0")
        self.commit("chore(release): v0.2.1", "v0.2.1")
        self.git("switch", "-q", "main")
        self.commit("feat: three", "v1.0.0-rc.1")
        self.commit("fix: four")

    def git(self, *args):
        ident = ["-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false"]
        subprocess.run(["git", *ident, *args], cwd=self.root, check=True, capture_output=True)

    def commit(self, subject, tag=None):
        self.git("commit", "-q", "--allow-empty", "-m", subject)
        if tag:
            self.git("tag", tag)

    def notes(self, version):
        bash = shutil.which("bash")
        p = subprocess.run([bash, str(SCRIPT), version], cwd=self.root, check=True, capture_output=True, text=True)
        return p.stdout

    def test_a_candidate_counts_from_the_last_release_though_main_does_not_hold_its_tag(self):
        notes = self.notes("1.0.0-rc.1")
        self.assertIn("## Commits since v0.2.1", notes)
        self.assertIn("feat: three", notes)
        self.assertNotIn("feat: two", notes)

    def test_the_next_candidate_counts_from_the_one_before(self):
        notes = self.notes("1.0.0-rc.2")
        self.assertIn("## Commits since v1.0.0-rc.1", notes)
        self.assertIn("fix: four", notes)
        self.assertNotIn("feat: three", notes)

    def test_a_release_counts_from_the_last_release_not_from_its_candidates(self):
        notes = self.notes("1.0.0")
        self.assertIn("## Commits since v0.2.1", notes)
        self.assertIn("feat: three", notes)
        self.assertIn("fix: four", notes)

    def test_a_patch_counts_from_its_own_line(self):
        self.assertIn("## Commits since v0.2.0", self.notes("0.2.1"))

    def test_the_first_release_has_every_commit(self):
        self.assertTrue(self.notes("0.1.0").strip().startswith("## Commits\n"))


if __name__ == "__main__":
    unittest.main()
