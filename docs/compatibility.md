# Compatibility and deprecation policy

This page says what you can rely on from one TripleTrail release to the next: what counts as
public API, how long something deprecated keeps working, and how a deprecation is announced.
Before an upgrade, read the release's **Upgrading from** notes in the [CHANGELOG](../CHANGELOG.md)
and follow [upgrading and rolling back](guide/13-production.md#upgrading-and-rolling-back).

## Versions

Versions follow [Semantic Versioning](https://semver.org). A patch release (`0.2.1`) fixes bugs
and changes no public API. Until 1.0, a minor release (`0.3.0`) may change public API, after a
deprecation as below. From 1.0, only a major release (`2.0.0`) removes or changes public API;
minor releases add to it.

## What counts as public API

- **SPARQL**: the extensions TripleTrail adds (`tt:` functions and property functions, pragmas
  such as `#pragma tt.executor`), the GeoSPARQL and other function IRIs it implements, and the
  answers it gives to standard SPARQL, Graph Store Protocol and SPARQL Update requests.
- **HTTP endpoints**: the admin API (`/$/…`), REST, OGC API Features and Tiles, GraphQL, Linked
  Data and describe pages: their paths, parameters, status codes and the fields of their JSON
  answers. A new field in an answer is not a change; a removed or renamed one is.
- **The command line**: commands, options and their environment variables, and their
  defaults.
- **Configuration files**: the keys of `--auth-config`, pipelines, workspaces, and the other
  files the server reads.
- **The store format**: the dataset directory and its `FORMAT` file, store backups and the
  write-ahead log (see [upgrading TripleTrail](server.md#upgrading-tripletrail)).
- **Client libraries**: the public items of the Rust crates (`tripletrail`, see
  [the library](library.md)), the Python package and the JavaScript client.

Not public API: the web UI's pages and layout, log lines other than the audit log, the text of
error messages, query plans and `EXPLAIN` output, performance, and anything named internal,
experimental or unstable in its documentation.

## Deprecation

Something public is deprecated before it is removed or changed in a way that breaks a caller.
It keeps working, as before, for at least:

- **before 1.0**: one minor release. Deprecated in 0.3.0, it still works in 0.3.x and may go in
  0.4.0;
- **from 1.0**: until the next major release. Deprecated in 1.2, it works in every 1.x release.

A deprecation is announced in three places:

1. a **`Deprecated`** entry in the CHANGELOG of the release that deprecates it, naming what to
   use instead, and a **`Removed`** entry in the release that removes it;
2. at run time: a warning in the server log when a deprecated option, configuration key or
   command is used, and a `Deprecation` header ([RFC 9745](https://www.rfc-editor.org/rfc/rfc9745))
   on the answers of a deprecated endpoint or parameter;
3. the documentation: the reference page marks it as deprecated, with the release that will
   remove it, and the user guide stops showing it.

Two kinds of change go without a deprecation period:

- a fix that makes an answer match the standard, or Fuseki where TripleTrail follows Fuseki,
  listed under **Upgrading from** in the release notes;
- a change needed to fix a security issue.

## The store format

A newer TripleTrail opens the dataset directories and store backups of every older release of
the same major version; an older one refuses a newer store before reading it. `serve` upgrades a
dataset that needs it as it opens it, keeping a restore point, and `tripletrail store rollback`
makes the restore point current again so that the older release opens the dataset (#517). A
build keeps the readers of every file version of its major release. `tripletrail store info`
shows which files of a dataset are older than the build writes, and `tripletrail store
upgrade` rewrites them, and raises the store's format a step at a time, without a dump and a
reload (#516). A store format change comes with its step in `store upgrade` and its release
notes. `store upgrade` is also what lets a major release drop the readers of the one before:
upgrade the store with the last release of the old major version first. Take a store backup
before each upgrade too: the restore point is in the dataset's own directory, so it is no
backup against a lost disk, and a rollback drops what was written since the upgrade.

Each file of a store, its format and whether it is final for 1.x are listed in
[store formats](store-formats.md). Its formats are final at 1.0: every change wanted for
performance lands before it.

## For contributors

A pull request that removes or changes public API deprecates it first, as above: a
`Deprecated` CHANGELOG entry (a `<issue>-<slug>.deprecated.md` file in
[`changelog.d/`](../changelog.d/README.md)), the warning or `Deprecation` header, and the docs. The pull
request template asks for it.

CI checks part of this. [`crates/tripletrail-server/api/surface.txt`](../crates/tripletrail-server/api/surface.txt)
lists, one per line:

- every command and option of the `tripletrail` binary, with its environment variable,
  aliases and default (`[default: machine]` when it depends on the machine);
- every HTTP route of the server, as in its route table (a dataset's OGC API, tiles, REST API
  and import are one entry each, `/{}/ogc/**`);
- every SPARQL extension function, aggregate and SERVICE IRI it registers.

A test of the default build fails when the list differs from the file, and prints the
difference:

- **An addition** only updates the file in the same pull request:
  `UPDATE_API_SURFACE=1 cargo test -p tripletrail-server --bin tripletrail api_surface`.
- **A removal or a change** (a rename, another default, another variable) fails with the line
  and a pointer to this page until `crates/tripletrail-server/api/deprecations.txt` has the
  old line, a tab, and `deprecated in <release>`. That release must be at least one minor
  release (before 1.0) or one major release (from 1.0) before the one that removes it, so a
  reviewer checks the entry against the CHANGELOG.

Hidden options are not listed; the answers, parameters and JSON fields of the endpoints are not
checked by it.
