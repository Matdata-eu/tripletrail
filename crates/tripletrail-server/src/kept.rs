//! The datasets and aliases made through the admin API, kept across restarts in
//! `<location>/.datasets.json` (#1570).
//!
//! The file records each dataset on disk that `POST /$/datasets` made or attached, with the
//! settings that have no home of their own (its directory when not `<location>/<name>`, its
//! mode, its union default graph and its kept entailment), and every alias as it stands. The
//! datasets of the start flags are not recorded: the flags bring them back, and win over the
//! file for a name they give. One of theirs that the admin API removed with its files is recorded
//! as removed (#1818): the flags, which still name it, would make it again, empty. The file is
//! written whole after each change, to a temporary file that
//! is then renamed over it, so that a crash leaves the old state or the new one.

use crate::State;
use crate::admin::{Alias, Mode, parse_time, rfc3339};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tripletrail::geo::sync::{LockUnpoisoned, RwLockUnpoisoned};
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::store::entail::Regime;

/// The file's name under `--location`.
pub(crate) const FILE: &str = ".datasets.json";
/// Where a new version of it is written before it takes the file's place.
const TMP: &str = ".datasets.json.tmp";
/// The format this release writes and reads. Readers ignore fields they don't know, so a
/// later release may add some within this version.
const VERSION: u64 = 1;

/// A recorded dataset.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Dataset {
    pub(crate) name: String,
    /// Its directory, when not `<location>/<name>`.
    pub(crate) location: Option<PathBuf>,
    pub(crate) mode: Mode,
    pub(crate) union_default_graph: bool,
    pub(crate) entailment: Option<(NamedNode, Regime)>,
}

/// A recorded alias.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Aliased {
    pub(crate) name: String,
    pub(crate) target: String,
    pub(crate) previous: Option<String>,
    pub(crate) since: Option<SystemTime>,
}

/// What the file holds.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Kept {
    pub(crate) datasets: Vec<Dataset>,
    pub(crate) aliases: Vec<Aliased>,
    /// The datasets of the start flags that the admin API removed with their files (#1818).
    pub(crate) removed: BTreeSet<String>,
}

/// What the server keeps in the file: the datasets it records, and the entries read from the
/// file that it does not serve (not yet, while it starts, or because their directory or target
/// is missing). Those are written back as they were, so that no change made meanwhile drops
/// them; serving a dataset or alias of that name, or removing it through the admin API, does.
/// `unserved.removed` holds the removed datasets of the start flags, those of this run too.
#[derive(Debug, Default)]
pub(crate) struct Book {
    pub(crate) recorded: BTreeSet<String>,
    pub(crate) unserved: Kept,
    /// The datasets that the start flags name.
    flags: BTreeSet<String>,
}

impl Book {
    /// The file under `location`, read when the server is built: before any request can write
    /// it.
    pub(crate) fn read(location: &Path) -> Result<Self, String> {
        Ok(Self {
            unserved: read(location)?,
            ..Self::default()
        })
    }

    /// Takes the datasets that the start flags name, each with its directory, and answers those
    /// not to serve: removed with their files through the admin API, and not there again since
    /// (a `tripletrail load` may have made it anew).
    pub(crate) fn flags(&mut self, flags: Vec<(String, PathBuf)>) -> BTreeSet<String> {
        for (name, dir) in flags {
            if is_store(&dir) {
                self.unserved.removed.remove(&name);
            }
            self.flags.insert(name);
        }
        self.unserved
            .removed
            .intersection(&self.flags)
            .cloned()
            .collect()
    }

    /// The names of the entries not served, each with the dataset it means.
    pub(crate) fn names(&self) -> std::collections::BTreeMap<String, String> {
        let datasets = self.unserved.datasets.iter().map(|d| (&d.name, &d.name));
        let aliases = self.unserved.aliases.iter().map(|a| (&a.name, &a.target));
        datasets
            .chain(aliases)
            .map(|(name, dataset)| (name.clone(), dataset.clone()))
            .collect()
    }
}

