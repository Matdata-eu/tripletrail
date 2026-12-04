# CHANGELOG entries of the next release

Each change that users see adds one file here instead of editing `CHANGELOG.md`, so pull
requests never conflict on it (#967). At release the files are gathered into a section of
`CHANGELOG.md` and deleted.

Name the file `<issue>-<slug>.<section>.md`, for example `725-shacl-list-constraints.added.md`,
where `<section>` is one of

| Section | Heading in CHANGELOG.md |
|---|---|
| `upgrading` | Upgrading (what to do or know when upgrading: store format, defaults) |
| `added` | Added |
| `changed` | Changed |
| `deprecated` | Deprecated |
| `removed` | Removed |
| `performance` | Performance |
| `fixed` | Fixed |
| `security` | Security |

and write the entry as it would stand in `CHANGELOG.md`: a Markdown list item, with the issue
number and a link to the page that describes the change.

```markdown
- SHACL 1.2 list constraints (#725): `sh:memberShape`, … See
  [SHACL validation](docs/validation-and-reasoning.md#shacl-validation).
```

Links are relative to the repository root, as in `CHANGELOG.md`. Within a section, entries are
ordered by issue number. Check the files, and see the next release's entries, with

```sh
.github/scripts/changelog.py check
.github/scripts/changelog.py show
```

A fix backported to a release branch (`release/0.4.x`) edits that branch's `CHANGELOG.md`
directly, as before. Until v0.4.0 is tagged, a v0.4.0 item's pull request on main also edits
main's `## 0.4.0` section of `CHANGELOG.md` directly, with no file here: those entries belong
to 0.4.0, not to the next release from main.
