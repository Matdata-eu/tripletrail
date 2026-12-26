# 1. Install TripleTrail

TripleTrail is one program, `tripletrail`. It runs the server, and it also has commands to load,
validate and transform data without one. Pick the way to get it that suits you.

## With Docker (no build needed)

If you have [Docker](https://docs.docker.com/get-docker/), the published image,
`ghcr.io/matdata-eu/tripletrail`, has everything. Its tags are `latest`, each minor version
(such as `0.7`) and each release (such as `0.7.0`); pin one of the last two to choose when you
upgrade.

Start it, keeping its data in a Docker volume. The image listens on every interface, so
it starts only when changes need a token: pick two secrets and pass them in.

```sh
export TRIPLETRAIL_UPDATE_TOKEN=change-me TRIPLETRAIL_ADMIN_TOKEN=change-me-too
docker run -p 7878:7878 -v tripletrail-data:/data \
  -e TRIPLETRAIL_UPDATE_TOKEN -e TRIPLETRAIL_ADMIN_TOKEN ghcr.io/matdata-eu/tripletrail
```

Queries stay open to anyone who reaches the port; writes need the update token and the `/$/`
admin calls the admin token ([chapter 12](12-access-control.md) limits reads too). Without
both tokens or `--auth-config` it stops with an error that names the three ways out. To try it
on your own machine without any, add `-e TRIPLETRAIL_OPEN=true`: it then starts with a warning
that anyone who reaches it may change data and manage datasets.

To run the other commands of this guide in the container on the files of the current folder,
put `docker run --rm -u "$(id -u):$(id -g)" -v "$PWD:/work" -w /work ghcr.io/matdata-eu/tripletrail`
where the guide writes `tripletrail`. For example:

```sh
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD:/work" -w /work ghcr.io/matdata-eu/tripletrail \
  validate --data network.ttl --shapes shapes.ttl
```

To build the image yourself from a checkout of the source instead, run
`docker build -t tripletrail .` in it and use `tripletrail` as the image's name.

## From a release

Releases publish ready-made binaries for Linux, macOS and Windows on the
[releases page](https://github.com/Matdata-eu/tripletrail/releases). Unpack the archive and put
`tripletrail` (`tripletrail.exe` on Windows) somewhere on your `PATH`.

Each release also has `SHA256SUMS`, to check a download with `sha256sum --check --ignore-missing
SHA256SUMS`, and two CycloneDX SBOMs that list every crate built in and its version:
`tripletrail-<version>.cdx.json` for the binary and `tripletrail-python-<version>.cdx.json` for the
Python package. A dependency scanner such as Dependency-Track or Grype reads them.

### Check a download

Every file of a release, `SHA256SUMS` included, is signed by the workflow that built it, with
[cosign](https://docs.sigstore.dev/cosign/system_config/installation/) and no key to keep: the
signature and its certificate are in `<file>.sigstore.json` beside it. With cosign installed,
this checks that an archive was built by TripleTrail's release workflow from a version tag:

```sh
cosign verify-blob tripletrail-<version>-x86_64-unknown-linux-gnu.tar.gz \
  --bundle tripletrail-<version>-x86_64-unknown-linux-gnu.tar.gz.sigstore.json \
  --certificate-identity https://github.com/Matdata-eu/tripletrail/.github/workflows/release.yml@refs/tags/v<version> \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

It prints `Verified OK`. To check several files, check `SHA256SUMS` the same way, then the files
against it with `sha256sum --check --ignore-missing SHA256SUMS`. A release with no
`.sigstore.json` files was made before signing began. The Docker image and the Helm chart are
signed too: see [the server's image](../server.md#quick-start).

## From source

You need [Rust](https://rustup.rs) 1.95 or later. Building takes a few minutes the first
time:

```sh
git clone https://github.com/Matdata-eu/tripletrail
cd tripletrail
cargo install --locked --path crates/tripletrail-server
```

This puts the `tripletrail` command in `~/.cargo/bin`, which `rustup` adds to your `PATH`. Check
that it works:

<!-- test: run -->
```sh
tripletrail --help
```

<!-- test: output contains -->
```text
Usage: tripletrail <COMMAND>
```

## Python

TripleTrail is also a Python package that runs the engine inside your Python process, with the
same functions and no server. For Python 3.9 and later, install it from PyPI:

```sh
pip install tripletrail
```

Its wheels are ready-made for Linux (x86_64, aarch64), macOS (Intel and Apple silicon) and
Windows (x86_64), so it needs no Rust. `pip install "tripletrail[rdflib]"` adds the rdflib
store plugin. On another platform, build it from a checkout of the repository instead (it needs
Rust): `pip install ./python`.

The package has type hints, so your editor completes and checks calls. See
[the Python package](../../python/README.md) for what it offers.

## What you have now

| Command | What it does | Guide |
|---|---|---|
| `tripletrail serve` | Runs the server: SPARQL endpoints, web UI, map, APIs | [2](02-first-steps.md) |
| `tripletrail load` | Loads big files into a dataset on disk, fast | [3](03-data.md) |
| `tripletrail lift` | Turns CSV, JSON, XML, spreadsheets and other files into RDF | [7](07-lifting.md) |
| `tripletrail validate`, `infer`, `entail` | SHACL validation, rules and reasoning | [6](06-validation-and-reasoning.md) |
| `tripletrail pipeline run` | Runs a whole ETL described in a `pipeline.yaml` | [8](08-pipelines.md) |

`tripletrail <command> --help` lists every option of a command.

Next: [your first dataset and query](02-first-steps.md).