/// Takes the entry `name` (a dataset or an alias) out of the entries read but not served:
/// `true` if there was one. For `DELETE /$/datasets/{name}` of a name that only the file holds.
pub(crate) fn forget(state: &State, name: &str) -> bool {
    let mut book = state.kept.lock_unpoisoned();
    let before = book.unserved.datasets.len() + book.unserved.aliases.len();
    book.unserved.datasets.retain(|d| d.name != name);
    book.unserved.aliases.retain(|a| a.name != name);
    before != book.unserved.datasets.len() + book.unserved.aliases.len()
}

/// Whether `dir` holds a store: its lock file is there from its first open, its `CURRENT` only
/// from its first checkpoint. Opening anything else would start an empty store.
fn is_store(dir: &Path) -> bool {
    dir.join("LOCK").is_file() || dir.join("CURRENT").is_file()
}

/// Notes that the admin API removes the dataset `name` with its files: when the start flags
/// name it, the next start must not make it again (#1818).
pub(crate) fn note_removed(state: &State, name: &str) {
    let mut book = state.kept.lock_unpoisoned();
    if book.flags.contains(name) {
        book.unserved.removed.insert(name.to_owned());
    }
}

/// The file's text for `kept`.
pub(crate) fn render(kept: &Kept) -> String {
    let datasets: Vec<Value> = kept
        .datasets
        .iter()
        .map(|d| {
            let mut v = Map::new();
            v.insert("name".into(), json!(d.name));
            if let Some(dir) = &d.location {
                v.insert("location".into(), json!(dir.to_string_lossy()));
            }
            v.insert("mode".into(), json!(d.mode.as_str()));
            if d.union_default_graph {
                v.insert("unionDefaultGraph".into(), json!(true));
            }
            if let Some((graph, regime)) = &d.entailment {
                v.insert(
                    "entailment".into(),
                    json!({"regime": tripletrail::regime_name(*regime), "graph": graph.as_str()}),
                );
            }
            Value::Object(v)
        })
        .collect();
    let aliases: Vec<Value> = kept
        .aliases
        .iter()
        .map(|a| {
            let mut v = Map::new();
            v.insert("name".into(), json!(a.name));
            v.insert("target".into(), json!(a.target));
            if let Some(p) = &a.previous {
                v.insert("previous".into(), json!(p));
            }
            if let Some(t) = a.since {
                v.insert("since".into(), json!(rfc3339(t)));
            }
            Value::Object(v)
        })
        .collect();
    let mut file = json!({
        "version": VERSION,
        "writtenBy": concat!("TripleTrail ", env!("CARGO_PKG_VERSION")),
        "datasets": datasets,
        "aliases": aliases,
    });
    if !kept.removed.is_empty() {
        file["removed"] = json!(kept.removed);
    }
    let mut text = serde_json::to_string_pretty(&file).unwrap_or_default();
    text.push('\n');
    text
}

/// Reads the file's text. Fields this release does not know are left out; a field it knows
/// with a value it cannot use, or a later version, is an error.
pub(crate) fn parse(text: &str) -> Result<Kept, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let version = v["version"].as_u64().ok_or("no \"version\"")?;
    if version > VERSION {
        let by = v["writtenBy"]
            .as_str()
            .map_or(String::new(), |b| format!(", written by {b}"));
        return Err(format!(
            "version {version}{by}: this release reads version {VERSION}; start a later release"
        ));
    }
    let text_of = |o: &Value, key: &str, what: &str| -> Result<String, String> {
        o[key]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("{what} without \"{key}\""))
    };
    let mut kept = Kept::default();
    for d in v["datasets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let name = text_of(d, "name", "a dataset")?;
        let mode = match d["mode"].as_str() {
            None | Some("read-write") => Mode::ReadWrite,
            Some("read-only") => Mode::ReadOnly,
            Some(other) => return Err(format!("dataset {name}: mode {other:?}")),
        };
        let entailment = match &d["entailment"] {
            Value::Null => None,
            e => {
                let regime = match e["regime"].as_str() {
                    Some("rdfs") => Regime::Rdfs,
                    Some("owl-rl") => Regime::OwlRl,
                    other => return Err(format!("dataset {name}: entailment regime {other:?}")),
                };
                let graph = text_of(e, "graph", &format!("dataset {name}: an entailment"))?;
                let graph = NamedNode::new(&graph)
                    .map_err(|e| format!("dataset {name}: entailment graph {graph:?}: {e}"))?;
                Some((graph, regime))
            }
        };
        kept.datasets.push(Dataset {
            location: d["location"].as_str().map(PathBuf::from),
            mode,
            union_default_graph: d["unionDefaultGraph"].as_bool().unwrap_or(false),
            entailment,
            name,
        });
    }
    for a in v["aliases"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let name = text_of(a, "name", "an alias")?;
        kept.aliases.push(Aliased {
            target: text_of(a, "target", &format!("alias {name}"))?,
            previous: a["previous"].as_str().map(str::to_owned),
            since: a["since"].as_str().and_then(parse_time),
            name,
        });
    }
    for name in v["removed"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let name = name.as_str().ok_or("\"removed\" holds names")?;
        kept.removed.insert(name.to_owned());
    }
    Ok(kept)
}

