#!/usr/bin/env python3
"""Builds and runs the project that docs/library.md tells a reader to make (#1724).

The page's blocks after `<!-- library-project: FILE -->` are the project's files. They are
written to a folder outside the workspace, where Cargo does not see its [patch] section (which may
name only `tiny_http`, a dependency of the server alone, so that the tests of the other crates run on
what such a project gets), with
each crate taken from this checkout instead of from the tagged release the page names. The
program must print what the page says it prints.

A block after `<!-- library-example: NAME -->` is the body of a function that gets an `engine`
with an empty store in memory and `dir`, an empty folder. They are built as one more program,
which runs them one after another: an example says with `assert!` what it does.

Then the project gets an `oxigraph` of its own next to `tripletrail`, on the line that the page
gives, and a program that passes a term of the one to the other (#1879).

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
# Around the examples: each gets an engine and a folder of its own.
EXAMPLE = '''
fn {name}(engine: &tripletrail::Engine, dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {{
{body}
    Ok(())
}}
'''
CALL = '''    let dir = std::path::Path::new("{name}");
    std::fs::create_dir(dir)?;
    {name}(&tripletrail::Engine::new_tripletrail(), dir).map_err(|e| format!("{name}: {{e}}"))?;
'''
OWN_OXIGRAPH = '''
use oxigraph::model::{GraphName, NamedNode, Quad};
use oxigraph::store::Store;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let node = NamedNode::new("urn:station")?;
    let quad = Quad::new(node.clone(), node.clone(), node, GraphName::DefaultGraph);
    let own = Store::new()?;
    own.insert(&quad)?;
    let engine = tripletrail::Engine::new_tripletrail();
    engine.insert(&own.iter().next().ok_or("no quad")??)?;
    println!("{}", quad.subject);
    Ok(())
}
'''
PACKAGE = '[package]\nname = "library-project"\nversion = "0.1.0"\nedition = "2024"\n\n'


def marked(kind):
    pattern = rf"<!-- {kind}: (\S+) -->\n```\w+\n(.*?)^```$"
    return re.findall(pattern, PAGE.read_text(), re.S | re.M)


def examples():
    found = marked("library-example")
    if not found:
        sys.exit(f"{PAGE}: no library-example block")
    functions = "".join(EXAMPLE.format(name=name, body=body) for name, body in found)
    calls = "".join(CALL.format(name=name) for name, _ in found)
    main = f"fn main() -> Result<(), Box<dyn std::error::Error>> {{\n{calls}    Ok(())\n}}\n"
    return "#![allow(unused_variables)]\n" + functions + main


def run(project, program):
    command = ["cargo", "run", "--quiet", "--bin", program]
    done = subprocess.run(command, cwd=project, stdout=subprocess.PIPE, text=True)
    if done.returncode != 0:
        sys.exit(f"The program {program} of docs/library.md does not build or run.")
    return done.stdout.strip()


def main():
    blocks = dict(marked("library-project"))
    if set(blocks) != {"Cargo.toml", "src/main.rs"}:
        sys.exit(f"{PAGE}: expected the blocks Cargo.toml and src/main.rs, found {sorted(blocks)}")
    manifest = tomllib.loads(blocks["Cargo.toml"])
    crates = manifest["dependencies"]
    patches = tomllib.loads((ROOT / "Cargo.toml").read_text())["patch"]
    if patches.keys() != {"crates-io"} or patches["crates-io"].keys() != {"tiny_http"}:
        sys.exit("Cargo.toml: a patch that a project with `tripletrail` as a dependency does not get")
    own = re.search(r"^ *(oxigraph = .*)$", PAGE.read_text(), re.M)
    if not own:
        sys.exit(f"{PAGE}: no line for an `oxigraph` of the project's own")
    if len({(c["git"], c["tag"]) for c in crates.values()}) != 1:
        sys.exit(f"{PAGE}: the crates are not all of one repository and tag")

    def local(line):
        name = line[1]
        folder = ROOT / "crates" / name
        return f'{name} = {{ path = "{folder}" }}'

    cargo_toml = re.sub(r"^(\S+) = \{ git = .*\}$", local, blocks["Cargo.toml"], flags=re.M)
    with tempfile.TemporaryDirectory() as folder:
        project = pathlib.Path(folder)
        (project / "src" / "bin").mkdir(parents=True)
        (project / "Cargo.toml").write_text(PACKAGE + cargo_toml)
        (project / "src" / "main.rs").write_text(blocks["src/main.rs"])
        (project / "src" / "bin" / "page_examples.rs").write_text(examples())
        # The versions that the workspace is tested with; Cargo drops what the project lacks.
        (project / "Cargo.lock").write_bytes((ROOT / "Cargo.lock").read_bytes())
        printed = run(project, "library-project")
        run(project, "page_examples")
        with_own = cargo_toml.replace("[dependencies]\n", f"[dependencies]\n{own[1]}\n", 1)
        (project / "Cargo.toml").write_text(PACKAGE + with_own)
        (project / "src" / "bin" / "own_oxigraph.rs").write_text(OWN_OXIGRAPH)
        run(project, "own_oxigraph")
    if printed != EXPECTED:
        sys.exit(f"The program of docs/library.md printed {printed!r}, not {EXPECTED}")
    print("The project of docs/library.md and its examples build and run.")


if __name__ == "__main__":
    main()
