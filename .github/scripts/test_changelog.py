"""Tests of changelog.py (#967): python3 -I -m unittest discover -s .github/scripts -p 'test_*.py'"""

import importlib.util
import pathlib
import subprocess
import sys
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("changelog", HERE / "changelog.py")
changelog = importlib.util.module_from_spec(spec)
spec.loader.exec_module(changelog)

CHANGELOG = """# Changelog

Intro.

## [Unreleased]

Entries for the next release are files in `changelog.d/`.

## 1.0.0 - 2026-12-10

### Fixed

- An old fix.
"""


class Fragments(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = pathlib.Path(self.tmp.name)
        (self.dir / "changelog.d").mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def add(self, name, text):
        (self.dir / "changelog.d" / name).write_text(text, encoding="utf-8")

    def found(self):
        found, problems = changelog.fragments(self.dir / "changelog.d")
        self.assertEqual(problems, [])
        return found

    def test_sections_in_order_entries_by_issue_number(self):
        self.add("README.md", "# How to\n")
        self.add("967-fragments.changed.md", "- Fragments.\n")
        self.add("725-lists.added.md", "- Lists,\n  over two lines.\n")
        self.add("80-early.added.md", "- Early.\n")
        self.add("123-fix.fixed.md", "- A fix.\n- And another.\n")
        self.assertEqual(
            changelog.render(self.found()),
            "### Added\n\n- Early.\n- Lists,\n  over two lines.\n\n"
            "### Changed\n\n- Fragments.\n\n"
            "### Fixed\n\n- A fix.\n- And another.\n",
        )

    def test_release_goes_below_unreleased_and_matches_hand_written(self):
        self.add("725-lists.added.md", "- Lists.\n")
        self.add("723-misspelt.changed.md", "- Misspelt names.\n")
        path = self.dir / "CHANGELOG.md"
        path.write_text(CHANGELOG, encoding="utf-8")
        text = changelog.release(path, self.found(), "1.1.0", "2026-12-20")
        hand_written = CHANGELOG.replace(
            "## 1.0.0",
            "## 1.1.0 - 2026-12-20\n\n### Added\n\n- Lists.\n\n"
            "### Changed\n\n- Misspelt names.\n\n## 1.0.0",
        )
        self.assertEqual(text, hand_written)

    def test_release_refuses_a_version_already_there(self):
        self.add("1-x.added.md", "- X.\n")
        path = self.dir / "CHANGELOG.md"
        path.write_text(CHANGELOG, encoding="utf-8")
        with self.assertRaises(SystemExit):
            changelog.release(path, self.found(), "1.0.0", "2026-12-20")

    def test_bad_fragments_are_reported(self):
        self.add("no-section.md", "- X.\n")
        self.add("1-x.feature.md", "- X.\n")
        self.add("2-x.added.md", "Not a list item.\n")
        self.add("3-x.fixed.md", "- X.\n\n### Heading\n")
        found, problems = changelog.fragments(self.dir / "changelog.d")
        self.assertEqual(found, [])
        self.assertEqual(len(problems), 4, problems)

    def test_the_repository_fragments_are_well_formed(self):
        result = subprocess.run(
            [sys.executable, "-I", str(HERE / "changelog.py"), "check"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
