# Contributing to TripleTrail

Thank you for your interest in TripleTrail. Bug reports, questions and ideas are welcome as
GitHub issues.
Everyone taking part follows the [code of conduct](CODE_OF_CONDUCT.md).

## Licensing of contributions

TripleTrail is developed by Matdata as open core: this repository is open source under the
Apache License 2.0 (see [LICENSE](LICENSE)), and Matdata offers commercial editions and
support on top of it. There is no Contributor License Agreement to sign. As section 5 of the
Apache License 2.0 says, a contribution you submit for inclusion is licensed under the Apache
License 2.0, the same licence the project uses, and you keep the copyright in your work.
Only submit work you have the right to license this way.

Pull requests are welcome. For a larger change, open an issue first so we can agree on the
approach; to work on an open issue, say so in a comment on it.

## Pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org) for commit messages
  (`feat:`, `fix:`, `perf:`, `docs:`, `test:`, `refactor:`, `chore:`).
- Run the checks CI runs before you push:

  ```sh
  cargo fmt --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --all
  cargo deny check
  ```

  CI runs only the jobs a pull request needs (`.github/scripts/ci-scope.py`, #547); a skipped
  job still counts as passed for the merge:
  - documentation (top-level Markdown, `docs/`, `bench/`, `LICENSE`, `NOTICE`), `.github/`
    files that `ci.yml` does not use (other workflows, templates, `board.sh`), the Helm chart
    and `fuzz/` skip `test`, `audit` and `licenses`;
  - a release's version bump (manifests and lock files that differ only in the workspace's own
    versions, a new What's new entry) skips `test` and runs `audit` and `licenses`, which also
    run `.github/scripts/release-notes.sh --check` for the workspace version;
  - anything else runs them all: code, `ci.yml`, `.github/scripts/`, `docs/conformance.md`,
    the guide's sample data, and a guide chapter whose tested examples (`<!-- test: … -->`)
    change.

  After a merge, main and the release branches (`release/1.0.x`) run everything (except for
  documentation alone). A run there is never cancelled by the next merge: it finishes, and then
  the newest commit is tested (#1897). A push to a pull request does cancel its older run.

  A pull request with the label `do-not-merge` isn't tested (#1897): its `test` check fails and
  says so, and the other test jobs are skipped. Take the label off and the "Test when no longer
  held" workflow starts the CI run of the last commit again (on a pull request from a fork, start
  it by hand). That run tests the merge with the base branch as it was at the last push, so merge
  the base in first when it has moved. To have CI test a held pull request, take the label off
  until the run has started.

  The required `test` check is two jobs side by side (#586): `test-main` (format, clippy,
  `cargo test --all`, conformance, browser, client and Python tests) and `test-oxigraph` (the
  engine and server tests on Oxigraph's store, `TRIPLETRAIL_STORE=oxigraph`). A small job
  named `test` passes when both did, so a failure in either blocks the merge.

  The `chaos` job (#782) runs the failover chaos tests
  (`crates/tripletrail-server/tests/chaos.rs`): three `tripletrail serve` processes against an
  etcd container, a TCP proxy in the test that cuts members off, and a 64 MB tmpfs for the
  follower whose disk fills up. It is not part of the required `test`. To run them locally,
  start etcd and point the tests at it, and at a small file system you may fill:

  ```sh
  docker run -d --name etcd -p 127.0.0.1:2379:2379 gcr.io/etcd-development/etcd:v3.5.17 \
    etcd --listen-client-urls http://0.0.0.0:2379 --advertise-client-urls http://127.0.0.1:2379
  sudo mount -t tmpfs -o size=64m tmpfs /mnt/small && sudo chown "$USER" /mnt/small
  TRIPLETRAIL_TEST_ETCD=http://127.0.0.1:2379 TRIPLETRAIL_TEST_SMALL_DIR=/mnt/small \
    cargo test -p tripletrail-server --test chaos -- --test-threads 1
  ```

  Without `TRIPLETRAIL_TEST_ETCD` they are skipped (`TRIPLETRAIL_CHAOS_REQUIRED=1` makes that a
  failure, as in CI). `CHAOS_RUNS` in the job repeats them.

  CodeQL (`.github/workflows/codeql.yml`) scans actions, JavaScript/TypeScript and Python on
  every pull request, and Rust (about 25 minutes) only on main, weekly and by hand.

  `tripletrail`, `tripletrail-server`, `tripletrail-routing`, `tripletrail-pgr`, `tripletrail-rml`,
  `tripletrail-shacl`, `tripletrail-geo`, `tripletrail-fx`, `tripletrail-store` and `tripletrail-spatial` deny `unwrap`, `expect` and `panic!` outside tests (#400): return an error
  instead (`crate::internal` for a 500 that should not happen in the server, `PgrError` in pgr,
  `RmlError` in rml, `ShaclError` in shacl, `None` or an early return in routing; a poisoned lock
  is taken with `unwrap_or_else(PoisonError::into_inner)`). Where one truly cannot
  fail, allow it on that statement with a reason:
  `#[allow(clippy::expect_used, reason = "writing to a Vec cannot fail")]`. Tests may use them
  (`clippy.toml`).

  A change to the REST API or OGC API Features also passes `.github/scripts/lint-openapi.sh target/debug/tripletrail`
  (after `cargo build -p tripletrail-server`; needs Node.js): Spectral's OpenAPI rules on the
  definitions it makes, with no warning.

  A change to the web UI also passes its browser tests, which open Search, Map, Explore,
  Describe and Query in Chromium on the guide's sample network: see
  [crates/tripletrail-server/ui-tests](crates/tripletrail-server/ui-tests/README.md) (needs
  Node.js; Playwright and axe-core are dev dependencies only, never shipped).

  The `Security` workflow also runs on every pull request:
  - gitleaks scans the pull request's commits for secrets, with `.gitleaks.toml`. A test fixture that only looks like a secret goes in its allowlist, with a reason.
  - When `.github/` changes, zizmor lints the workflows and `dependabot.yml`. A rule turned off in `.github/zizmor.yml` says why.

  To run zizmor locally, use `pip install zizmor` and then `zizmor --offline --config .github/zizmor.yml .github/`.

  CodeQL (GitHub's default setup) analyses Rust, JavaScript, Python and the workflows.

  In workflows:
  - Pin each third-party action to a commit SHA with its version as a comment, for example `uses: actions/checkout@<sha> # v7.0.1`. Dependabot updates the pins.
  - Pass `${{ … }}` values to `run:` through `env:`, not inline.
  - Check out with `persist-credentials: false`.

- Add a test that fails without your change.
- A new endpoint (a path the server answers) is an entry in
  [`src/routes.rs`](crates/tripletrail-server/src/routes.rs) and a request in the access-control
  leak suite, `cargo test -p tripletrail-server --test leaks`. The suite asks two servers the
  same things as a caller who may read only some of the data, one server holding more than
  the caller may see, and fails when the answers differ. It also fails when a route of the
  routers is not in `routes.rs`, and when a route there is not asked: add the request to
  `compare()` in `tests/leaks.rs`, or, for a route that reads no data, an entry in its
  `EXEMPT` list with the reason. A new path or parameter of the OGC API, the map tiles, the
  REST API or the search goes into its `paths()`. A few random datasets and policies are asked a
  part of the same requests. After a change to who sees what, and before a release, ask more
  (about 25 seconds each):
  `LEAKS_SEEDS=1..100 cargo test -p tripletrail-server --test leaks random_ -- --nocapture`.
- A new function, aggregate, service function, endpoint or format has an input that makes it
  work hard in `crates/tripletrail-server/tests/heavy_inputs.rs`, which checks that it keeps to
  `--timeout` and `--query-memory`. `cargo test` asks a few of each kind, and fails for a name
  without an input. A plain function gets its arguments by itself: whether they make it work
  shows only when everything is asked, so ask yours, with a release build of the server:

      HEAVY_EXE=target/release/tripletrail HEAVY_ONLY=st:ST_Buffer \
        cargo test -p tripletrail-server --test heavy_inputs -- --ignored --nocapture
- A change to the id executor (`crates/tripletrail/src/id*.rs`, the kernels) passes
  `cargo test -p tripletrail --test id_executor_diff` (#585): random datasets and queries,
  each answered by the id executor and by the evaluator alone, before and after random writes,
  which must agree. A failure names the seed; `ID_DIFF_SEED=n` reruns it alone, and
  `ID_DIFF_SEEDS=200` runs more seeds than CI's 24. A query shape the executor gains is worth
  adding to its generator.
- A change to a query rewrite (`crates/tripletrail-spatial/src/`, `equality.rs`, `range.rs`)
  passes `cargo test -p tripletrail --test rewrite_diff` (#1703): random spatial joins and joins
  on values, each answered as usual and with the rewrites off, which must agree. A failure names
  the seed and prints a smaller query; `REWRITE_DIFF_SEED=n` runs that seed alone, and
  `REWRITE_DIFF_SECONDS=3600` with `--release` goes on with new seeds for an hour. The top of the
  test file gives the other settings.
- A change to replication (`crates/tripletrail-server/src/replication.rs`), to the store's log or
  to its checkpoints passes `cargo test -p tripletrail-server --test replica_equality` (#1608): a
  leader takes random writes, loads and compactions, its replica is cut off, and both are
  stopped and killed, after which the replica must hold every quad its leader does. A failure
  names the seed; `REPLICA_EQUALITY_SEED=n` runs it alone, and `REPLICA_EQUALITY_SECONDS=3600` goes
  on with new seeds for an hour. The top of the test file gives the other settings.
- A test or bench that needs a folder on disk makes it with
  `tripletrail_testdir::tempdir("name")` (crate `tripletrail-testdir`, a dev-dependency), not
  with `std::env::temp_dir().join(...)`: the folder is named `tripletrail-name-<random>` and is
  removed when the value is dropped, also when the test fails or panics. Keep it until a server
  or process that writes into it has stopped. To look at the files afterwards, run the tests
  with `TRIPLETRAIL_KEEP_TMP=1`: the folders are kept and their paths printed. CI fails when a
  test leaves a `tripletrail-*` folder behind.
- Keep the documentation true. A change users see (a command, option, endpoint, default, answer
  or page of the web UI) updates the [user guide](docs/guide/README.md) where it shows that
  part, or adds to it, and the reference page in `docs/` that describes it, and adds its
  CHANGELOG entry as a file of its own in [`changelog.d/`](changelog.d/README.md) (not in
  `CHANGELOG.md`, so that pull requests don't conflict on it). A fix for a release branch
  edits that branch's `CHANGELOG.md`, and until v0.4.0 is tagged a v0.4.0 item's pull request
  on main edits main's `## 0.4.0` section directly, with no fragment. The guide's examples
  run in CI (`cargo test -p tripletrail-server --test guide`), so a change that alters an answer
  the guide shows fails until the guide follows; see the guide's README for how its blocks are
  tested.
- A change that removes or changes public API (SPARQL extensions, endpoints, CLI options,
  configuration keys, the store format, client libraries) deprecates it first: see the
  [compatibility and deprecation policy](docs/compatibility.md). The commands and options,
  HTTP routes and SPARQL extension functions are listed in
  [`crates/tripletrail-server/api/surface.txt`](crates/tripletrail-server/api/surface.txt),
  and a test fails when they differ from it. Adding to them only updates the file:
  `UPDATE_API_SURFACE=1 cargo test -p tripletrail-server --bin tripletrail api_surface`. A
  line that goes away, by a removal or a rename, also needs its entry in `api/deprecations.txt`
  with the release that deprecated it.
- Don't commit data you may not publish, such as data received from a customer under a
  confidentiality agreement.

### Vendored crates

Each crate in `vendor/` is an upstream release with TripleTrail's changes on top, each marked with
a `tripletrail` comment and listed in its `TRIPLETRAIL.md`, whose `Base:` line names the release.
The weekly Vendored crates workflow (`.github/scripts/vendor-versions.py`) files an issue when one
is behind. To catch it up, replace the sources with the new release, apply every listed change
the release does not already have, update the `Base:` line and the list, and run the tests the
file names. Use one pull request per crate family (decision record 0018).

These crates, all but `tiny_http`, have names of their own (`tripletrail-spareval`), with the library name
unchanged, so the code still says `use spareval::…`. A `[patch]` section would not reach the projects
that depend on `tripletrail`. Name a copy in `Cargo.toml` as a path dependency with `package = …`.

## Releasing

1. Set the version in `[workspace.package]` of `Cargo.toml` (and run `cargo check` so
   `Cargo.lock` follows).
2. Gather the entries of `changelog.d/` into `CHANGELOG.md`:
   `.github/scripts/changelog.py release 1.2.3` writes them as `## 1.2.3 - <today>` below
   `## [Unreleased]`, one `###` section each (Upgrading, Added, Changed, …), and deletes the
   files. Then edit the section for users: a short summary under the heading, and what to do
   when upgrading under `### Upgrading from 1.2.2`. A patch release cut from a `release/1.2.x`
   branch, where fixes edit `CHANGELOG.md` directly, renames that branch's `## [Unreleased]`
   to `## 1.2.3` instead and starts a new, empty one above it.
3. Add the release's entry at the top of `crates/tripletrail-server/ui/whats-new.json` (the web
   UI's "What's new"; a test checks that its newest entry is the crate version), and set the
   same version in `python/Cargo.toml` (then `cargo update --manifest-path python/Cargo.toml -w`)
   and `clients/js/package.json`. Set both `version` and `appVersion` to it in
   `deploy/helm/tripletrail/Chart.yaml`: `appVersion` is the image that the chart installs
   (#1631).
4. Check with `.github/scripts/release-notes.sh --check 1.2.3`, merge, wait until main's CI
   run passes (the release pull request itself skips `test` when it only bumps versions), then
   tag `v1.2.3` on main and push the tag. The tag is `v` and the version exactly as `Cargo.toml` has it: a
   release candidate is `v0.1.0-rc.2`, with the dot, not `v0.1.0-rc2`.
   The Docker image workflow refuses any other tag before it builds anything (#1209); check a tag
   first with `GITHUB_REF_TYPE=tag GITHUB_REF_NAME=v1.2.3 .github/scripts/tag-version.sh`.
   Creating the release on GitHub's Releases page with that new tag on main works too: it
   pushes the tag, and the workflow adds the files and, when the release has none, the notes.
5. Merge the upgrade fixture's pull request, "test(upgrade): the 1.2.3 upgrade fixture", that the
   "Release" workflow opens after the release (#518), so that every later build is tested on the
   datasets this release writes (#431). It holds `tests/upgrade/fixtures/1.2.3/`, made by
   `crates/tripletrail-server/tests/upgrade/make-fixture.sh` with the release's Linux binary,
   and the release's line in `tests/upgrade/formats.tsv`. A pull request the workflow opens
   starts no workflow, so run CI on its branch first (Actions → CI → Run workflow). Until it is
   merged, CI's "upgrade-fixtures" job fails on main. The workflow needs "Allow GitHub Actions
   to create and approve pull requests" (Settings → Actions → General); without it, run
   `make-fixture.sh 1.2.3 path/to/tripletrail-1.2.3` yourself and open the pull request. See
   [docs/store.md](docs/store.md) ("Upgrades in place").
6. When a minor release (`1.2.0`) is tagged on main, or its branch `release/1.2.x` is cut from
   main before the tag, move main to the development version of the next release it works
   towards, `1.3.0-dev`: in `[workspace.package]` of `Cargo.toml`, `python/Cargo.toml` and
   `clients/js/package.json`, then `cargo update -w` for `Cargo.lock`, `python/Cargo.lock` and
   `fuzz/Cargo.lock`. In `deploy/helm/tripletrail/Chart.yaml`, set `version` to it and put
   `appVersion` back to `"main"`. A build from main then says it is newer than every release, and a test
   fails when it says an older one (#900). Patch releases (`1.2.1`) are cut from the
   `release/1.2.x` branch and leave main's version as it is. A fix for such a release lands on
   main first, then goes to `release/1.2.x` in a backport pull request. `release-notes.sh --check` asks a
   `-dev` version for no CHANGELOG section or What's new entry, and the "Release" workflow
   refuses a `-dev` tag: a release sets its own version first (step 1).
7. A release candidate (`1.0.0-rc.1`) is cut from main in the same way, steps 1 to 4, with its own
   CHANGELOG section and What's new entry. It gets no upgrade fixture. The docs keep naming the
   last release in their examples. The workflow marks it as a pre-release. Cut the release's branch
   (`release/1.0.x`) at the merge commit and tag the candidate there. While main carries the
   candidate's version, CI refuses new `changelog.d/` files, so move main to the next `-dev`
   version right after (step 6). Fixes land on main first and are backported to the branch, from
   which the next candidate and the release are tagged. The release's own section takes in its
   candidates' sections.

The "Release" workflow then builds `tripletrail` for Linux (x86_64, aarch64), macOS (x86_64,
arm64) and Windows (x86_64). Each archive holds `LICENSE`, `NOTICE` and
`THIRD_PARTY_LICENSES.md`: every crate linked into the binary with its license and the license
texts it ships, written by `.github/scripts/third-party-licenses.py` (run it locally after
`cargo fetch --locked` to see the list). It publishes them as a GitHub release with `SHA256SUMS` and
a CycloneDX 1.5 SBOM each for the binary and the Python package, made by `cargo-cyclonedx` from the
lock files (`tripletrail-1.2.3.cdx.json`, `tripletrail-python-1.2.3.cdx.json`), and the guide and the
reference as web pages (`tripletrail-docs-1.2.3.tar.gz`, built by `docs/site/build.mjs`), and
the notes are the CHANGELOG section followed by the commits since the last tag, grouped by
type. Every file of the release gets `<file>.sigstore.json`, a keyless cosign signature by the
workflow's identity, which the job checks before publishing (a dry run signs too, so its
branch shows in Sigstore's public log). Starting the workflow by hand does a dry run that keeps
everything as a workflow artifact. "Docker image" and "Helm chart" sign what they publish the same way, unless the
repository variable `COSIGN_SIGN` is `false`. The tag also starts "Docker image", which publishes the image as `1.2.3`, `1.2` and
`latest` (a pre-release tag such as `v0.1.0-rc.3` publishes only `0.1.0-rc.3`, so `latest` stays
on the last release), and "Helm chart" with "publish" ticked publishes the chart. That has not been done so far:
the docs install the chart from a checkout of a release tag, so a release has no chart version
to move in them, and the tag they name keeps working.

The same run builds the Python wheels (each with `THIRD_PARTY_LICENSES.md` for `python/Cargo.lock`; there
is no source package, which would need the workspace and `vendor/` around `python/`) and packs
the JavaScript client.
After the GitHub release, it publishes them to PyPI (`tripletrail`) and npm
(`@matdata/tripletrail-client`, a pre-release under the `next` tag), each only while the repository
variable `PUBLISH_PYPI` or `PUBLISH_NPM` is `true`. A wheel that fails to build does not hold back
PyPI: the other wheels are published, and re-running the failed jobs uploads the missing one
later. Both use trusted publishing (no token):
the publisher on pypi.org and npmjs.com names `Matdata-eu/tripletrail`, the workflow
`release.yml` and the environment `pypi` or `npm`. PyPI takes a "pending" publisher before the
project exists. npm does not, so the client's first version is published once by hand, by a
member of the `matdata` npm organisation (`cd clients/js && cp ../../LICENSE ../../NOTICE . &&
npm publish --access public`), and its trusted publisher is added after that. The Rust crates are not published to crates.io: they
build on the copies in `vendor/`, which are not published either. A Rust
project takes them from Git, as [docs/library.md](docs/library.md#add-it-to-your-project) says;
`.github/scripts/library-project.py` builds that page's project against the checkout, in CI too.

### A release without macOS

GitHub sometimes has no macOS machine for a release. It then cancels the macOS jobs, after up to an
hour. The release goes ahead without them (#1958): the run's warnings and the top of the release
notes name the files that are missing, and PyPI, npm and the upgrade fixture get theirs.

To add the macOS files, open the release's run within 14 days and choose "Re-run failed jobs". It
adds the archives and the wheel, writes `SHA256SUMS` and the signatures again, and takes the note
out. The other files stay the same, and what is on npm or on `main` already is left alone. After
14 days GitHub has removed the files the run built, and only "Re-run all jobs" is left, which
builds every file again.

A macOS build that fails or runs out of time stops the release, as on the other platforms. A run
that someone cancels publishes nothing more.

## Security issues

Please don't report vulnerabilities in public issues. See [SECURITY.md](SECURITY.md).

Advisories against dependencies are checked every day, also when no code changed: the
"Advisories" workflow runs `cargo audit` on `Cargo.lock` and `python/Cargo.lock` and, on an
advisory, opens one issue labelled `security` (or comments on the open one when the list of
advisories changes). Fix it by updating the dependency, or by adding the advisory to
`.cargo/audit.toml` with the issue that removes it, and close the issue. A push to a branch named
`advisories-test/…` runs the workflow too, to try a change to it with a lock file that has an
advisory; close the issue it opens and delete the branch after.