/// The file under `location`: empty when there is none. A temporary file left by a write
/// that stopped halfway is removed; the file itself is whole, old or new.
pub(crate) fn read(location: &Path) -> Result<Kept, String> {
    let _ = std::fs::remove_file(location.join(TMP));
    let path = location.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes `text` as the file under `location`: to a temporary file, synced, then renamed over
/// it, and the directory synced, so that a crash leaves either the old file or the new one.
pub(crate) fn write(location: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(location)?;
    let tmp = location.join(TMP);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, location.join(FILE))?;
    #[cfg(unix)]
    std::fs::File::open(location)?.sync_all()?;
    Ok(())
}

/// What the file keeps now: the recorded datasets that are served from a directory, every
/// alias, and the entries read from the file but not served whose name nothing served took.
fn current(state: &State, book: &mut Book) -> Kept {
    let registry = state.registry.read_unpoisoned();
    book.recorded
        .retain(|name| registry.datasets.contains_key(name));
    let base = state.options.location.as_deref();
    let mut datasets: Vec<Dataset> = book
        .recorded
        .iter()
        .filter_map(|name| registry.datasets.get(name))
        // A dataset in memory made under a recorded name, while the detach of the one on disk
        // still waits for its requests, is not that dataset.
        .filter(|entry| entry.location.is_some())
        .map(|entry| Dataset {
            name: entry.name.clone(),
            location: entry
                .location
                .clone()
                .filter(|dir| base.is_none_or(|b| *dir != b.join(&entry.name))),
            mode: entry.mode,
            union_default_graph: entry.engine.union_default_graph(),
            entailment: entry.engine.kept_entailment(),
        })
        .collect();
    let mut aliases: Vec<Aliased> = registry
        .aliases
        .iter()
        .map(|(name, a)| Aliased {
            name: name.clone(),
            target: a.target.clone(),
            previous: a.previous.clone(),
            since: Some(a.since),
        })
        .collect();
    let taken =
        |name: &str| registry.datasets.contains_key(name) || registry.aliases.contains_key(name);
    book.unserved.datasets.retain(|d| !taken(&d.name));
    book.unserved.aliases.retain(|a| !taken(&a.name));
    datasets.extend(book.unserved.datasets.iter().cloned());
    aliases.extend(book.unserved.aliases.iter().cloned());
    datasets.sort_by(|a, b| a.name.cmp(&b.name));
    aliases.sort_by(|a, b| a.name.cmp(&b.name));
    Kept {
        datasets,
        aliases,
        removed: book.unserved.removed.clone(),
    }
}

/// Writes the file from the registry as it is now, if the server has a `--location`. The
/// caller must not hold the registry's lock. An error says that the change holds only until
/// the server restarts.
pub(crate) fn save(state: &State) -> Result<(), String> {
    let Some(location) = &state.options.location else {
        return Ok(());
    };
    // Held while writing: two changes write one after the other, each the registry as it is.
    let mut book = state.kept.lock_unpoisoned();
    let kept = current(state, &mut book);
    write(location, &render(&kept)).map_err(|e| {
        eprintln!("{}: {e}", location.join(FILE).display());
        format!("{FILE} was not written ({e}); the change holds until the server restarts")
    })
}

/// [`save`], as an answer's error.
pub(crate) fn save_or_500(state: &State) -> Result<(), crate::HttpError> {
    save(state).map_err(|e| crate::HttpError(500, format!("Keeping the datasets: {e}")))
}

