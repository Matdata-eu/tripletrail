//! The public API that a 1.x release keeps (#553): the command line, the HTTP routes and the
//! SPARQL extension functions, one line each, checked against `api/surface.txt`.
//!
//! The test fails when the list differs from the file. An addition only needs the file
//! updated (`UPDATE_API_SURFACE=1 cargo test -p tripletrail-server --bin tripletrail
//! api_surface`). A line that goes away, by a removal or a rename, also needs an entry in
//! `api/deprecations.txt` that names the release which deprecated it, as
//! `docs/compatibility.md` asks.

use super::Cli;
use clap::CommandFactory;
use std::collections::BTreeSet;

/// The arguments whose default depends on the machine (its cores): written as `machine`.
const MACHINE_DEFAULTS: &[&str] = &["threads"];

/// Every line of the public surface, sorted.
fn surface() -> BTreeSet<String> {
    let mut lines = BTreeSet::new();
    command(&Cli::command(), "", &mut lines);
    for route in tripletrail_server::routes::routes() {
        lines.insert(format!("route {route}"));
    }
    for f in tripletrail::extension_functions() {
        lines.insert(format!("function {}", f.as_str()));
    }
    for f in tripletrail::extension_aggregates() {
        lines.insert(format!("aggregate {}", f.as_str()));
    }
    for s in tripletrail::extension_services() {
        lines.insert(format!("service {}", s.as_str()));
    }
    lines
}

/// The subcommands and options of `cmd`, below `path` (`""` for the binary itself). Hidden
/// ones are left out: they are not documented, so not public API.
fn command(cmd: &clap::Command, path: &str, lines: &mut BTreeSet<String>) {
    let path = if path.is_empty() {
        "cli".to_owned()
    } else {
        format!("{path} {}", cmd.get_name())
    };
    if path != "cli" {
        let aliases: Vec<&str> = cmd.get_all_aliases().collect();
        lines.insert(if aliases.is_empty() {
            path.clone()
        } else {
            format!("{path} [aliases: {}]", aliases.join(", "))
        });
    }
    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        let id = arg.get_id().as_str();
        let mut line = match (arg.get_long(), arg.get_short()) {
            (Some(long), Some(short)) => format!("{path} --{long} -{short}"),
            (Some(long), None) => format!("{path} --{long}"),
            (None, Some(short)) => format!("{path} -{short}"),
            (None, None) => format!("{path} <{id}>"),
        };
        let aliases: Vec<String> = arg
            .get_all_aliases()
            .unwrap_or_default()
            .into_iter()
            .map(|a| format!("--{a}"))
            .collect();
        if !aliases.is_empty() {
            line += &format!(" [aliases: {}]", aliases.join(", "));
        }
        if let Some(env) = arg.get_env() {
            line += &format!(" [env: {}]", env.to_string_lossy());
        }
        let defaults: Vec<String> = arg
            .get_default_values()
            .iter()
            .map(|v| v.to_string_lossy().into_owned())
            .collect();
        if MACHINE_DEFAULTS.contains(&id) && !defaults.is_empty() {
            line += " [default: machine]";
        } else if !defaults.is_empty() {
            line += &format!(" [default: {}]", defaults.join(","));
        }
        lines.insert(line);
    }
    for sub in cmd.get_subcommands() {
        if !sub.is_hide_set() {
            command(sub, &path, lines);
        }
    }
}

/// The surface of the default build. The optional features add options and routes, so other
/// builds have other surfaces and are not compared.
#[cfg(all(
    feature = "geoparquet",
    feature = "git",
    feature = "otel",
    feature = "postgres",
    feature = "remote-service",
    feature = "replication",
    feature = "tls",
    not(feature = "rocksdb"),
    not(feature = "enterprise")
))]
#[test]
fn api_surface() {
    // Inside the test, which only the default build has: in another build they would be dead
    // code, an error under `-D warnings` (#611).
    use std::path::PathBuf;

    /// The lines of a file, without blank lines and `#` comments.
    fn read(path: &PathBuf) -> Vec<String> {
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }

    const HEADER: &str = "\
        # The public API of the `tripletrail` binary (#553): its commands and options, HTTP routes and\n\
        # SPARQL extension functions, made by `src/api_surface.rs`. A removed or changed line needs an\n\
        # entry in deprecations.txt first: see docs/compatibility.md. Update this file with\n\
        #   UPDATE_API_SURFACE=1 cargo test -p tripletrail-server --bin tripletrail api_surface\n";

    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("api");
    let file = dir.join("surface.txt");
    let now = surface();
    let before: BTreeSet<String> = read(&file).into_iter().collect();
    // `<line>\tdeprecated in <release>`.
    let deprecated: BTreeSet<String> = read(&dir.join("deprecations.txt"))
        .iter()
        .filter_map(|l| {
            let (line, release) = l.split_once('\t')?;
            release
                .trim()
                .starts_with("deprecated in ")
                .then(|| line.trim().to_owned())
        })
        .collect();
    let gone: Vec<&String> = before
        .difference(&now)
        .filter(|l| !deprecated.contains(*l))
        .collect();
    assert!(
        gone.is_empty(),
        "public API removed or changed without a deprecation (docs/compatibility.md):\n{}\n\n\
         Deprecate it first, in an earlier release. Once removed, add each line to \
         crates/tripletrail-server/api/deprecations.txt as `<line><TAB>deprecated in <release>`.",
        gone.iter()
            .map(|l| format!("  - {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    if before == now {
        return;
    }
    if std::env::var_os("UPDATE_API_SURFACE").is_some() {
        let mut text = HEADER.to_owned();
        for l in &now {
            text += l;
            text.push('\n');
        }
        std::fs::write(&file, text).expect("write api/surface.txt");
        return;
    }
    let mut diff: Vec<String> = before
        .difference(&now)
        .map(|l| format!("  - {l}"))
        .collect();
    diff.extend(now.difference(&before).map(|l| format!("  + {l}")));
    panic!(
        "the public API differs from crates/tripletrail-server/api/surface.txt:\n{}\n\n\
         Update the file in the same pull request:\n  \
         UPDATE_API_SURFACE=1 cargo test -p tripletrail-server --bin tripletrail api_surface",
        diff.join("\n")
    );
}

#[test]
fn a_surface_names_commands_options_routes_and_functions() {
    let lines = surface();
    for want in [
        "cli serve",
        "route /$/ping",
        "route /{}/sparql",
        "function http://www.opengis.net/def/function/geosparql/sfWithin",
    ] {
        assert!(lines.contains(want), "{want}");
    }
    assert!(lines.iter().any(|l| l.starts_with("cli serve --bind")));
    assert!(lines.iter().any(|l| l.contains("[default: machine]")));
}
