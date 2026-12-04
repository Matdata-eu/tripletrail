"""Tests of ci-scope.py (#547): python3 -m unittest discover -s .github/scripts -p 'test_*.py'"""

import importlib.util
import pathlib
import unittest

_spec = importlib.util.spec_from_file_location(
    "ci_scope", pathlib.Path(__file__).with_name("ci-scope.py")
)
ci_scope = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(ci_scope)

WORKSPACE = """\
[workspace]
members = ["crates/a"]

[workspace.package]
version = "{v}"
edition = "2024"

[workspace.dependencies]
serde = "{serde}"
a = {{ path = "crates/a", version = "{v}" }}
"""

LOCK = """\
version = 4

[[package]]
name = "a"
version = "{v}"
dependencies = [
 "serde",
]

[[package]]
name = "b"
version = "{v}"
dependencies = [
 "a",
 "quick-xml {qx}",
]

[[package]]
name = "serde"
version = "{serde}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{sum}"
"""

CHAPTER = """\
# Chapter

Some prose{prose}.

<!-- test: run -->

```sh
tripletrail --version{cmd}
```

```sh
docker pull ghcr.io/matdata-eu/tripletrail:{tag}
```
"""


def scope(*changes):
    return ci_scope.scope(list(changes))


def manifest(old, new, **kw):
    base = {"v": "0.2.0", "serde": "1.0.1", "qx": "0.41.0", "sum": "aa"}
    return WORKSPACE.format(**{**base, **old}), WORKSPACE.format(**{**base, **new})


def lock(old, new):
    base = {"v": "0.2.0", "serde": "1.0.1", "qx": "0.41.0", "sum": "aa"}
    return LOCK.format(**{**base, **old}), LOCK.format(**{**base, **new})


def chapter(old, new):
    base = {"prose": "", "cmd": "", "tag": "0.2.0"}
    return CHAPTER.format(**{**base, **old}), CHAPTER.format(**{**base, **new})


class Scope(unittest.TestCase):
    def test_documentation_runs_nothing(self):
        self.assertEqual(
            scope(("README.md", None, None), ("docs/server.md", None, None),
                  ("bench/x.py", None, None), ("LICENSE", None, None),
                  ("changelog.d/725-lists.added.md", None, None)),
            (False, False),
        )

    def test_a_workflow_other_than_ci_runs_nothing(self):
        # Like #543.
        self.assertEqual(scope((".github/workflows/pr-issue-link.yml", None, None)),
                         (False, False))
        self.assertEqual(scope((".github/ISSUE_TEMPLATE/bug.md", None, None),
                               (".github/board.sh", None, None)), (False, False))

    def test_what_ci_uses_is_code(self):
        for path in (".github/workflows/ci.yml", ".github/scripts/lint-openapi.sh",
                     ".github/spectral.yaml", "docs/conformance.md",
                     "docs/guide/data/network.ttl", "crates/a/src/lib.rs",
                     "crates/a/README.md", "deny.toml", "vendor/x/src/lib.rs"):
            self.assertEqual(scope((path, None, None)), (True, True), path)

    def test_helm_and_fuzz_run_nothing(self):
        self.assertEqual(scope(("deploy/helm/tripletrail/Chart.yaml", None, None),
                               ("fuzz/Cargo.lock", "x", "y")), (False, False))

    def test_a_version_bump_runs_only_audit_and_licenses(self):
        # Like #544.
        self.assertEqual(
            scope(("Cargo.toml", *manifest({}, {"v": "0.3.0"})),
                  ("Cargo.lock", *lock({}, {"v": "0.3.0"})),
                  ("clients/js/package.json", '{"name": "c", "version": "0.2.0"}',
                   '{"name": "c", "version": "0.3.0"}'),
                  ("crates/tripletrail-server/ui/whats-new.json", '[{"version": "0.2.0"}]',
                   '[{"version": "0.3.0"}, {"version": "0.2.0"}]'),
                  ("CHANGELOG.md", None, None),
                  ("docs/guide/13-production.md", *chapter({}, {"tag": "0.3.0"}))),
            (False, True),
        )

    def test_a_dependency_change_is_code(self):
        self.assertEqual(scope(("Cargo.toml", *manifest({}, {"serde": "1.0.2"}))),
                         (True, True))
        self.assertEqual(scope(("Cargo.lock", *lock({}, {"serde": "1.0.2", "sum": "bb"}))),
                         (True, True))
        # A local package's dependency on a registry crate that moved.
        self.assertEqual(scope(("Cargo.lock", *lock({}, {"v": "0.3.0", "qx": "0.42.0"}))),
                         (True, True))
        self.assertEqual(
            scope(("clients/js/package.json", '{"version": "0.2.0", "dependencies": {}}',
                   '{"version": "0.2.0", "dependencies": {"x": "1"}}')),
            (True, True),
        )

    def test_a_new_or_broken_manifest_is_code(self):
        self.assertEqual(scope(("crates/b/Cargo.toml", None, "[package]\nname = 'b'\n")),
                         (True, True))
        self.assertEqual(scope(("Cargo.toml", "[package]\n", "[package\n")), (True, True))

    def test_a_broken_whats_new_is_code(self):
        path = "crates/tripletrail-server/ui/whats-new.json"
        self.assertEqual(scope((path, "[]", "[{")), (True, True))
        self.assertEqual(scope((path, "[]", '[{"title": "x"}]')), (True, True))
        self.assertEqual(scope((path, "[]", None)), (True, True))
        # A valid one alone still runs `audit`, which compares its newest entry with the
        # crate version.
        self.assertEqual(scope((path, "[]", '[{"version": "0.3.0"}]')), (False, True))

    def test_a_guide_example_is_code(self):
        path = "docs/guide/02-first-steps.md"
        self.assertEqual(scope((path, *chapter({}, {"prose": ", reworded"}))), (False, False))
        self.assertEqual(scope((path, *chapter({}, {"cmd": " --help"}))), (True, True))
        self.assertEqual(scope((path, None, "new")), (True, True))
        old, new = chapter({}, {})
        self.assertEqual(scope((path, old, new.replace("<!-- test: run -->", ""))),
                         (True, True))


if __name__ == "__main__":
    unittest.main()