/// Notes that the dataset `name`, just made or attached through the admin API, is kept in the
/// file from now on.
pub(crate) fn record(state: &State, name: &str) {
    let mut book = state.kept.lock_unpoisoned();
    book.unserved.removed.remove(name);
    book.recorded.insert(name.to_owned());
}

/// Serves the datasets and aliases of the file under the server's `--location` (#1570):
/// a dataset that a start flag served already is left out, as are a dataset whose directory
/// is gone and an alias whose target is not served, each with a warning. Answers the names
/// of the datasets it served.
pub(crate) fn restore(handle: &crate::Handle) -> Result<Vec<String>, String> {
    let state = &handle.state;
    let Some(location) = state.options.location.clone() else {
        return Ok(Vec::new());
    };
    // Read when the server was built; what is not served here stays in it, and in the file.
    let (kept, names) = {
        let book = state.kept.lock_unpoisoned();
        (book.unserved.clone(), book.names())
    };
    // --follow opens its datasets on threads of their own, perhaps after this.
    #[cfg(feature = "replication")]
    let followed = |name: &str| state.replicas.lock_unpoisoned().contains_key(name);
    #[cfg(not(feature = "replication"))]
    let followed = |_: &str| false;
    let mut served = Vec::new();
    for d in kept.datasets {
        let taken = followed(&d.name) || {
            let registry = state.registry.read_unpoisoned();
            registry.datasets.contains_key(&d.name) || registry.aliases.contains_key(&d.name)
        };
        if taken {
            eprintln!(
                "{}: {}: dataset {} comes from the start flags, which win over the file",
                location.join(FILE).display(),
                d.name,
                d.name
            );
            continue;
        }
        let dir = d.location.clone().unwrap_or_else(|| location.join(&d.name));
        if !is_store(&dir) {
            eprintln!(
                "warning: {}: dataset {} is not served: no dataset directory at {}",
                location.join(FILE).display(),
                d.name,
                dir.display()
            );
            continue;
        }
        let started = std::time::Instant::now();
        let engine = match crate::admin::open_dataset(&dir, d.mode) {
            Ok(engine) => engine,
            Err(e) => {
                eprintln!(
                    "warning: {}: dataset {} is not served: {}: {e}",
                    location.join(FILE).display(),
                    d.name,
                    dir.display()
                );
                continue;
            }
        };
        engine.set_indexed_predicates(state.options.indexed.clone());
        engine.set_union_default_graph(d.union_default_graph);
        if let Some((graph, regime)) = &d.entailment
            && d.mode == Mode::ReadWrite
        {
            // As --rdfs does: the graph named in the file holds the entailment kept before,
            // which this replaces.
            let entailed = std::time::Instant::now();
            match engine.set_entailment(Some(graph.clone()), *regime) {
                Ok(done) => eprintln!(
                    "{}: {} entailment kept in <{}>: {} triples in {:.1} s",
                    d.name,
                    tripletrail::regime_name(*regime),
                    graph.as_str(),
                    done.map_or(0, |d| d.triples),
                    entailed.elapsed().as_secs_f64()
                ),
                Err(e) => eprintln!("warning: {}: entailment not kept: {e}", d.name),
            }
        }
        engine.warm_up();
        handle.attach_as(&d.name, engine, Some(dir.clone()), d.mode);
        record(state, &d.name);
        eprintln!(
            "attached {} ({}, {}, kept from the admin API) in {:.1} s",
            d.name,
            dir.display(),
            d.mode.as_str(),
            started.elapsed().as_secs_f64()
        );
        served.push(d.name);
    }
    let mut registry = state.registry.write_unpoisoned();
    for a in kept.aliases {
        if registry.aliases.contains_key(&a.name) {
            // Set through the admin API while the server started: the newer one stands.
            continue;
        }
        if registry.datasets.contains_key(&a.name) {
            eprintln!(
                "warning: {}: alias {} is not served: a dataset of that name is",
                location.join(FILE).display(),
                a.name
            );
            continue;
        }
        if !registry.datasets.contains_key(&a.target) {
            eprintln!(
                "warning: {}: alias {} is not served: its target {} is not",
                location.join(FILE).display(),
                a.name,
                a.target
            );
            continue;
        }
        registry.aliases.insert(
            a.name,
            Alias {
                target: a.target,
                since: a.since.unwrap_or_else(SystemTime::now),
                previous: a.previous,
            },
        );
    }
    // What was left out, with a warning, is no longer on its way: its name is free.
    // A replica's is still on its way, whatever the file says.
    for name in names.keys().filter(|name| !followed(name)) {
        registry.opening.remove(name);
    }
    drop(registry);
    // The entries served now are the registry's; those left out stay as they were.
    let book = &mut *state.kept.lock_unpoisoned();
    let registry = state.registry.read_unpoisoned();
    book.unserved
        .datasets
        .retain(|d| !served.contains(&d.name) && !registry.datasets.contains_key(&d.name));
    book.unserved
        .aliases
        .retain(|a| !registry.aliases.contains_key(&a.name));
    Ok(served)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Kept {
        Kept {
            datasets: vec![
                Dataset {
                    name: "net-2".into(),
                    location: None,
                    mode: Mode::ReadWrite,
                    union_default_graph: true,
                    entailment: Some((
                        NamedNode::new("urn:tripletrail:inferred").unwrap(),
                        Regime::OwlRl,
                    )),
                },
                Dataset {
                    name: "old".into(),
                    location: Some(PathBuf::from("/data/old")),
                    mode: Mode::ReadOnly,
                    union_default_graph: false,
                    entailment: None,
                },
            ],
            aliases: vec![Aliased {
                name: "net".into(),
                target: "net-2".into(),
                previous: Some("net-1".into()),
                since: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_766_400_000)),
            }],
            removed: BTreeSet::from(["net-1".to_owned()]),
        }
    }

    #[test]
    fn the_file_reads_back_as_written() {
        let kept = sample();
        let text = render(&kept);
        assert!(text.contains("\"version\": 1"), "{text}");
        assert!(text.contains("\"writtenBy\": \"TripleTrail "), "{text}");
        assert_eq!(parse(&text).unwrap(), kept);
    }

    #[test]
    fn fields_of_a_later_release_are_left_out_and_a_later_version_is_refused() {
        let text = r#"{"version": 1, "writtenBy": "TripleTrail 1.3.0", "colour": "blue",
            "datasets": [{"name": "a", "mode": "read-write", "tier": "hot"}],
            "aliases": [{"name": "x", "target": "a", "weight": 3}]}"#;
        let kept = parse(text).unwrap();
        assert_eq!(kept.datasets[0].name, "a");
        assert_eq!(kept.aliases[0].target, "a");
        let error = parse(r#"{"version": 2, "writtenBy": "TripleTrail 2.0.0"}"#).unwrap_err();
        assert!(
            error.contains("version 2, written by TripleTrail 2.0.0"),
            "{error}"
        );
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused_whole() {
        let text = render(&sample());
        let whole = parse(&text).unwrap();
        for end in 0..text.len() {
            let Some(part) = text.get(..end) else {
                continue;
            };
            if let Ok(kept) = parse(part) {
                // Only the trailing newline can go: the JSON is whole without it.
                assert_eq!(kept, whole, "cut at {end}");
            }
        }
    }

    #[test]
    fn a_write_that_stopped_halfway_leaves_the_old_file() {
        let dir = tripletrail_testdir::tempdir("kept-write");
        let old = render(&sample());
        write(&dir, &old).unwrap();
        // A crash after the temporary file was started but before the rename.
        std::fs::write(dir.join(TMP), &old[..old.len() / 2]).unwrap();
        assert_eq!(read(&dir).unwrap(), sample());
        assert!(!dir.join(TMP).exists(), "the leftover is removed");
        // No file at all: nothing recorded.
        let empty = tripletrail_testdir::tempdir("kept-none");
        assert_eq!(read(&empty).unwrap(), Kept::default());
        // A broken file is an error naming it, not an empty state.
        std::fs::write(dir.join(FILE), "{\"version\": 1, \"datasets\": [").unwrap();
        let error = read(&dir).unwrap_err();
        assert!(error.contains(FILE), "{error}");
    }
}
