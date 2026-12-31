# TripleTrail Enterprise

TripleTrail is open core: the engine, the server and almost every feature are Apache-2.0. A small
set of features for larger organisations (central sign-on, row-level data governance, audit and
team process) is sold as TripleTrail Enterprise, with a subscription that includes updates and
support.

This page covers the build, the licence key and how customers get updates. It is for
Matdata and for customers' operators.

## Two builds from one tree

| | Open (Apache-2.0) | Enterprise |
|---|---|---|
| Build | `cargo build -p tripletrail-server` | `cargo build -p tripletrail-server --features enterprise` |
| Image | `ghcr.io/matdata-eu/tripletrail` | `docker build --build-arg EDITION=enterprise .`, published as `ghcr.io/matdata-eu/tripletrail-enterprise` |
| Binary | `tripletrail` | `tripletrail` (the same name, so scripts do not change) |
| Downloads | [releases](https://github.com/Matdata-eu/tripletrail/releases) of this repository | [releases](https://github.com/Matdata-eu/tripletrail-enterprise-releases/releases) of `Matdata-eu/tripletrail-enterprise-releases` |
| `tripletrail --version` | `0.7.0` | `0.7.0 (enterprise)` |
| `GET /$/server` | `"edition": "open"` | `"edition": "enterprise"` |

The enterprise code lives in `crates/tripletrail-enterprise`, which is proprietary (see its
`LICENSE`), `publish = false`, and only compiled with the cargo feature `enterprise`. It is kept
in a private repository, which builds this repository's code with that crate added. The open release workflow and the open image build only the default
features.

The enterprise image is public: anyone can pull it, with no account or token.
`docker run -e TRIPLETRAIL_UPDATE_TOKEN=… -e TRIPLETRAIL_ADMIN_TOKEN=…
ghcr.io/matdata-eu/tripletrail-enterprise` starts a server that checks its licence at start
(below); like the open image, it needs both tokens or `--auth-config` (single sign-on included)
to start on its open port. Without a licence that covers them, the enterprise features stay off and the
server works as the open edition, with the reason in the log.

## The licence key

A licence is one line of text:

```text
ttlic1.<payload>.<signature>
```

The payload is JSON (base64url) naming the licence id, the customer, the issue and expiry
dates, the enterprise features it unlocks (or `*` for all), and optionally the most nodes and
CPU cores it covers and a note. The signature is Ed25519 over the payload, checked against the
public keys built into the binary. **TripleTrail never contacts anything to check a licence**: it
works on closed networks.

### Giving TripleTrail the licence

```sh
tripletrail serve --license-file /etc/tripletrail/license.txt …
# or
TRIPLETRAIL_LICENSE_FILE=/etc/tripletrail/license.txt tripletrail serve …
TRIPLETRAIL_LICENSE="ttlic1.…" tripletrail serve …   # the text itself (wins over the file)
```

In Docker or Kubernetes, mount the licence as a secret file and set `TRIPLETRAIL_LICENSE_FILE`.

### Checking a licence

```sh
tripletrail license inspect license.txt
```

```text
Licence:   2026-001
Customer:  Example Rail AS
Issued:    2026-11-14
Expires:   2027-11-13
Features:  audit, sso
Max nodes: 3
Key:       95322a17
Status:    valid
```

It exits 0 when the licence unlocks the enterprise features and 1 otherwise; `--json` prints
the same JSON as `GET /$/license` on a running server. That endpoint is part of the admin API
and is open to the same callers as `GET /$/server`: with access policies on, only
`tripletrail:admin` and `tripletrail:monitor`.

In the web UI, administrators see the licence on the **Server** page: its standing, holder,
features and last day, and what stops when it lapses. In its last 30 days, in the grace period
and after it, or when the server refuses it, a warning is over every page of the admin UI; it can
be closed for the browser session. Nobody else sees either. For alerts, `/$/metrics` has
`tripletrail_license_expiry_timestamp_seconds`, the end of the licence's last day (UTC); without
a licence that the server accepts it is absent.

### What happens when a licence expires

A licence never stops the server.

| When | What happens |
|---|---|
| More than 30 days left | Nothing; the start log names the licence. |
| The last 30 days | Everything works. A warning at start and once a day in the log, in `/$/license` and over the pages of the admin UI. |
| Up to 30 days after expiry (grace) | Everything still works, with the same warnings. |
| Later | The enterprise features turn off. The open features keep working. |
| No licence, a changed licence, or an unknown key | As after the grace period, with the reason in the log. |
| More cores than the licence covers | A warning only. |
| An audit log runs, the licence does not cover `audit` | It goes on, with a warning at start, daily and in `/$/license`; a new log does not start. |

Features that protect data are the exception: row-level policies keep being enforced after a
licence lapses (only changing them turns off), so a lapsed licence never exposes data.

## Single sign-on

Callers can sign in with the access tokens of an OpenID Connect provider (Keycloak, Entra ID,
Okta, …), sent as `Authorization: Bearer`: `auth.oidc` in the auth configuration lists the
issuers trusted, the audience, and how claims become the caller's agent and groups. See
[single sign-on](server.md#single-sign-on-oidc) for the configuration (#198). It is `sso` in
a licence: without a licence that covers it, tokens are refused (401, with the reason), and
API keys and passwords keep working. The open build does not start with `auth.oidc`.

With a `browser` client, people also sign in to the web UI with the provider (the
authorization code flow with PKCE; the server exchanges the code and keeps the session, the
browser holds an `HttpOnly` cookie). See
[signing in with a browser](server.md#signing-in-with-a-browser).

Signatures are checked with the keys the provider publishes (JWKS), fetched by the server
itself: the provider must be reachable from it.

### The tools app

The end-user tools at `/~/` (search, map, explore, describe, query) sign in with the same
provider. A browser that opens one of their pages without credentials goes to the provider and
comes back to that page; their **Sign in** offers the provider beside an API key, and **Sign
out** ends the session. By default, Sign out does not sign out at the provider, which may still
know the browser (for shared computers, `signOutAtProvider`
[signs out there too](server.md#signing-out-at-the-provider-too)): on a server that reads
nothing without credentials (no `anonymous`), the tools then show a **You are signed out** page with **Sign in** instead of loading the page again, which
would sign the browser in again at once. That page holds no data and stays until someone signs
in, which leads back to the page signed out from. With anonymous reading, the page loads again
and reads anonymously. A session that ends while a page is open signs in again at the next
data call, back to the same page. With `--ui tools` (no admin UI), a sign-in that names no page
comes back to `/~/`. The admin UI and the tools share one public origin and one session cookie
(`SameSite=Lax`). See [signing in with a browser](server.md#signing-in-with-a-browser).

The tools send `X-TripleTrail-Client: tools` with their requests, and the audit log names it
on each line as `app`. Their changes are logged like any other; their queries and other reads
only with `--audit-reads`. The header is a hint from the browser, not proof: the agent on the
line is who signed in. That includes the describe tool's page, which the app asks for and shows
in its frame, the Map's collections, facets and tiles, and the downloads (#1431). One request
cannot carry it: a static bundle of the tools on another origin than the server (#47) lets its
frame ask for the describe page itself, and that page request has no `app`.

## Audit log

`tripletrail serve --audit-log FILE` keeps a record of who changed what (#207): a JSON line for
each change and admin call and each refused attempt at one, with what it did to each graph
(`--audit-reads` adds queries and other reads; `--audit-syslog` sends the lines on to a
syslog collector too; `tripletrail audit report FILE` sums it up by agent and dataset), chained by SHA-256 hashes so that
tampering shows, checked with `tripletrail audit verify FILE`. See
[operations](server.md#operations). It comes with the Enterprise build (the open build has no
`--audit-log`).

Starting a new audit log needs a licence that covers `audit` (enterprise #228): a missing or
empty file, or one that holds only a line cut off, is a new log, and without such a licence the
server does not start and says why. A log that is already running (its last complete line is a
line of the chain) goes on whatever the licence says, since a record of changes that stopped
when a licence lapsed, or had not been renewed in time, would have gaps exactly where they
matter. While it runs without a licence that covers it, the log warns at start and once a day,
and `GET /$/license` has `"auditLog": {"running": true, "licensed": false, "message": …}`
(`licensed: true` with one; no `auditLog` without `--audit-log`).

Each `start` line names the licence the server ran under (`licence`: `id`, `kid`, `customer`,
`expires`, `standing`), never the licence itself, or `null` without one. Logs written before
this have no `licence` and still open. Rotating the log by hand makes a new file, so it needs the
licence: rotate while the licence is valid, run `tripletrail audit verify` on each closed file
and keep its last hash. The check is not copy protection: a copied log counts as running.
`tripletrail audit verify` and `tripletrail audit report` need no licence.

The line of a change under `/$/access` has a `change` that says what was changed (enterprise #262),
also when it was refused or failed, which the line's `outcome` says:

| `kind` | What else `change` holds |
|---|---|
| `key`, `revokeKey` | The key's `id`, `agent`, `label`, `groups`, `datasets` (`null`: all) and `expires`. Never the key or its hash. A key that was not made has no `id`. |
| `policy`, `removePolicy`, `shape`, `removeShape` | The `dataset`, the `id` of the policy or of the row rule's shape, and the dataset's policy file `before` and `after`: its `sha256` and its number of `statements`. |
| `anonymous` | `anonymous`: whether it was turned on. |
| `restore` | The `version` put back, and the `files` that it changed, each with `before` and `after`. |

The `after` of one policy change is the `before` of the dataset's next one, so an edit of the file
by hand in between shows. The first `before` of a dataset without policies of its own is the copy
of the default policies that its new file starts from. With reviewed access changes, `proposal`
has the proposal's number, `by` whom it was proposed, and what the request `asked`: `propose`,
`approve` or `reject`. Only an approved change has `before` and `after`.

```json
{"event":"admin","path":"/$/access/keys","status":201,"outcome":"done","agent":"https://example.org/people/ann","change":{"kind":"key","id":"e8cc3d93","agent":"https://example.org/apps/loader","label":"Loader","groups":["editors"],"datasets":["kg"],"expires":"2027-06-30"}}
```

(Shortened: a line also has the members that [operations](server.md#operations) lists.)

When the log cannot be written, such as on a full disk, changes go on and the next line says how
many entries are missing (`lost`); `audit verify` reports it and exits 3. `--audit-required`
refuses changes instead until the log can be written again (enterprise #255); see
[operations](server.md#operations).

## Reviewed access changes

`"review": true` in the auth configuration (#207) makes every change of who may read and write
made through `/$/access` (policies, anonymous access, restores, keys for admins) a proposal
that a second admin approves: `GET /$/access/proposals`, `POST /$/access/proposals/{n}/approve`
or `…/reject`. Nobody approves their own proposal, the built-in `--admin-token` cannot propose
or approve, and no change is accepted while viewing as someone else. See [the access admin API](server.md#dataset-access-with-policies). Like the
audit log, it does not depend on the licence: a safeguard that lapsed with a licence would
fail exactly when nobody is watching.

## Proposed shape changes

On a dataset whose shapes come from a git repository, the shapes editor's changes can be
proposed as a pull request (GitHub) or merge request (GitLab) instead of being made on the
server (#145, licence feature `review`): `POST /$/datasets/{ds}/shapes/proposals`. The server
commits the changed files on a new branch through the forge's API, the repository's review
decides, and the merge goes live through the push webhook. On the Shapes page, **Propose as a pull request…** (on Changes)
opens the pull request from the changes made there, and **Proposals** lists them. Besides the
dataset's admins, the agents and groups in `datasets.<name>.shapeEditors` of the auth
configuration (SSO groups, say) may propose: editors propose, the forge's reviewers approve,
and the audit log records who did what. See [the shapes API](server.md#proposed-shape-changes-tripletrail-enterprise).

## Row-level policies

Row rules of access policies (`sg:visibleIf`, `sg:hideProperties`, `sg:editableIf`; see
[access control](server.md#dataset-access-with-policies) and the guide's
[chapter 12](guide/12-access-control.md#rows-hidden-from-some-callers)) are an enterprise
feature, `row-policies` in a licence (#818).

- **The open build** cannot enforce them, so it never pretends to: a server does not start
  with a policy file that has row rules, a reload of such a file is refused (the policies in
  force stay), and a query under row rules through the library is refused. The message says
  they need TripleTrail Enterprise.
- **The enterprise build** enforces them always, whatever the licence says: with a valid
  licence, during its grace period, after it lapses, and without one.
- **Changing them** needs a licence that covers `row-policies` and is valid, expiring or in its
  grace period. Otherwise the access pages refuse, with `403`, a policy write, a removal or a
  restore of the access history that changes a policy file with row rules (before or after
  the change, or a restore whose version does not have such a file, since its configuration
  may no longer name it); changes to files without row rules work as before. Files changed on disk are
  still loaded, so the rules in force are always the ones in the files.
- `GET /$/license` has `rowPolicies`: `inUse` (a policy has row rules), `enforced`, `editable`
  and, when they cannot be changed, the `reason`. The start log warns when row rules are in
  use and cannot be changed.
- **The Access page** lists the row rules of each policy and builds new ones from the data,
  without Turtle: from a template (own records, by organisation or region, by status, hide
  personal data, embargo until a date), a class and conditions on its properties, or
  a copy of one of the dataset's own shapes, which says when that shape has changed since,
  with a preview of what a caller would see before the rule is saved (see the guide's
  [chapter 12](guide/12-access-control.md#try-a-rule-before-you-save-it)). The preview works
  without a licence; saving needs one, as above.

### Row rules and entailment

What a [kept entailment](validation-and-reasoning.md#rdfs-entailment) (`--rdfs`, `--owl-rl`, or
`entailment=` in the admin API) infers follows from every row of the dataset, and an inferred
triple does not say from which. So callers under rules that hide rows or properties
(`sg:visibleIf`, `sg:hideProperties`) do not read the graph the entailment is kept in, also with
`sg:readAllGraphs`: every way of reading answers from the data as it is written. The rules are
judged on the data and the inferred triples, so a rule for a class also hides what is only
inferred to be of that class. Callers whose rules are `sg:editableIf` only read the inferred
triples as before.

- **Keep the entailment in the usual graph**, `urn:tripletrail:inferred`. It is left out on every
  server, also on a replica and where the entailment is no longer kept. A graph with a name of
  its own (`--rdfs kg=GRAPH`, `entailmentGraph=`) is left out only by the server that keeps the
  entailment there. The start log and the admin API's answer (`warning`) say so when a dataset
  with row rules uses one.
- **Other graphs made from the whole dataset are data**: what a [pipeline](server.md#pipelines) or
  `tripletrail infer` writes to a graph (other than the usual one) is read by whoever may read
  that graph. Do not grant such a graph to callers under row rules: give them `sg:readGraph` for
  the graphs they need instead of `sg:readAllGraphs`.

### How they are applied

In the code, the open engine keeps what a query needs to apply row rules (the rules, the row
filter the store scans with, the cache of compiled filters) and a `RowCompiler` hook;
compiling and judging the rules is `tripletrail_enterprise::rows`, which the enterprise server
installs at start. Their tests run with
`cargo test -p tripletrail-enterprise --features rows` and
`cargo test -p tripletrail-server --features enterprise --lib --test auth --test license --test guide`.

A count of one triple pattern under a row filter (`SELECT (COUNT(*) AS ?n) WHERE { ?o a
ex:Offer }`) is read from the store's counts when the filter cannot hide any of the pattern's
quads (a hidden property while another is counted, a fixed subject or object it does not
hide). Otherwise the quads are read once, and the count of a pattern of 1,024 quads or more is
kept on the filter for the store version, so the next caller with the same filter is answered
from it (enterprise #140).

A scan through a row filter tests each quad it reads. When a pattern's count through the
filter is its count in the store (the products, under a rule on offers), its later scans on
that version read it without the filter (enterprise #144): learned once per store version for
a pattern of 1,024 to 262,144 quads.

What a filter hides is also worked out once per store version by predicate (#889): the quads
of each hidden resource, of the references to one, and of the properties hidden on some
resources. A scan of 1,024 quads or more of a predicate none of them has reads without the
filter (a star join over a class no rule targets), and the count of each predicate
(`?s ?p ?o GROUP BY ?p`) is the store's less the hidden quads. The counts of each class
(`?s a ?c GROUP BY ?c`) and of each value of another pattern read the pattern's quads once
through the filter, and are kept on the filter for the store version, as the counts above.
A query under row rules is answered by the id executor as one without them is, reading
through the filter, and the data profile a restricted caller's map and shapes are made from
counts its classes on ids. An `ORDER BY ?v LIMIT k` over a numeric predicate reads the
predicate's value-ordered column (#924), which holds the values of hidden quads too: the rows
are joined from the best values through the filter, and more values are taken while too few
rows are seen, so a hidden row never shows. The spatial index such a caller's spatial
filters read leaves out the geometries that only hidden quads have (#925); they are found from
the filter's hidden quads, and when there are none the shared index is read. The filters of
the anonymous caller, of each group of a policy with
row rules and of the API keys of each agent such a policy names are computed in the
background at start and after a write, with what is worked out by predicate, so that their
first reads do not wait for them. Such a compute stops after half an hour, with a line in the
log that names the rules' shapes, and is tried again after as long. Reads under those rules see
the data as it was when they were last computed, or compute them within their own timeout. A
shape with a path that leads from each node to many others takes that long.

## Updates

- Releases are versioned (`vX.Y.Z`) and built from the same tag in both editions.
- Each release of the enterprise image is published to the public
  `ghcr.io/matdata-eu/tripletrail-enterprise`, tagged with its version. Pulling it needs no
  token; what a server may do with it depends on its licence. An expired licence keeps everything
  working for a 30-day grace period, after which the enterprise features turn off and the open
  features keep working (see [what happens when a licence
  expires](#what-happens-when-a-licence-expires)).
- Releases after 0.3.4 also come as standalone binaries, published as the
  [releases](https://github.com/Matdata-eu/tripletrail-enterprise-releases/releases) of the public repository
  `Matdata-eu/tripletrail-enterprise-releases`: `tripletrail-enterprise-<version>-<target>.tar.gz`
  (Windows `.zip`) for Linux (x86_64, aarch64; glibc 2.36 or later), macOS (aarch64, x86_64)
  and Windows (x86_64). Each archive holds `tripletrail` (`tripletrail.exe`), the enterprise
  licence, this repository's `LICENSE` and `NOTICE`, and the third-party licences. Like the
  image, a binary without a licence runs as the open edition. Every file and `SHA256SUMS` has a
  cosign signature beside it (`<file>.sigstore.json`), made by the enterprise release workflow:

  ```sh
  cosign verify-blob tripletrail-enterprise-0.7.0-x86_64-unknown-linux-gnu.tar.gz \
    --bundle tripletrail-enterprise-0.7.0-x86_64-unknown-linux-gnu.tar.gz.sigstore.json \
    --certificate-identity https://github.com/Matdata-eu/tripletrail-enterprise/.github/workflows/release.yml@refs/tags/v0.7.0 \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com
  ```
- LTS branches (`release/N.x`) get security and data-loss fixes for the period in the support
  policy of the Enterprise contract.
