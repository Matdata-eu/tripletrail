- [docs/library.md](docs/library.md) now covers transactions, threads, stopping a query, errors,
  panics and backups for a Rust application that embeds the engine, with examples that CI builds and
  runs. It says that `panic = "abort"` is not supported (#2237).
- `tt:geomBetweenKm` with `NaN` for a kilometre is unbound without a caught panic in the log (#2237).
