#!/usr/bin/env python3
"""Which CI jobs a pull request needs (#547), from the files it changes.

    .github/scripts/ci-scope.py HEAD^1 HEAD >> "$GITHUB_OUTPUT"

prints two lines:

- `code=true` when the `test` job must run: some file can change what the tests build or
  read. `code=false` when every changed file is one of
  - documentation: Markdown at the top level, `docs/` (but not `docs/conformance.md`, which
    the conformance step compares), `bench/`, `LICENSE`, `NOTICE`, and the CHANGELOG entries
    in `changelog.d/` (which the `changes` job checks itself);
  - a chapter of the user guide, `docs/guide/*.md`, whose tested examples (the code blocks
    after a `<!-- test: … -->` comment, which `cargo test --test guide` runs) stay the same;
    its sample data, `docs/guide/data/`, is code;
  - `fuzz/`, which ci.yml does not build (the "Fuzz" workflow runs on main);
  - a `.github/` file that ci.yml does not use: other workflows, issue and pull request
    templates, `board.sh`, Dependabot's settings (ci.yml itself, `.github/scripts/` and
    `.github/spectral.yaml` are code);
  - the Helm chart, `deploy/helm/` (the "Helm chart" workflow checks it);
  - a version-only change of a release: the manifests (`Cargo.toml`, `package.json`) and lock
    files differ only in the version numbers of the workspace's own packages, and
    `crates/tripletrail-server/ui/whats-new.json` is still a list of entries with a version.
    The one test that such a change can break compares the newest What's new entry with the
    crate version; the `audit` job checks the same with `release-notes.sh --check`.
- `deps=true` when the `audit` and `licenses` jobs must run: code, any manifest or lock
  file, so a version bump still checks that the lock files agree with the manifests, or
  What's new, whose newest entry `audit` compares with the crate version.

A push to main runs everything regardless (ci.yml), so a release is tested in full before
its tag.
"""

import json
import subprocess
import sys
import tomllib

WHATS_NEW = "crates/tripletrail-server/ui/whats-new.json"
GITHUB_CODE = (".github/workflows/ci.yml", ".github/spectral.yaml")


def is_docs(path):
    """Changes nothing that CI builds, tests or reads."""
    if path in ("LICENSE", "NOTICE") or ("/" not in path and path.endswith(".md")):
        return True
    if path.startswith("changelog.d/") and path.endswith(".md"):
        return True
    if path.startswith("docs/"):
        return not (path.startswith("docs/guide/") or path == "docs/conformance.md")
    if path.startswith((".github/", "bench/", "deploy/helm/", "fuzz/")):
        return not (path in GITHUB_CODE or path.startswith(".github/scripts/"))
    return False


def is_guide_chapter(path):
    return path.startswith("docs/guide/") and path.count("/") == 2 and path.endswith(".md")


def tested_examples(text):
    """The `<!-- test: … -->` comments of a guide chapter, each with the code block after it."""
    examples, comment, block, fence = [], None, None, None
    for line in text.splitlines():
        stripped = line.strip()
        if block is not None:
            if stripped.startswith(fence) and stripped.strip("`~") == "":
                examples.append((comment, "\n".join(block)))
                comment, block, fence = None, None, None
            else:
                block.append(line)
        elif stripped.startswith("<!-- test:"):
            comment = stripped
        elif comment is not None and stripped.startswith(("```", "~~~")):
            fence = stripped[:3]
            block = [line]
        elif comment is not None and stripped:
            # The comment belongs to the next block only across blank lines; keep it anyway,
            # so a change to where it stands still counts.
            examples.append((comment, None))
            comment = None
    if comment is not None or block is not None:
        examples.append((comment, None if block is None else "\n".join(block)))
    return examples


def is_manifest(path):
    name = path.rsplit("/", 1)[-1]
    return name in ("Cargo.toml", "Cargo.lock") or path == "clients/js/package.json"


def _without_path_versions(value):
    """A manifest table without the `version` of path dependencies (the workspace's own)."""
    if isinstance(value, dict):
        return {
            key: _without_path_versions(item)
            for key, item in value.items()
            if not (key == "version" and "path" in value)
        }
    if isinstance(value, list):
        return [_without_path_versions(item) for item in value]
    return value


def _cargo_toml(text):
    doc = tomllib.loads(text)
    doc.get("package", {}).pop("version", None)
    doc.get("workspace", {}).get("package", {}).pop("version", None)
    return _without_path_versions(doc)


def _cargo_lock(text):
    """The lock file with the versions of local packages (those without a source) left out."""
    packages = tomllib.loads(text).get("package", [])
    local = {p["name"] for p in packages if "source" not in p}

    def dependency(entry):
        name = entry.split(" ", 1)[0]
        return name if name in local else entry

    return sorted(
        (
            p["name"],
            None if p["name"] in local else p.get("version"),
            p.get("source"),
            p.get("checksum"),
            tuple(sorted(dependency(d) for d in p.get("dependencies", []))),
        )
        for p in packages
    )


def _package_json(text):
    doc = json.loads(text)
    doc.pop("version", None)
    return doc


def version_only(path, old, new):
    """Whether old and new differ only in the versions of the workspace's own packages."""
    if old is None or new is None:
        return False
    name = path.rsplit("/", 1)[-1]
    try:
        if name == "Cargo.toml":
            return _cargo_toml(old) == _cargo_toml(new)
        if name == "Cargo.lock":
            return _cargo_lock(old) == _cargo_lock(new)
        if name == "package.json":
            return _package_json(old) == _package_json(new)
    except (ValueError, KeyError, TypeError, AttributeError):
        return False
    return False


def whats_new_valid(text):
    try:
        entries = json.loads(text)
    except (ValueError, TypeError):
        return False
    return (
        isinstance(entries, list)
        and len(entries) > 0
        and all(isinstance(e, dict) and isinstance(e.get("version"), str) for e in entries)
    )


def scope(changes):
    """`changes`: (path, old text or None, new text or None) per changed file.
    Returns (code, deps)."""
    code = deps = False
    for path, old, new in changes:
        if is_docs(path):
            continue
        if is_manifest(path):
            deps = True
            if not version_only(path, old, new):
                code = True
        elif is_guide_chapter(path):
            if old is None or new is None or tested_examples(old) != tested_examples(new):
                code = True
        elif path == WHATS_NEW:
            # `audit` checks that its newest entry is the crate version.
            deps = True
            if new is None or not whats_new_valid(new):
                code = True
        else:
            code = True
    return code, deps or code


def _show(rev, path):
    result = subprocess.run(
        ["git", "show", f"{rev}:{path}"], capture_output=True, text=True, check=False
    )
    return result.stdout if result.returncode == 0 else None


def main(base, head):
    names = subprocess.run(
        ["git", "diff", "--name-only", "-z", base, head],
        capture_output=True, text=True, check=True,
    ).stdout.split("\0")
    changes = []
    for path in filter(None, names):
        if is_manifest(path) or path == WHATS_NEW or is_guide_chapter(path):
            changes.append((path, _show(base, path), _show(head, path)))
        else:
            changes.append((path, None, None))
    code, deps = scope(changes)
    print(f"code={str(code).lower()}")
    print(f"deps={str(deps).lower()}")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: ci-scope.py <base> <head>")
    main(sys.argv[1], sys.argv[2])
