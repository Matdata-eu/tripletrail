"""Which binaries a release lacks, and the note about them at the top of its text (#1958).

GitHub sometimes has no macOS machine for a release. The release then goes ahead without the
macOS binaries, and re-running the failed jobs of its run adds them later (CONTRIBUTING.md,
"Releasing").

    release-files.py missing 1.2.3 DIR      the names of the macOS binaries not in DIR, one a line;
                                            fails when one for Linux or Windows is not there
    release-files.py notes [NAME ...]       standard input with a note that the files NAME follow
                                            later, in place of the note it had; without a NAME, none
"""

import pathlib
import re
import sys

REQUIRED = [
    "x86_64-unknown-linux-gnu.tar.gz",
    "aarch64-unknown-linux-gnu.tar.gz",
    "x86_64-pc-windows-msvc.zip",
]
MACOS = ["aarch64-apple-darwin.tar.gz", "x86_64-apple-darwin.tar.gz"]

START = "<!-- missing-files -->"
END = "<!-- /missing-files -->"


def missing(version, folder):
    """The names of the binaries of `version` not in `folder`: (required, macOS)."""

    def absent(targets):
        names = [f"tripletrail-{version}-{target}" for target in targets]
        return [name for name in names if not (pathlib.Path(folder) / name).is_file()]

    return absent(REQUIRED), absent(MACOS)


def with_note(text, names):
    """`text` that starts with a note about the files `names`, or without a note for none."""
    text = re.sub(f"{re.escape(START)}.*?{re.escape(END)}\\s*", "", text, flags=re.DOTALL)
    if not names:
        return text
    files = "\n".join(f"> - `{name}`" for name in names)
    return (
        f"{START}\n> **The macOS files of this release follow later.** GitHub had no macOS machine to build\n"
        f"> them. Not here yet:\n>\n{files}\n{END}\n\n{text}"
    )


def main(args):
    match args:
        case ["missing", version, folder]:
            required, macos = missing(version, folder)
            for name in required:
                print(f"::error::{name} was not built: a release needs it", file=sys.stderr)
            if required:
                return 1
            for name in macos:
                print(name)
        case ["notes", *names]:
            # As it is: a text written on GitHub's page has CRLF line ends.
            text = sys.stdin.buffer.read().decode()
            sys.stdout.buffer.write(with_note(text, names).encode())
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
