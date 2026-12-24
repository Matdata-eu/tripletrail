#!/usr/bin/env python3
"""Builds and runs the project that docs/library.md tells a reader to make (#1724).

The page's blocks after `<!-- library-project: FILE -->` are the project's files. They are
written to a folder outside the workspace, where Cargo does not see its [patch] section, with
each crate taken from this checkout instead of from the tagged release the page names. The
program must print what the page says it prints.

Usage: .github/scripts/library-project.py
"""

import pathlib
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
PAGE = ROOT / "docs" / "library.md"
EXPECTED = "<urn:station>"
PACKAGE = '[package]\nname = "library-project"\nversion = "0.1.0"\nedition = "2024"\n\n'


def main():
    blocks = dict(
        re.findall(r"<!-- library-project: (\S+) -->\n```\w+\n(.*?)^```$", PAGE.read_text(), re.S | re.M)
    )
    if set(blocks) != {"Cargo.toml", "src/main.rs"}:
        sys.exit(f"{PAGE}: expected the blocks Cargo.toml and src/main.rs, found {sorted(blocks)}")
    manifest = tomllib.loads(blocks["Cargo.toml"])
    crates = {**manifest["dependencies"], **manifest["patch"]["crates-io"]}
    if len({(c["git"], c["tag"]) for c in crates.values()}) != 1:
        sys.exit(f"{PAGE}: the crates are not all of one repository and tag")

    def local(line):
        name = line[1]
        folder = ROOT / ("crates" if name == "tripletrail" else "vendor") / name
        return f'{name} = {{ path = "{folder}" }}'

    cargo_toml = re.sub(r"^(\S+) = \{ git = .*\}$", local, blocks["Cargo.toml"], flags=re.M)
    with tempfile.TemporaryDirectory() as folder:
        project = pathlib.Path(folder)
        (project / "src").mkdir()
        (project / "Cargo.toml").write_text(PACKAGE + cargo_toml)
        (project / "src" / "main.rs").write_text(blocks["src/main.rs"])
        # The versions that the workspace is tested with; Cargo drops what the project lacks.
        (project / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
        run = subprocess.run(["cargo", "run", "--quiet"], cwd=project, stdout=subprocess.PIPE, text=True)
    if run.returncode != 0:
        sys.exit("The project of docs/library.md does not build or run.")
    if run.stdout.strip() != EXPECTED:
        sys.exit(f"The program of docs/library.md printed {run.stdout!r}, not {EXPECTED}")
    print("The project of docs/library.md builds and runs.")


if __name__ == "__main__":
    main()
