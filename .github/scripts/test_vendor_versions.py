"""Tests of vendor-versions.py (#1444): python3 -m unittest discover -s .github/scripts -p 'test_*.py'"""

import importlib.util
import pathlib
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location(
    "vendor_versions", pathlib.Path(__file__).with_name("vendor-versions.py")
)
vv = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(vv)


class VendorVersions(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.vendor = pathlib.Path(self.dir.name)

    def tearDown(self):
        self.dir.cleanup()

    def crate(self, folder, doc, source=""):
        d = self.vendor / folder
        (d / "src").mkdir(parents=True)
        (d / "TRIPLETRAIL.md").write_text(doc)
        (d / "src" / "lib.rs").write_text(source)

    def test_every_vendored_crate_has_a_base_line(self):
        for doc in sorted((vv.ROOT / "vendor").glob("*/TRIPLETRAIL.md")):
            b = vv.base(doc.read_text())
            self.assertIsNotNone(b, f"{doc}: no `Base: <crate> <version>` line")
            # Two modules of geo are a crate of their own (#1879).
            folder = doc.parent.name.removesuffix("-overlay")
            self.assertEqual(b[0], folder, doc)

    def test_behind_current_and_marks(self):
        self.crate("a", "# a\n\nBase: a 0.2.5\n", "// tripletrail: one\nx\n// tripletrail (#9) two\n")
        self.crate("b", "# b\n\nBase: b 0.10.0\n")
        latest = {"a": "0.2.6", "b": "0.9.9"}
        found = vv.rows(self.vendor, ask=latest.__getitem__)
        self.assertEqual(
            found,
            [("a", "a", "0.2.5", "0.2.6", "behind", 2), ("b", "b", "0.10.0", "0.9.9", "current", 0)],
        )
        self.assertEqual(vv.status(found), 1)
        self.assertIn("| a | 0.2.5 | 0.2.6 | behind | 2 |", vv.table(found))

    def test_all_current(self):
        self.crate("a", "Base: a 1.0.0\n")
        self.assertEqual(vv.status(vv.rows(self.vendor, ask=lambda c: "1.0.0")), 0)

    def test_a_missing_line_or_registry_is_reported(self):
        self.crate("a", "# a, no base\n")
        self.crate("b", "Base: b 1.0.0\n")

        def ask(crate):
            raise OSError("offline")

        found = vv.rows(self.vendor, ask=ask)
        self.assertEqual(found[0][4], "no `Base:` line")
        self.assertEqual(found[1][4], "crates.io: offline")
        self.assertEqual(vv.status(found), 2)


if __name__ == "__main__":
    unittest.main()
