#!/usr/bin/env python3
"""Vendored crates behind their latest release (#1444).

Every `vendor/<crate>/TRIPLETRAIL.md` holds one line `Base: <crate> <version>`: the upstream
release the vendored copy is (or carries the fixes of). This compares each with the latest
stable version on crates.io and prints a Markdown table, with the number of `tripletrail`
marks (changes to carry over) per crate.

    python3 .github/scripts/vendor-versions.py

Exits 0 when every crate is on its latest release, 1 when one is behind, 2 when a file has no
`Base:` line or crates.io could not be asked. The weekly Vendored crates workflow files an issue
on 1 or 2; it never fails a pull request. How to catch a crate up: CONTRIBUTING.md, "Vendored
crates", and decision record 0018.
"""

import json
import pathlib
import re
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
BASE = re.compile(r"^Base: (\S+) (\d+\.\d+\.\d+)\s*$", re.M)
# A change is marked `tripletrail: …` (or `tripletrail (#549)` in tiny_http).
MARK = re.compile(r"\btripletrail(:| \(#)")
USER_AGENT = "tripletrail-vendor-check (https://github.com/Matdata-eu/tripletrail)"


def base(text):
    """The (crate, version) of a TRIPLETRAIL.md's `Base:` line, or None."""
    m = BASE.search(text)
    return (m.group(1), m.group(2)) if m else None


def version_key(v):
    return tuple(int(x) for x in v.split("."))


def marks(folder):
    """The lines that mark a TripleTrail change in a vendored crate's sources."""
    n = 0
    for f in sorted(folder.rglob("*")):
        if f.is_file() and f.name != "TRIPLETRAIL.md" and f.suffix in (".rs", ".toml"):
            n += sum(1 for line in f.read_text(errors="replace").splitlines() if MARK.search(line))
    return n


def latest(crate):
    """The latest stable version of `crate` on crates.io."""
    req = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{crate}", headers={"User-Agent": USER_AGENT}
    )
    with urllib.request.urlopen(req, timeout=30) as r:
        data = json.load(r)
    return data["crate"].get("max_stable_version") or data["crate"]["max_version"]


def rows(vendor, ask=latest):
    """One row per vendored crate: (folder, crate, base, latest, status, marks)."""
    out = []
    for doc in sorted(vendor.glob("*/TRIPLETRAIL.md")):
        folder = doc.parent
        b = base(doc.read_text())
        if b is None:
            out.append((folder.name, folder.name, "?", "?", "no `Base:` line", marks(folder)))
            continue
        crate, have = b
        try:
            new = ask(crate)
        except Exception as e:  # noqa: BLE001: any failure is reported in the table
            out.append((folder.name, crate, have, "?", f"crates.io: {e}", marks(folder)))
            continue
        status = "behind" if version_key(new) > version_key(have) else "current"
        out.append((folder.name, crate, have, new, status, marks(folder)))
    return out


def table(found):
    lines = ["| Crate | Vendored | Latest | Status | Marks |", "|---|---|---|---|---|"]
    for _, crate, have, new, status, n in found:
        lines.append(f"| {crate} | {have} | {new} | {status} | {n} |")
    return "\n".join(lines)


def status(found):
    if any(s not in ("behind", "current") for *_, s, _ in found):
        return 2
    return 1 if any(s == "behind" for *_, s, _ in found) else 0


def main(argv):
    found = rows(ROOT / "vendor")
    print(table(found))
    return status(found)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
