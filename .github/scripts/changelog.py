#!/usr/bin/env python3
"""CHANGELOG entries as one file each in `changelog.d/`, gathered at release (#967).

A pull request adds its entry as a file of its own instead of editing CHANGELOG.md, so two
pull requests never conflict on it. The file is

    changelog.d/<issue>-<slug>.<section>.md      e.g. changelog.d/725-shacl-lists.added.md

and holds the entry as it would stand in CHANGELOG.md: a Markdown list item (`- …`), or
several. `<section>` is one of the keys of SECTIONS below.

    .github/scripts/changelog.py check              the fragments are well formed
    .github/scripts/changelog.py show               the next release's entries, as Markdown
    .github/scripts/changelog.py release 1.2.3 [--date 2026-12-31]
                                                    writes them into CHANGELOG.md as
                                                    "## 1.2.3 - <date>", below
                                                    "## [Unreleased]", and deletes the files

Within a section, entries are ordered by issue number, then by name. Only the standard library
is used.
"""

import datetime
import pathlib
import re
import sys

# Fragment section -> CHANGELOG heading, in the order they appear in a release.
SECTIONS = {
    "upgrading": "Upgrading",
    "added": "Added",
    "changed": "Changed",
    "deprecated": "Deprecated",
    "removed": "Removed",
    "performance": "Performance",
    "fixed": "Fixed",
    "security": "Security",
}

NAME = re.compile(r"^(?P<stem>[a-z0-9][a-z0-9-]*)\.(?P<section>[a-z]+)\.md$")
UNRELEASED = "## [Unreleased]"


def root():
    return pathlib.Path(__file__).resolve().parents[2]


def fragments(folder):
    """The fragment files of `folder` as (section, sort key, path), and the problems found."""
    found, problems = [], []
    if not folder.is_dir():
        return found, problems
    for path in sorted(folder.iterdir()):
        if path.name == "README.md" or path.name.startswith("."):
            continue
        m = NAME.match(path.name)
        if not m:
            problems.append(f"{path.name}: name it <issue>-<slug>.<section>.md")
            continue
        section = m["section"]
        if section not in SECTIONS:
            problems.append(
                f"{path.name}: unknown section {section!r} (one of {', '.join(SECTIONS)})"
            )
            continue
        text = path.read_text(encoding="utf-8").strip()
        if not text.startswith("- "):
            problems.append(f"{path.name}: the entry must be a Markdown list item (\"- …\")")
            continue
        if re.search(r"^#", text, re.M):
            problems.append(f"{path.name}: no headings in an entry, the section gives it")
            continue
        number = re.match(r"\d+", m["stem"])
        key = (int(number[0]) if number else sys.maxsize, m["stem"])
        found.append((section, key, path))
    return found, problems


def render(found):
    """The entries as CHANGELOG sections (`### Added` …), without a version heading."""
    out = []
    for section, heading in SECTIONS.items():
        entries = sorted((key, path) for s, key, path in found if s == section)
        if not entries:
            continue
        body = "\n".join(path.read_text(encoding="utf-8").strip() for _, path in entries)
        out.append(f"### {heading}\n\n{body}\n")
    return "\n".join(out)


def release(changelog, found, version, date):
    """CHANGELOG.md's text with the release's section below `## [Unreleased]`."""
    text = changelog.read_text(encoding="utf-8")
    if re.search(rf"^## \[?{re.escape(version)}[] ]", text + " ", re.M):
        raise SystemExit(f"CHANGELOG.md already has a section for {version}")
    start = text.find(UNRELEASED + "\n")
    if start < 0:
        raise SystemExit(f"CHANGELOG.md has no {UNRELEASED!r} heading")
    nxt = text.find("\n## ", start + len(UNRELEASED))
    at = len(text) if nxt < 0 else nxt + 1
    section = f"## {version} - {date}\n\n{render(found)}"
    head = text[:at].rstrip("\n") + "\n\n"
    tail = text[at:]
    return head + section + ("\n" + tail if tail else "")


def main(argv):
    if not argv or argv[0] not in ("check", "show", "release"):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    base = root()
    found, problems = fragments(base / "changelog.d")
    for p in problems:
        print(f"changelog.d/{p}", file=sys.stderr)
    if problems:
        return 1
    if argv[0] == "check":
        print(f"{len(found)} CHANGELOG fragments, all well formed")
        return 0
    if argv[0] == "show":
        sys.stdout.write(render(found))
        return 0
    args = argv[1:]
    date = datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    if "--date" in args:
        i = args.index("--date")
        date = args[i + 1]
        del args[i : i + 2]
    if len(args) != 1:
        print("usage: changelog.py release <version> [--date YYYY-MM-DD]", file=sys.stderr)
        return 2
    version = args[0].removeprefix("v")
    if not found:
        print("changelog.d/ has no entries to release", file=sys.stderr)
        return 1
    changelog = base / "CHANGELOG.md"
    changelog.write_text(release(changelog, found, version, date), encoding="utf-8")
    for _, _, path in found:
        path.unlink()
    print(f"CHANGELOG.md: ## {version} - {date}, from {len(found)} fragments (deleted)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
