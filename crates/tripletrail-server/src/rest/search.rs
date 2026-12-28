//! The search builder's server side (#142), from the `search` reader's shapes:
//! - `GET /{ds}/search/labels?q=`: resources found by their labels, for the search box that
//!   jumps to a resource's page and the builder's value pickers; matching is the full-text
//!   index's (`tt:search`).
//! - `GET /{ds}/search/classes`: the classes to search, with the properties to search them
//!   by: what the builder offers, and the SPARQL path it writes for each.

use super::{ApiSet, Field, by_time, label_path, labels_at, reference, sets_for};
use crate::admin::Entry;
use crate::area::{Area, AreaSpec};
use crate::{HttpError, Params, Reply, State, View};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tripletrail::oxigraph::model::vocab::xsd;
use tripletrail::oxigraph::model::{NamedNode, Term};
use tripletrail::shapes::Reader;

/// Results given by default, and at most.
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
/// Results of one class when no class is asked for, so that one class with many alike labels
/// leaves room for the others.
const PER_CLASS: usize = 5;

/// `origin` is the server's (`https://host`), `ds` the dataset's name as in the path.
pub(crate) fn labels(
    state: &State,
    entry: &Entry,
    params: &Params,
    origin: &str,
    ds: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Reply, HttpError> {
    let q = params
        .get("q")
        .ok_or_else(|| HttpError::bad_request("Missing the q parameter"))?;
    let limit = match params.get("limit") {
        Some(l) => l
            .parse::<usize>()
            .ok()
            .filter(|l| (1..=MAX_LIMIT).contains(l))
            .ok_or_else(|| {
                HttpError::bad_request(format!("limit is a number from 1 to {MAX_LIMIT}"))
            })?,
        None => DEFAULT_LIMIT,
    };
    let sets = sets_for(state, entry, view, Reader::Search)?;
    // A class by its dataset's id or by IRI; several with a comma.
    let chosen: Vec<&ApiSet> = match params.get("class") {
        Some(wanted) => {
            let mut chosen = Vec::new();
            for w in wanted.split(',').map(str::trim).filter(|w| !w.is_empty()) {
                let set = super::lookup_class(&sets, w)
                    .ok_or_else(|| HttpError(404, format!("No class {w} to search")))?;
                chosen.push(set);
            }
            chosen
        }
        None => sets.iter().collect(),
    };
    let per_class = if params.get("class").is_some() {
        limit
    } else {
        PER_CLASS
    };
    let classes: Vec<NamedNode> = chosen.iter().map(|s| s.class.clone()).collect();
    let mut found = crate::tiles::label_matches(entry, &classes, q, timeout, view)?;
    // Only those an `area` can name (#1669): with a geometry of their own the caller may read.
    match params.get("geometry").map(str::trim) {
        None | Some("" | "false") => {}
        Some("true") => {
            let iris: Vec<&NamedNode> = found.iter().map(|(iri, ..)| iri).collect();
            let placed = crate::area::with_geometry(entry, view, &iris, timeout)?;
            found.retain(|(iri, ..)| placed.contains(iri));
        }
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "geometry={other}: true or false"
            )));
        }
    }
    let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut results = Vec::new();
    let mut counts: HashMap<NamedNode, usize> = HashMap::new();
    for (iri, class, label) in found {
        if results.len() == limit {
            break;
        }
        let n = counts.entry(class.clone()).or_default();
        if *n == per_class {
            continue;
        }
        // The first dataset of that class (a resource found through one of its classes).
        let Some(set) = chosen.iter().find(|s| s.class == class) else {
            continue;
        };
        // Not under a class whose more specific class it also has (#534).
        if !set.excludes.is_empty() {
            let query = format!(
                "SELECT ?f WHERE {{ VALUES ?f {{ {iri} }} {} }}",
                set.members("?f")
            );
            if crate::ogc::run(entry, &query, timeout, view)?.is_empty() {
                continue;
            }
        }
        *n += 1;
        results.push(json!({
            "iri": iri.as_str(),
            "label": label,
            "class": set.slug,
            "classTitle": set.title,
            "describe": describe_link(origin, ds, iri.as_str()),
            "record": format!("{origin}/{ds}/api/v1/{}/{}", set.slug, encode(iri.as_str())),
        }));
    }
    let classes: Vec<_> = sets
        .iter()
        .map(|s| json!({ "id": s.slug, "title": s.title, "class": s.class.as_str() }))
        .collect();
    let body = json!({ "results": results, "classes": classes });
    Ok(Reply::bytes(
        200,
        "application/json",
        body.to_string().into_bytes(),
    ))
}

/// The longest `sh:in` that `/search/classes` gives: a longer one is no list to choose from.
const OFFERED: usize = 1000;

/// Whether a form offers the values the shapes allow for the key (#2019).
fn offers(f: &Field) -> bool {
    !f.allowed.is_empty() && f.allowed.len() <= OFFERED && !f.lang()
}

/// `GET /{ds}/search/classes`: per class its id, title, IRI, number of instances (when known),
/// label path and whether it has a geometry, and per property its key, title, SPARQL path,
/// kind (`text`, `number`, `boolean`, `date`, `reference` to another class by id, `iri`,
/// `geometry`, or `object` for embedded blank nodes) and whether it has one value at most.
/// With `writable` (the caller may write the dataset), per class the REST API's dataset its
/// records are written to (`rest`), the OGC API collection its geometry is written to
/// (`collection`, #1156), and per property whether it is `writable` there (#82);
/// `required` and the class's `iriTemplate` come from the shapes. `map` is the OGC API's
/// collection of the class, which the Map page draws as a layer (#1378), for every caller.
///
/// After a write the list may lag it by a moment (#1466): the classes and the map's
/// collections are made again on a thread, as the map's are (#438), and the request waits up to
/// [`SETS_WAIT`] for them before it answers those kept from before the write; the counts are
/// those of the last finished count until the new ones are made. The keys are named in `lang`
/// where their shapes have names in several languages (#1736).
pub(crate) fn classes(
    state: &Arc<State>,
    entry: &Arc<Entry>,
    view: &View,
    writable: bool,
    lang: &str,
) -> Result<Reply, HttpError> {
    let until = std::time::Instant::now() + SETS_WAIT;
    let sets = super::sets_kept_or_fresh(state, entry, view, Reader::Search, until)?;
    let counts = counts(state, entry, view, &sets, Reader::Search, COUNT_WAIT);
    // Where a record is written (#82): the REST API's dataset of the same class.
    let rest = if writable {
        Some(super::sets_kept_or_fresh(
            state,
            entry,
            view,
            Reader::RestApi,
            until,
        )?)
    } else {
        None
    };
    // Where its geometry is written (#1156): the OGC API's collection of the same class.
    let editable = if writable {
        crate::ogc::write::editable(state, entry, view).unwrap_or_default()
    } else {
        Vec::new()
    };
    let shaped = crate::shapes::shaped_classes(state, entry).unwrap_or_default();
    // The Map page's layers (#1378): the Search page draws a class on a map when it has one.
    let served = if sets.iter().any(|s| s.geometry.is_some()) {
        crate::ogc::refresh_collections(state, entry, Reader::OgcFeatures);
        crate::ogc::wait_for_collections(entry, Reader::OgcFeatures, until);
        crate::ogc::served(state, entry, view).unwrap_or_default()
    } else {
        Vec::new()
    };
    // The names of the IRIs that shapes allow, for a form's list (#2019).
    let listed: Vec<String> = sets
        .iter()
        .flat_map(|s| s.fields.iter().filter(|f| offers(f)))
        .flat_map(|f| &f.allowed)
        .filter(|t| t.is_named_node())
        .map(|t| super::term_text(t).to_owned())
        .collect();
    let names = if listed.is_empty() {
        HashMap::new()
    } else {
        let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
        let version = crate::ogc::data_version_for(state, entry, view);
        // Without them the list has the ends of the IRIs.
        crate::tiles::labels_of(entry, listed, lang, None, timeout, view, version)
            .unwrap_or_default()
    };
    let out: Vec<_> = sets
        .iter()
        .zip(&counts)
        // SHACL's own classes are the shapes, not records (as on the map).
        .filter(|(s, _)| !s.class.as_str().starts_with(SH))
        .map(|(s, count)| {
            let api = rest
                .as_ref()
                .and_then(|r| r.iter().find(|a| a.class == s.class));
            let properties: Vec<_> = s
                .fields
                .iter()
                .map(|f| {
                    let (mut kind, target) = kind(&sets, f);
                    // The geometry way's first step: what the map draws. A link to other
                    // records on the way (a mast's section, whose geometry the mast is drawn
                    // with) stays a link: a column, a filter and a facet (#1378, #2208).
                    if target.is_none() && is_geometry(entry, s, f, view) {
                        kind = "geometry";
                    }
                    let mut p = json!({
                        "key": f.key,
                        "title": f.title(lang),
                        "path": f.path,
                        "kind": kind,
                        "single": f.single,
                        "required": f.required,
                        // A key of one predicate (or its inverse) in the REST API's dataset.
                        "writable": api.is_some_and(|a| a
                            .fields
                            .iter()
                            .any(|k| k.key == f.key && k.predicate.is_some())),
                    });
                    if f.inferred {
                        p["inferred"] = true.into();
                    }
                    if let Some(t) = target {
                        // The target's keys a CSV import can match its records by (#1495).
                        let by: Vec<&str> = sets
                            .iter()
                            .find(|x| x.slug == t)
                            .and_then(|x| rest.as_ref()?.iter().find(|a| a.class == x.class))
                            .map(|a| {
                                super::import::match_keys(a)
                                    .map(|f| f.key.as_str())
                                    .collect()
                            })
                            .unwrap_or_default();
                        if !by.is_empty() {
                            p["match"] = by.into();
                        }
                        p["target"] = t.into();
                    }
                    if let Some(d) = &f.datatype {
                        p["datatype"] = d.as_str().into();
                    }
                    // Dates with and without a time (#1839): a form lets the reader write both.
                    if f.dates_and_times() {
                        p["datatypes"] = f
                            .several
                            .iter()
                            .map(|d| json!(d.as_str()))
                            .collect::<Vec<_>>()
                            .into();
                    }
                    if let Some(d) = f.schema.get("description") {
                        p["description"] = d.clone();
                    }
                    if let Some(u) = f.schema.get("x-ogc-unit") {
                        p["unit"] = u.clone();
                    }
                    if offers(f) {
                        p["in"] = f
                            .allowed
                            .iter()
                            .filter_map(|t| {
                                let value = crate::ogc::value(t)?;
                                let text = super::term_text(t);
                                let label = names.get(text).map_or_else(
                                    || match t {
                                        Term::NamedNode(_) => crate::ogc::local_name(text),
                                        _ => text,
                                    },
                                    String::as_str,
                                );
                                Some(json!({ "value": value, "label": label }))
                            })
                            .collect::<Vec<_>>()
                            .into();
                    }
                    p
                })
                .collect();
            let mut c = json!({
                "id": s.slug,
                "title": s.title,
                "class": s.class.as_str(),
                "geometry": s.geometry.is_some(),
                "properties": properties,
            });
            // The node shape the class's keys come from, which the Records page adds a
            // column (a property shape) to (#1487).
            if let Term::NamedNode(n) = &s.node {
                c["shape"] = n.as_str().into();
            }
            if let Some(m) = count {
                c["count"] = m.records.into();
                // Members, but no records to list: they are all blank nodes (#1382).
                if m.blank {
                    c["blankNodes"] = true.into();
                }
                // Or they are in graphs that the pages don't read (#2209).
                if !m.graphs.is_empty() {
                    c["graphs"] = json!(m.graphs);
                }
            }
            if let Some((_, id)) = served.iter().find(|(class, _)| *class == s.class) {
                c["map"] = id.as_str().into();
            }
            if let Some(a) = api {
                c["writable"] = true.into();
                c["rest"] = a.slug.as_str().into();
                if let Some((_, id)) = editable.iter().find(|(class, _)| *class == s.class) {
                    c["collection"] = id.as_str().into();
                }
            }
            if let Some(t) = &s.iri_template {
                c["iriTemplate"] = t.as_str().into();
            }
            if let Some(l) = &s.label {
                c["label"] = l.as_str().into();
            }
            if let Some(d) = &s.description {
                c["description"] = d.as_str().into();
            }
            // A shape of the dataset's own or of its pack, not only a generated one (#1283).
            let shaped = shaped.contains(&s.class)
                || !matches!(&s.node, Term::NamedNode(n) if n.as_str().starts_with(GENERATED));
            if shaped {
                c["shaped"] = true.into();
            }
            if meta(&s.class) {
                c["meta"] = true.into();
            }
            c
        })
        .collect();
    let mut out = out;
    out.sort_by(|a, b| {
        first_rank(a)
            .cmp(&first_rank(b))
            .then_with(|| b["count"].as_u64().cmp(&a["count"].as_u64()))
            .then_with(|| {
                a["title"]
                    .as_str()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&b["title"].as_str().unwrap_or("").to_lowercase())
            })
    });
    Ok(Reply::bytes(
        200,
        "application/json",
        // Said only when the dataset shows only the classes with shapes (#1481), so the pages
        // can tell an empty list from a dataset without data.
        match crate::shapes::shows_generated(state, entry) {
            true => json!({ "classes": out }),
            false => json!({ "classes": out, "generatedShapes": false }),
        }
        .to_string()
        .into_bytes(),
    ))
}

/// The IRIs of generated node shapes (`shapes::generated_shape`).
const GENERATED: &str = "urn:tripletrail:shape:";

/// The vocabularies whose classes describe an ontology or a vocabulary, not the data: OWL,
/// RDF, RDFS, SKOS and XSD (#1283).
const META: [&str; 5] = [
    "http://www.w3.org/2002/07/owl#",
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
    "http://www.w3.org/2000/01/rdf-schema#",
    "http://www.w3.org/2004/02/skos/core#",
    "http://www.w3.org/2001/XMLSchema#",
];

fn meta(class: &NamedNode) -> bool {
    META.iter().any(|ns| class.as_str().starts_with(ns))
}

/// Where a class comes in `/search/classes`, which the Records and Search pages open on the
/// first of (#1283): classes with a shape of their own (a pack's or the dataset's) and
/// records first, then the others, then the ontology's own classes (OWL, SKOS…); within
/// each, the most records first, then by title.
fn first_rank(c: &Value) -> u8 {
    let has = c["count"].as_u64().unwrap_or(0) > 0;
    if c["meta"] == true {
        2
    } else if c["shaped"] == true && has {
        0
    } else {
        1
    }
}

const SH: &str = "http://www.w3.org/ns/shacl#";

/// What a class has.
#[derive(Clone, Default)]
struct Members {
    records: u64,
    /// It has no records, and members that are all blank nodes (#1382).
    blank: bool,
    /// It has no records in the default graph: some of the named graphs that have them, at most
    /// [`GRAPHS_NAMED`] (#2209).
    graphs: Vec<String>,
}

impl Members {
    fn counted(records: u64) -> Self {
        Self {
            records,
            ..Self::default()
        }
    }
}

/// How many graphs a class without records in the default graph names.
const GRAPHS_NAMED: usize = 3;

/// A fill of the counts for one data version: each class's count once it is made.
#[derive(Default)]
pub(crate) struct Counting {
    by_class: std::sync::Mutex<HashMap<NamedNode, Members>>,
    done: AtomicBool,
    /// Set when a newer data version starts its own fill: this one stops.
    stale: AtomicBool,
}

impl Counting {
    fn get(&self, class: &NamedNode) -> Option<Members> {
        self.by_class
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(class)
            .cloned()
    }
}

/// The fill for the data version, and the last finished fill of an older one, per (grants'
/// fingerprint, reader, shapes profiles) of one dataset; kept on the dataset's entry (#1445).
pub(crate) type CountCache = HashMap<
    (Option<u64>, &'static str, Vec<String>),
    (
        crate::ogc::DataVersion,
        Arc<Counting>,
        Option<Arc<Counting>>,
    ),
>;
// The records of each class per (grants' fingerprint, reader, shapes profiles), with the data version
// they were counted for: a fill counts the classes of the request that started it, which a
// profile chooses (#1367).
/// Sets of grants whose counts are kept, per dataset.
const COUNTS_KEPT: usize = 64;

/// Roughly the heap bytes of a dataset's kept counts (`readerCaches`, #1445).
pub(crate) fn counts_bytes(cache: &CountCache) -> usize {
    let counting = |c: &Counting| {
        64 + c
            .by_class
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .map(|k| k.as_str().len() + 48)
            .sum::<usize>()
    };
    cache
        .iter()
        .map(|((_, _, profiles), (_, now, before))| {
            64 + profiles.iter().map(String::capacity).sum::<usize>()
                + counting(now)
                + before.as_deref().map_or(0, counting)
        })
        .sum()
}
/// How long a request waits for counts being made before it answers with what it has.
const COUNT_WAIT: Duration = Duration::from_secs(1);
/// How long a request for the classes waits for them to be made again after a write (#1466)
/// before it answers those from before the write.
const SETS_WAIT: Duration = Duration::from_secs(1);
/// The longest one class's count may take; past it the class keeps the profile's number.
const COUNT_TIMEOUT: Duration = Duration::from_secs(60);

/// The number of records of each of `sets`, as the search's results count them (#577): in the
/// graphs a query reads (the default graph, or all of them where it is the union), where the
/// profile's `tts:instances` counts every graph.
///
/// The first request for a data version starts counting on a thread, one class after another
/// (each for at most [`COUNT_TIMEOUT`]), and waits up to `wait` for it: a small dataset has
/// its counts at once, a large one on a later request (the map warm-up makes them, see
/// [`count_classes`]). Requests that come while it counts share that one fill. A class not
/// counted yet has the count of the last finished fill, else the profile's; one whose count
/// fails or times out has the profile's. Without a data version (a store with no generation)
/// every count is the profile's. `reader` is the one `sets` are of.
fn counts(
    state: &State,
    entry: &Entry,
    view: &View,
    sets: &[ApiSet],
    reader: Reader,
    wait: Duration,
) -> Vec<Option<Members>> {
    let Some(version) = crate::ogc::data_version_for(state, entry, view) else {
        return sets
            .iter()
            .map(|s| s.instances.map(Members::counted))
            .collect();
    };
    let profiles = crate::shapes::asked_profiles(reader)
        .into_iter()
        .map(NamedNode::into_string)
        .collect();
    let key = (view.fingerprint(), reader.name(), profiles);
    let (counting, previous, started) = {
        let mut cache = entry
            .readers
            .counts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match cache.get(&key) {
            Some((at, counting, previous)) if *at == version => {
                (Arc::clone(counting), previous.clone(), false)
            }
            old => {
                let previous = old.and_then(|(_, old, previous)| {
                    old.stale.store(true, Ordering::Release);
                    if !view.may_lag() {
                        None
                    } else if old.done.load(Ordering::Acquire) {
                        Some(Arc::clone(old))
                    } else {
                        previous.clone()
                    }
                });
                if cache.len() >= COUNTS_KEPT && !cache.contains_key(&key) {
                    cache.clear();
                }
                let counting = Arc::new(Counting::default());
                cache.insert(key, (version, Arc::clone(&counting), previous.clone()));
                (counting, previous, true)
            }
        }
    };
    if started {
        // For every request: not stopped with this one.
        let view = view.detached();
        let engine = view.engine(&entry.engine);
        let filling = Arc::clone(&counting);
        let queries: Vec<(NamedNode, String)> = sets
            .iter()
            .map(|s| (s.class.clone(), s.members("?s")))
            .collect();
        std::thread::spawn(move || {
            use tripletrail::oxigraph::model::Term;
            for (class, members) in queries {
                if filling.stale.load(Ordering::Acquire) {
                    return;
                }
                let (engine, _deadline) = crate::with_deadline(&engine, Some(COUNT_TIMEOUT));
                // The records, as the search lists them: the members with an IRI (#1382).
                let query = format!(
                    "SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ {members} FILTER(isIRI(?s)) }}"
                );
                if let Some(Term::Literal(l)) = crate::ogc::rows_of(&engine, &query, &view)
                    .ok()
                    .and_then(|rows| rows.into_iter().next())
                    .and_then(|r| r.into_iter().next().flatten())
                    && let Ok(n) = l.value().parse::<u64>()
                {
                    // None with an IRI: whether the class has members at all, all blank nodes.
                    let blank = n == 0
                        && crate::ogc::rows_of(
                            &engine,
                            &format!("SELECT ?s WHERE {{ {members} }} LIMIT 1"),
                            &view,
                        )
                        .is_ok_and(|rows| !rows.is_empty());
                    let graphs = if n == 0 && !blank && !engine.union_default_graph() {
                        let query = format!(
                            "SELECT DISTINCT ?g WHERE {{ GRAPH ?g {{ {members} FILTER(isIRI(?s)) }} }} \
                             LIMIT {GRAPHS_NAMED}"
                        );
                        crate::ogc::rows_of(&engine, &query, &view)
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|row| match row.into_iter().next().flatten() {
                                Some(Term::NamedNode(g)) => Some(g.into_string()),
                                _ => None,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let found = Members {
                        records: n,
                        blank,
                        graphs,
                    };
                    filling
                        .by_class
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(class, found);
                }
            }
            filling.done.store(true, Ordering::Release);
        });
    }
    let until = std::time::Instant::now() + wait;
    while !counting.done.load(Ordering::Acquire) && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    sets.iter()
        .map(|s| {
            counting
                .get(&s.class)
                .or_else(|| previous.as_ref().and_then(|p| p.get(&s.class)))
                .or(s.instances.map(Members::counted))
        })
        .collect()
}

/// The number of records of each of `sets`, the REST API's, for its index (#1738): as its lists
/// give them, which is as the search counts them. The counts are the search's own while every
/// class has the same members there, so that a large dataset is counted once; shapes that say
/// otherwise per reader have a fill of their own.
pub(super) fn rest_counts(
    state: &State,
    entry: &Entry,
    view: &View,
    sets: &[ApiSet],
) -> Result<Vec<Option<u64>>, HttpError> {
    let search = sets_for(state, entry, view, Reader::Search)?;
    let at: HashMap<&NamedNode, usize> = search
        .iter()
        .enumerate()
        .map(|(i, s)| (&s.class, i))
        .collect();
    let shared: Option<Vec<usize>> = sets
        .iter()
        .map(|s| {
            at.get(&s.class)
                .copied()
                .filter(|&i| search[i].excludes == s.excludes)
        })
        .collect();
    let number = |count: Option<Members>| count.map(|m| m.records);
    Ok(match shared {
        Some(at) => {
            let counts = counts(state, entry, view, &search, Reader::Search, COUNT_WAIT);
            at.into_iter().map(|i| number(counts[i].clone())).collect()
        }
        None => counts(state, entry, view, sets, Reader::RestApi, COUNT_WAIT)
            .into_iter()
            .map(number)
            .collect(),
    })
}

/// Counts the records of each class for the search's class list (#577), as the map warm-up
/// does once the dataset is open: waits for the counts until `timeout`.
pub(crate) fn count_classes(state: &State, entry: &Entry, timeout: Duration) -> Result<(), String> {
    let view = View::default();
    let sets = sets_for(state, entry, &view, Reader::Search).map_err(|e| e.1)?;
    counts(state, entry, &view, &sets, Reader::Search, timeout);
    Ok(())
}

/// Whether the values of `f` are the geometries of the records of `set`: it is the first step of
/// the way to them, and leads to a geometry node or literal, not to records that have one (#2208).
fn is_geometry(entry: &Entry, set: &ApiSet, f: &Field, view: &View) -> bool {
    let Some(rest) = set
        .geometry
        .as_ref()
        .and_then(|g| g.path())
        .and_then(|g| g.strip_prefix(f.path.as_str()))
    else {
        return false;
    };
    let of_geosparql = matches!(&f.predicate, Some((p, false)) if matches!(
        p.as_str().strip_prefix(GEO), Some("hasGeometry" | "hasDefaultGeometry")
    ));
    // The steps after it: `/<…>`, which no IRI can hold.
    match rest.matches("/<").count() {
        _ if of_geosparql => true,
        0 => true,
        // The value holds the literal: a geometry node, or a record without such a node. The
        // classes of a few values tell; without any it is taken for a geometry, as before.
        1 => {
            let query = format!(
                "SELECT ?c WHERE {{ {{ SELECT DISTINCT ?v WHERE {{ {} ?s {} ?v }} LIMIT 20 }} ?v a ?c }}",
                set.members("?s"),
                f.path
            );
            crate::ogc::run(entry, &query, Some(SETS_WAIT), view).map_or(true, |rows| {
                rows.iter().all(|r| {
                    matches!(&r[0], Some(Term::NamedNode(c))
                        if c.as_str().starts_with(GEO) || c.as_str().starts_with(SF))
                })
            })
        }
        _ => false,
    }
}

/// How the builder offers a property, and the class id a reference points to.
fn kind(sets: &[ApiSet], f: &Field) -> (&'static str, Option<String>) {
    if f.iri {
        if let Some(target) = reference(sets, f) {
            return ("reference", Some(target.slug.clone()));
        }
        return (if f.embed.is_some() { "object" } else { "iri" }, None);
    }
    if f.embed.is_some() {
        return ("object", None);
    }
    if f.lang() {
        return ("text", None);
    }
    // Their JSON is a string without a format, but they are no text (#1777): a year compares as
    // a number, a month as a date does, by its text.
    match f.datatype.as_ref().map(NamedNode::as_ref) {
        Some(xsd::G_YEAR) => return ("year", None),
        Some(xsd::G_YEAR_MONTH) => return ("date", None),
        _ => {}
    }
    match (
        f.schema.get("type").and_then(|t| t.as_str()),
        f.schema.get("format").and_then(|t| t.as_str()),
    ) {
        (Some("integer" | "number"), _) => ("number", None),
        (Some("boolean"), _) => ("boolean", None),
        (_, Some("date" | "date-time")) => ("date", None),
        (_, Some("uri")) => ("iri", None),
        // Dates with and without a time have no one format (#1839).
        _ if f.dates_and_times() => ("date", None),
        _ => ("text", None),
    }
}

/// The describe page of `iri`, with the request's profiles (#1367), so that it shows the
/// resource with the shapes the search used.
fn describe_link(origin: &str, ds: &str, iri: &str) -> String {
    let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut link = format!("{origin}/{ds}/describe?iri={}", encode(iri));
    for p in crate::shapes::asked_profiles(Reader::Search) {
        link.push_str("&profile=");
        link.push_str(&encode(p.as_str()));
    }
    link
}

/// Rows a search answers at most (one more is read to know there are more).
const MAX_ROWS: usize = 1_000;
const DEFAULT_ROWS: usize = 100;

/// One condition: a property, an operator and (for most operators) a value.
struct Condition {
    key: String,
    op: String,
    value: String,
    /// Alternatives, any of which may hold ("or"); then key, op and value are unused.
    any: Vec<Condition>,
}

/// A search: the class to find, the conditions its resources meet, and more properties to show.
struct Model {
    class: String,
    conditions: Vec<Condition>,
    show: Vec<String>,
    /// The area the resources' geometry is in a relation to (#1645).
    area: Option<AreaSpec>,
    /// Another class whose resources the search's lie near (#1677).
    near: Option<Near>,
    /// What the rows are sorted by (their label by default).
    sort: Option<Sort>,
    /// Words the resource's label holds, case aside (#81).
    q: Option<String>,
    /// Only these resources (#1494: the records an import wrote), at most [`MAX_ROWS`].
    ids: Vec<NamedNode>,
}

/// The order of a search's rows.
struct Sort {
    by: By,
    desc: bool,
}

#[derive(PartialEq)]
enum By {
    /// `label`, or a condition's or shown property (#81).
    Key(String),
    /// The distance to the search's area (#1679).
    Area,
    /// The distance to the nearest resource of the search's `near` (#1679).
    Near,
}

impl Model {
    /// The side whose distance the rows are sorted by, and show.
    fn distance(&self) -> Option<&By> {
        self.sort
            .as_ref()
            .map(|s| &s.by)
            .filter(|by| matches!(by, By::Area | By::Near))
    }
}

/// The variable of a row's distance.
const DISTANCE: &str = "?distance";

/// The `near` of a search (#1677): the resources with a geometry at most `dist` metres from one
/// of another resource, of a class of its own (or the same) and under conditions of its own.
struct Near {
    class: String,
    conditions: Vec<Condition>,
    dist: f64,
}

/// The most memory a `matches` condition's compiled expression may take.
const MAX_REGEX_SIZE: usize = 1 << 20;
/// And those of one request together, with what reading them takes.
const MAX_REGEXES_SIZE: usize = 32 << 20;

/// Whether the `matches` conditions of a request are regular expressions, within the limits.
fn check_expressions<'a>(conditions: impl Iterator<Item = &'a Condition>) -> Result<(), HttpError> {
    let mut size = 0;
    for w in conditions.filter(|w| w.op == "matches") {
        let (_, bytes) =
            spareval::compile_kept_pattern(&w.value, None, MAX_REGEX_SIZE).map_err(|e| {
                let start: String = w.value.chars().take(200).collect();
                HttpError(422, format!("{start} is no regular expression: {e}"))
            })?;
        size += bytes;
        if size > MAX_REGEXES_SIZE {
            return Err(HttpError(
                422,
                "The regular expressions of the conditions are too large together".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Operators that take no value.
const NO_VALUE: [&str; 4] = ["exists", "missing", "true", "false"];

/// The most conditions, and the most extra columns, in one search.
const MAX_PARTS: usize = 20;
/// The most alternatives in one "any" group.
const MAX_ANY: usize = 10;

/// The items of the array `key` of a search, none when it has no such array.
fn list_of<'a>(m: &'a Value, key: &str) -> &'a [Value] {
    m.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// A value of a search as text.
fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// The conditions of a `where`.
fn conditions(wheres: &[Value]) -> Result<Vec<Condition>, HttpError> {
    let one = |w: &serde_json::Value| Condition {
        key: text_of(w.get("key")),
        op: text_of(w.get("op")),
        value: text_of(w.get("value")),
        any: Vec::new(),
    };
    let mut conditions = Vec::new();
    for w in wheres {
        match w.get("any").and_then(|a| a.as_array()) {
            Some(any) => {
                if any.is_empty() || any.len() > MAX_ANY {
                    return Err(HttpError(
                        422,
                        format!("An \"any\" group has 1 to {MAX_ANY} conditions"),
                    ));
                }
                if any.iter().any(|a| a.get("any").is_some()) {
                    return Err(HttpError(422, "\"any\" groups do not nest".to_owned()));
                }
                conditions.push(Condition {
                    key: String::new(),
                    op: String::new(),
                    value: String::new(),
                    any: any.iter().map(one).collect(),
                });
            }
            None => conditions.push(one(w)),
        }
    }
    check_expressions(
        conditions
            .iter()
            .flat_map(|c| std::iter::once(c).chain(&c.any)),
    )?;
    Ok(conditions)
}

fn model(params: &Params) -> Result<Model, HttpError> {
    let text = params
        .get("m")
        .ok_or_else(|| HttpError::bad_request("Missing the m parameter (the search, as JSON)"))?;
    let m: serde_json::Value = serde_json::from_str(text)
        .map_err(|e| HttpError::bad_request(format!("m is not JSON: {e}")))?;
    let class = m
        .get("class")
        .and_then(|c| c.as_str())
        .ok_or_else(|| HttpError::bad_request("The search has no class"))?
        .to_owned();
    let wheres = list_of(&m, "where");
    let shows = list_of(&m, "show");
    if wheres.len() > MAX_PARTS || shows.len() > MAX_PARTS {
        return Err(HttpError(
            422,
            format!("A search has at most {MAX_PARTS} conditions and {MAX_PARTS} columns"),
        ));
    }
    let conditions = conditions(wheres)?;
    let show = shows
        .iter()
        .filter_map(|k| k.as_str().map(str::to_owned))
        .collect();
    let area = match m.get("area") {
        None | Some(serde_json::Value::Null) => None,
        Some(a) => Some(area_spec(a)?),
    };
    let near = match m.get("near") {
        None | Some(serde_json::Value::Null) => None,
        Some(n) => Some(near_of(n)?),
    };
    let sort = match m.get("sort") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(key)) => Some(Sort {
            by: By::Key(key.clone()),
            desc: false,
        }),
        Some(o) => Some(Sort {
            by: sort_by(o, area.is_some(), near.is_some())?,
            desc: o.get("desc").and_then(|d| d.as_bool()).unwrap_or(false),
        }),
    };
    let q = m
        .get("q")
        .and_then(|q| q.as_str())
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let ids = match m.get("ids") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(a)) if a.len() <= MAX_ROWS => a
            .iter()
            .map(|v| {
                let t = text_of(Some(v));
                NamedNode::new(&t).map_err(|_| HttpError(422, format!("ids: {t} is not an IRI")))
            })
            .collect::<Result<_, _>>()?,
        Some(_) => {
            return Err(HttpError(
                422,
                format!("ids is a list of at most {MAX_ROWS} IRIs"),
            ));
        }
    };
    Ok(Model {
        class,
        conditions,
        show,
        area,
        near,
        sort,
        q,
        ids,
    })
}

/// What the `sort` object of a search names: a `key`, or the side of a `distance` (#1679) the
/// search must have.
fn sort_by(sort: &Value, area: bool, near: bool) -> Result<By, HttpError> {
    let bad = |message: &str| Err(HttpError(422, message.to_owned()));
    match (sort.get("key"), sort.get("distance")) {
        (Some(_), Some(_)) => bad("sort takes a key or a distance, not both"),
        (None, Some(side)) => match side.as_str() {
            Some("area") if area => Ok(By::Area),
            Some("near") if near => Ok(By::Near),
            Some("area") => bad("Sort by the distance to the area: the search has no area"),
            Some("near") => bad("Sort by the distance to the nearest: the search has no near"),
            _ => bad("The distance of sort is \"area\" or \"near\""),
        },
        (key, None) => match key.and_then(Value::as_str) {
            Some(key) => Ok(By::Key(key.to_owned())),
            None => bad("sort has no key"),
        },
    }
}

/// The `near` of a search (#1677): `{"class", "where", "dist"}`.
fn near_of(near: &Value) -> Result<Near, HttpError> {
    let bad = |message: String| HttpError::bad_request(message);
    let Value::Object(o) = near else {
        return Err(bad("near is an object with a class and a dist".to_owned()));
    };
    // A misspelt member must not silently ask for something else.
    if let Some(k) = o
        .keys()
        .find(|k| !matches!(k.as_str(), "class" | "where" | "dist"))
    {
        return Err(bad(format!(
            "Unknown member {k} of near: class, where, dist"
        )));
    }
    let class = o
        .get("class")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("near needs a class".to_owned()))?
        .to_owned();
    let wheres = match o.get("where") {
        None | Some(Value::Null) => &[][..],
        Some(Value::Array(a)) => a,
        Some(_) => return Err(bad("The where of near is a list of conditions".to_owned())),
    };
    if wheres.len() > MAX_PARTS {
        return Err(HttpError(
            422,
            format!("near has at most {MAX_PARTS} conditions"),
        ));
    }
    let dist = match o.get("dist") {
        None | Some(Value::Null) => return Err(bad("near needs a dist".to_owned())),
        Some(Value::String(d)) => crate::area::metres(d)?,
        Some(d) => crate::area::metres(&d.to_string())?,
    };
    Ok(Near {
        class,
        conditions: conditions(wheres)?,
        dist,
    })
}

/// The `area` of a search (#1645): a map's box (`[minLon, minLat, maxLon, maxLat]` in CRS84, or
/// the same as text), which the geometry intersects, or `{"geometry", "rel", "dist"}`, with a
/// geometry as WKT, a resource's IRI or such a box, and `rel` and `dist` as the map takes them.
fn area_spec(area: &Value) -> Result<AreaSpec, HttpError> {
    let bad = |message: String| HttpError::bad_request(message);
    let bbox = |numbers: &[Value]| -> Result<String, HttpError> {
        let text: Vec<String> = numbers
            .iter()
            .map(|n| match n {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect();
        crate::ogc::crs84_bbox(&text.join(","))
    };
    let of = match area {
        Value::Array(a) => return AreaSpec::parse(&bbox(a)?, None, None),
        Value::String(text) => {
            return AreaSpec::parse(&crate::ogc::crs84_bbox(text)?, None, None);
        }
        Value::Object(of) => of,
        other => return Err(bad(format!("area {other}: a box or an object"))),
    };
    // A misspelt `rel` would otherwise silently be `intersects`.
    if let Some(name) = of
        .keys()
        .find(|k| !matches!(k.as_str(), "geometry" | "rel" | "dist"))
    {
        return Err(bad(format!(
            "Unknown member {name} of area: geometry, rel or dist"
        )));
    }
    let given = |name: &str| of.get(name).filter(|v| !v.is_null());
    let geometry = match given("geometry") {
        Some(Value::Array(a)) => bbox(a)?,
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => {
            return Err(bad(
                "area needs a geometry: WKT, a resource's IRI or a box".to_owned()
            ));
        }
    };
    let rel = match given("rel") {
        None => None,
        Some(Value::String(rel)) => Some(rel.as_str()),
        Some(other) => return Err(bad(format!("rel={other}: the name of a relation"))),
    };
    let dist = match given("dist") {
        None => None,
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(other) => return Err(bad(format!("dist={other}: a number of metres"))),
    };
    let spec = AreaSpec::parse(&geometry, rel, dist.as_deref())?;
    if spec.layer().is_some() {
        return Err(bad(format!(
            "area {geometry}: a search takes no layer, only WKT, a resource's IRI or a box"
        )));
    }
    Ok(spec)
}

/// The class of `m`.
fn class_of<'a>(sets: &'a [ApiSet], m: &Model) -> Result<&'a ApiSet, HttpError> {
    super::lookup_class(sets, &m.class)
        .ok_or_else(|| HttpError(404, format!("No class {} to search", m.class)))
}

/// The area of `m` with its geometry read, once for all the queries of a request.
fn area_of(
    sets: &[ApiSet],
    m: &Model,
    entry: &Entry,
    view: &View,
) -> Result<Option<Area>, HttpError> {
    let set = class_of(sets, m)?;
    let Some(spec) = &m.area else {
        return Ok(None);
    };
    if set.geometry.is_none() {
        return Err(HttpError(
            422,
            format!("{} has no geometry to search an area on", set.title),
        ));
    }
    spec.read(entry, view).map(Some)
}

/// SPARQL that picks the label (`var`) of a group that suits a reader of `lang` best, as
/// [`crate::tiles::label_rank`] ranks them, and of several as good the least (#1775): the rank
/// is written before each label, so that the least of all is the one.
fn best_label(var: &str, lang: &str) -> String {
    // `lang` may hold anything: what cannot be a language tag is left out.
    let lang = lang.to_ascii_lowercase();
    let mut wanted: Vec<&str> = lang
        .split(',')
        .map(str::trim)
        .filter(|t| crate::tiles::is_language_tag(t))
        .take(crate::MAX_LANGUAGES)
        .collect();
    if wanted.is_empty() {
        wanted.push("en");
    }
    let primary = |t: &str| t.split('-').next().unwrap_or(t).to_owned();
    // One character for each rank, in the order of their code points: 0 to 9, then a, b, c…
    let digit = |rank: usize| char::from_digit(rank as u32, 36).unwrap_or('z');
    let after = 2 * wanted.len();
    let tag = format!("LANG({var})");
    let mut rank = format!(
        "IF({tag} = \"\", \"{}\", \"{}\")",
        digit(after + 1),
        digit(after + 2)
    );
    if wanted.iter().all(|w| primary(w) != "en") {
        rank = format!(
            "IF(LANGMATCHES({tag}, \"en\"), \"{}\", {rank})",
            digit(after)
        );
    }
    for (i, w) in wanted.iter().enumerate().rev() {
        // `nl-BE, nl`: a label that is `nl` is found by the first already.
        if wanted[..i].iter().any(|v| primary(v) == primary(w)) {
            continue;
        }
        rank = format!(
            "IF(LANGMATCHES({tag}, \"{}\"), \"{}\", {rank})",
            primary(w),
            digit(2 * i + 1)
        );
        rank = format!("IF(LCASE({tag}) = \"{w}\", \"{}\", {rank})", digit(2 * i));
    }
    format!("SUBSTR(MIN(CONCAT({rank}, STR({var}))), 2)")
}

/// Whether the labels of `set` may be in languages: not when its shape says that they are
/// plain strings, whose least label needs no rank.
fn labels_in_languages(set: &ApiSet) -> bool {
    let Some(label) = &set.label else {
        return false;
    };
    !set.fields.iter().any(|f| {
        f.path == *label
            && f.datatype
                .as_ref()
                .is_some_and(|d| d.as_str() == "http://www.w3.org/2001/XMLSchema#string")
    })
}

/// A column of the answer: the variable, the property, and the variable of a reference's label.
struct Column<'a> {
    var: String,
    field: &'a Field,
    label: Option<String>,
    /// A shown property with several values: read for the rows shown by a second query
    /// (`results`), so that columns do not multiply the rows of the search.
    many: bool,
}

/// The values a column with several values shows at most per row.
const MAX_SHOWN: usize = 10;

/// The keys of what a class's geometries are, beside those of its properties (#1680): their
/// type, and their length and area in metres and square metres. A property's key has no `@`.
const GEOMETRY_TYPE: &str = "@geometry";
const LENGTH: &str = "@length";
const AREA: &str = "@area";

/// For the key of a geometry's type or measure: its kind and the pattern that binds it to `v`,
/// for each geometry of `?s`; `None` for another key. Lines have a length and polygons an area:
/// a polygon's perimeter is no length to find it by.
fn of_geometry(
    set: &ApiSet,
    key: &str,
    v: &str,
) -> Result<Option<(&'static str, String)>, HttpError> {
    let (kind, value) = match key {
        GEOMETRY_TYPE => (
            "text",
            format!("BIND(STRAFTER(STR(<{GEOF}geometryType>({v}g)), \"#\") AS {v})"),
        ),
        LENGTH => (
            "number",
            format!("FILTER(<{GEOF}dimension>({v}g) = 1) BIND(<{GEOF}metricLength>({v}g) AS {v})"),
        ),
        AREA => (
            "number",
            format!("FILTER(<{GEOF}dimension>({v}g) = 2) BIND(<{GEOF}metricArea>({v}g) AS {v})"),
        ),
        _ => return Ok(None),
    };
    let Some(ways) = &set.geometry else {
        return Err(HttpError(422, format!("{} has no geometry", set.title)));
    };
    let g = format!("{v}g");
    Ok(Some((
        kind,
        format!("{} {value}", ways.pattern("?s", &g).trim()),
    )))
}

/// GeoSPARQL's functions.
const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const SF: &str = "http://www.opengis.net/ont/sf#";

/// The pattern of one condition on `?s`, with `v` for its value, and the property it shows
/// (none for `exists`, `missing` and a geometry's type or measure). `i` numbers its other
/// variables.
fn condition<'a>(
    sets: &[ApiSet],
    set: &'a ApiSet,
    w: &Condition,
    v: &str,
    i: usize,
) -> Result<(String, Option<&'a Field>), HttpError> {
    let bad = |m: String| HttpError(422, m);
    let any = format!("?any{i}");
    let (kind, f, binds, binds_any) = match of_geometry(set, &w.key, v)? {
        Some((kind, binds)) => {
            // Whether there is a geometry at all asks nothing of it: a hundred times faster on
            // a million resources than reading the type of each.
            let binds_any = match &set.geometry {
                Some(ways) if w.key == GEOMETRY_TYPE => ways.pattern("?s", &any),
                _ => of_geometry(set, &w.key, &any)?.unwrap_or_default().1,
            };
            (kind, None, binds, binds_any)
        }
        None => {
            let f = set
                .fields
                .iter()
                .find(|f| f.key == w.key)
                .ok_or_else(|| bad(format!("{} has no key {}", set.title, w.key)))?;
            let binds = |v: &str| format!("?s {} {v} .", f.path);
            (kind(sets, f).0, Some(f), binds(v), binds(&any))
        }
    };
    // What a number compares with: a year by its number, so that no lexical form or time zone
    // of an xsd:gYear matters.
    let n = match kind {
        "year" => format!("YEAR({v})"),
        _ => v.to_owned(),
    };
    let value = w.value.trim();
    // A text to find may be a space; other values are read without their spaces around.
    let exact = matches!(w.op.as_str(), "has" | "matches");
    if !NO_VALUE.contains(&w.op.as_str())
        && (if exact {
            w.value.is_empty()
        } else {
            value.is_empty()
        })
    {
        return Err(bad(format!("Give a value for {}", w.key)));
    }
    let lower = || literal(&value.to_lowercase());
    // A reference or an IRI contains a text in its label or its IRI (#1217): what the grid's
    // filter box of that column finds.
    if w.op == "contains" && matches!(kind, "reference" | "iri") {
        let label = f.and_then(|f| label_path(sets, f));
        let text = match label {
            Some(label) => {
                return Ok((
                    format!(
                        "{binds} OPTIONAL {{ {v} {label} ?cl{i} }} FILTER(CONTAINS(LCASE(STR({v})), {x}) || CONTAINS(LCASE(STR(COALESCE(?cl{i}, \"\"))), {x}))",
                        x = lower()
                    ),
                    f,
                ));
            }
            None => format!("CONTAINS(LCASE(STR({v})), {})", lower()),
        };
        return Ok((format!("{binds} FILTER({text})"), f));
    }
    let measured = f.and_then(|f| by_time::measured(f.datatype.as_ref()));
    // A comparison with a number that no value can meet would find nothing without a word
    // (#1777). A key without a datatype holds values of several, maybe numbers.
    if matches!(
        w.op.as_str(),
        "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "between"
    ) {
        let instead = match kind {
            "number" | "year" => None,
            "text" if measured.is_some() || f.is_some_and(|f| f.datatype.is_none()) => None,
            "text" => Some("holds text: use contains, starts or is"),
            "date" => Some("holds dates: use before, after, from, until or on"),
            "boolean" => Some("holds yes or no: use true or false"),
            _ => Some("holds no numbers"),
        };
        if let Some(instead) = instead {
            return Err(bad(format!(
                "{} compares numbers, and {} {instead}",
                w.op, w.key
            )));
        }
    }
    let operand = |value: &str| match measured {
        Some(datatype) => by_time::measure(value, datatype),
        None => number(value).ok_or("a number"),
    };
    let filter = match w.op.as_str() {
        "exists" => {
            return Ok((format!("FILTER EXISTS {{ {binds_any} }}"), None));
        }
        "missing" => {
            return Ok((format!("FILTER NOT EXISTS {{ {binds_any} }}"), None));
        }
        "contains" => format!("CONTAINS(LCASE(STR({v})), {})", lower()),
        "starts" => format!("STRSTARTS(LCASE(STR({v})), {})", lower()),
        // Find and replace (#1154) counts what it would change: the text as typed, case and
        // all, or a regular expression, both as the replace on the page reads them.
        "has" => format!("CONTAINS(STR({v}), {})", literal(&w.value)),
        // `check_expressions` has seen it.
        "matches" => format!("REGEX(STR({v}), {})", literal(&w.value)),
        "true" | "false" => format!("{v} = {}", w.op),
        op if by_time::OPERATORS.contains(&op) => by_time::filter(op, v, value),
        "is" if matches!(kind, "reference" | "iri") => {
            let iri = NamedNode::new(value)
                .map_err(|_| bad(format!("{} is not an IRI: pick one from the list", value)))?;
            format!("{v} = {iri}")
        }
        "is" => format!("STR({v}) = {}", literal(value)),
        "between" => {
            let (a, b) = value
                .split_once("..")
                .ok_or(())
                .and_then(|(a, b)| Ok((operand(a).map_err(drop)?, operand(b).map_err(drop)?)))
                .map_err(|()| {
                    bad(match measured {
                        Some(xsd::TIME) => {
                            format!("Give {} as two times, like 07:30..09:00", w.key)
                        }
                        Some(_) => format!("Give {} as two durations, like PT1H..PT2H", w.key),
                        None => format!("Give {} as two numbers, like 10..20", w.key),
                    })
                })?;
            format!("{n} >= {a} && {n} <= {b}")
        }
        op => {
            let sign = match op {
                "eq" => "=",
                "ne" => "!=",
                "lt" => "<",
                "le" => "<=",
                "gt" => ">",
                "ge" => ">=",
                _ => return Err(bad(format!("Unknown operator {op}"))),
            };
            let to = operand(value).map_err(|what| bad(format!("{} needs {what}", w.key)))?;
            format!("{n} {sign} {to}")
        }
    };
    Ok((format!("{binds} FILTER({filter})"), f))
}

/// The class of `m` and the patterns of its conditions (but the `skip`th) on `?s`, with the
/// columns they show.
type Pattern<'a> = (&'a ApiSet, Vec<String>, Vec<Column<'a>>);

/// What a search's queries run on, and until when.
#[derive(Clone, Copy)]
struct Run<'a> {
    entry: &'a Entry,
    view: &'a View,
    until: Option<std::time::Instant>,
}

impl Run<'_> {
    fn left(&self) -> Option<Duration> {
        self.until
            .map(|d| d.saturating_duration_since(std::time::Instant::now()))
    }
}

/// `area` is that of `m` ([`area_of`]). With `run`, the patterns are to be run there: a line way
/// is narrowed by its lines' boxes (see [`crate::geometry_ways::Ways::near`]) and the resources
/// near another class are listed. The SPARQL shown to users is made without.
fn pattern<'a>(
    sets: &'a [ApiSet],
    m: &Model,
    area: Option<&Area>,
    skip: Option<usize>,
    run: Option<Run<'_>>,
) -> Result<Pattern<'a>, HttpError> {
    let set = class_of(sets, m)?;
    // Records are resources with an IRI (#1382): a blank node has no address to open, page or
    // link to, so it is neither listed nor counted.
    let mut pattern = vec![set.members("?s"), "FILTER(isIRI(?s))".to_owned()];
    if !m.ids.is_empty() {
        let ids: Vec<String> = m.ids.iter().map(ToString::to_string).collect();
        pattern.insert(0, format!("VALUES ?s {{ {} }}", ids.join(" ")));
    }
    if let (Some(area), Some(ways)) = (area, &set.geometry) {
        // A search reads its whole class, for its rows as for its count: they are in order. So
        // MINUS for disjoint, 4 times faster on a million resources than a test of each.
        let filter = area.filter(ways, "?s", true, run.map(|r| (r.entry, r.view)));
        if area.is_disjoint() {
            pattern.push(format!(
                "FILTER EXISTS {{ {} }}",
                ways.pattern("?s", "?areaG")
            ));
        }
        pattern.push(filter.sparql.trim_start().to_owned());
    }
    if let Some(of) = &m.near {
        // Of the search's own resources, as far as every query of it keeps them alike: not its
        // conditions, one of which a facet's values leave out.
        let mine = match run {
            Some(_) => pattern.join(" "),
            None => set.members("?s"),
        };
        let narrow = m.area.is_some() || !m.ids.is_empty();
        let nearest = m.distance() == Some(&By::Near);
        pattern.push(near_pattern(sets, set, of, mine, narrow, nearest, run)?);
    }
    let (kept, columns) = condition_patterns(sets, set, &m.conditions, skip)?;
    pattern.extend(kept);
    Ok((set, pattern, columns))
}

/// The patterns of `conditions` (but the `skip`th) on `?s`, a resource of `set`, and the
/// columns they show.
fn condition_patterns<'a>(
    sets: &[ApiSet],
    set: &'a ApiSet,
    conditions: &[Condition],
    skip: Option<usize>,
) -> Result<(Vec<String>, Vec<Column<'a>>), HttpError> {
    let mut pattern = Vec::new();
    let mut columns: Vec<Column> = Vec::new();
    for (i, w) in conditions.iter().enumerate() {
        if skip == Some(i) {
            continue;
        }
        if w.any.is_empty() {
            let v = format!("?w{i}");
            let (p, f) = condition(sets, set, w, &v, i)?;
            pattern.push(p);
            // A property is one column, however many conditions name it (#1790).
            if let Some(field) = f
                && !columns.iter().any(|c: &Column| c.field.key == field.key)
            {
                columns.push(Column {
                    var: v,
                    field,
                    label: None,
                    many: false,
                });
            }
        } else {
            // "or": a UNION of the alternatives; DISTINCT ?s (or GROUP BY ?s) keeps one row.
            let mut branches = Vec::new();
            for (j, a) in w.any.iter().enumerate() {
                let (p, _) = condition(sets, set, a, &format!("?w{i}_{j}"), i * 100 + j)?;
                // ?s is bound in each branch: a branch evaluates on its own, and an
                // EXISTS filter on an unbound ?s would match as soon as anything matches.
                branches.push(format!("{{ {} {p} }}", set.members("?s")));
            }
            pattern.push(branches.join(" UNION "));
        }
    }
    Ok((pattern, columns))
}

/// The filter that keeps the resources `?s` of `set`, those of `mine` (patterns), with a
/// geometry at most `of.dist` metres from one of another resource that `of` finds (#1677): the
/// list of them, made for `run`, or plain SPARQL without it.
fn near_pattern(
    sets: &[ApiSet],
    set: &ApiSet,
    of: &Near,
    mine: String,
    narrow: bool,
    nearest: bool,
    run: Option<Run<'_>>,
) -> Result<String, HttpError> {
    let other = super::lookup_class(sets, &of.class)
        // The Search page knows this message by its text (search-near.js).
        .ok_or_else(|| HttpError::bad_request(format!("near: no class {} to search", of.class)))?;
    let side = |set: &'_ ApiSet| {
        set.geometry.clone().ok_or_else(|| {
            HttpError(
                422,
                format!("{} has no geometry to search a distance on", set.title),
            )
        })
    };
    let (my_ways, their_ways) = (side(set)?, side(other)?);
    // The other class's resources as a search of it finds them.
    let mut theirs = vec![other.members("?s"), "FILTER(isIRI(?s))".to_owned()];
    theirs.extend(condition_patterns(sets, other, &of.conditions, None)?.0);
    let near = crate::near::Near {
        mine: crate::near::Side {
            members: mine,
            ways: &my_ways,
        },
        theirs: crate::near::Side {
            members: theirs.join(" "),
            ways: &their_ways,
        },
        dist: of.dist,
        narrow,
        nearest,
    };
    match run {
        Some(run) => Ok(near.values(run.entry, run.view, run.left())?.to_string()),
        None => Ok(near.sparql()),
    }
}

/// How a search's SPARQL is asked for.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    /// Its number of resources.
    Count,
    /// Its rows, but the columns with several values, which `results` reads apart.
    Rows,
    /// One query with every column, the values of those with several joined (for the Query page).
    Whole,
}

/// The SPARQL of `m`: the rows (with `limit`, after `offset`) or their number; and the columns.
#[allow(clippy::too_many_arguments)]
fn sparql<'a>(
    sets: &'a [ApiSet],
    m: &Model,
    area: Option<&Area>,
    limit: usize,
    offset: usize,
    ask: Ask,
    lang: &str,
    run: Option<Run<'_>>,
) -> Result<(String, &'a ApiSet, Vec<Column<'a>>), HttpError> {
    let bad = |m: String| HttpError(422, m);
    let (set, mut pattern, mut columns) = pattern(sets, m, area, None, run)?;
    // `q`: the label holds the text, case aside (a class without a label path: its IRI).
    if let Some(q) = &m.q {
        let text = match &set.label {
            Some(label) => {
                pattern.push(format!("OPTIONAL {{ ?s {label} ?ql }}"));
                "COALESCE(STR(?ql), STR(?s))"
            }
            None => "STR(?s)",
        };
        pattern.push(format!("FILTER(CONTAINS(LCASE({text}), {}))", literal(q)));
    }
    if ask == Ask::Count {
        return Ok((
            format!(
                "SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{\n  {}\n}}",
                pattern.join("\n  ")
            ),
            set,
            columns,
        ));
    }
    for (i, key) in m.show.iter().enumerate() {
        let Some(f) = set.fields.iter().find(|f| &f.key == key) else {
            return Err(bad(format!("{} has no key {key}", set.title)));
        };
        if columns.iter().any(|c| c.field.key == f.key) {
            continue;
        }
        let v = format!("?c{i}");
        let many = !f.single;
        if !(many && ask == Ask::Rows) {
            pattern.push(format!("OPTIONAL {{ ?s {} {v} }}", f.path));
        }
        columns.push(Column {
            var: v,
            field: f,
            label: None,
            many,
        });
    }
    // A reference's label path, to show a label instead of its IRI; `results` reads the
    // labels afterwards, so that each label belongs to the IRI shown.
    for c in &mut columns {
        c.label = label_path(sets, c.field);
    }
    if let Some(label) = &set.label {
        pattern.push(format!("OPTIONAL {{ ?s {label} ?label }}"));
    }
    // MIN, not SAMPLE: the same data always gives the same answer.
    let label = match labels_in_languages(set) {
        true => best_label("?label", lang),
        false => "MIN(?label)".to_owned(),
    };
    let mut select = vec!["?s".to_owned(), format!("({label} AS ?l)")];
    for c in &columns {
        match (c.many, ask) {
            (true, Ask::Rows) => {}
            (true, _) => select.push(format!(
                "(GROUP_CONCAT(DISTINCT STR({0}); separator=\", \") AS {0}_)",
                c.var
            )),
            _ => select.push(format!("(MIN({0}) AS {0}_)", c.var)),
        }
    }
    // The distance to sort by, last, so that the columns keep their places: the least of the
    // resource's geometries, or the nearest resource's.
    match (m.distance(), area, &set.geometry) {
        (Some(By::Area), Some(area), Some(ways)) => {
            pattern.push(format!(
                "{} BIND({} AS ?areaD)",
                ways.pattern("?s", "?areaDW"),
                area.distance_from("?areaDW")
            ));
            select.push(format!("(MIN(?areaD) AS {DISTANCE})"));
        }
        (Some(By::Near), ..) => {
            select.push(format!(
                "(MIN({}) AS {DISTANCE})",
                crate::near::DISTANCE_VAR
            ));
        }
        _ => {}
    }
    // By label, or by a column with one value per row (#81), then by label and IRI so that
    // pages follow each other.
    let by = match &m.sort {
        None => String::new(),
        Some(Sort {
            by: By::Area | By::Near,
            desc,
        }) => match desc {
            true => format!("DESC({DISTANCE}) "),
            false => format!("{DISTANCE} "),
        },
        Some(Sort {
            by: By::Key(key), ..
        }) if key == "label" => String::new(),
        Some(Sort {
            by: By::Key(key),
            desc,
        }) => {
            let Some(c) = columns.iter().find(|c| &c.field.key == key) else {
                return Err(bad(format!(
                    "Sort by {key}: it is no condition's or shown property"
                )));
            };
            if c.many {
                return Err(bad(format!(
                    "Sort by {key}: it may have several values (no sh:maxCount 1)"
                )));
            }
            // Numbers as numbers, dates by when they start (#2214), durations and clock
            // times as SPARQL does (#2266), other values by their text;
            // rows without one last.
            let v = format!("{}_", c.var);
            let by_value = match kind(sets, c.field).0 {
                "date" => by_time::start(&v),
                _ => format!("<http://www.w3.org/2001/XMLSchema#double>({v})"),
            };
            let order = match by_time::measured(c.field.datatype.as_ref()) {
                Some(_) => v.clone(),
                None => format!("COALESCE({by_value}, LCASE(STR({v})))"),
            };
            if *desc {
                format!("(!BOUND({v})) DESC({order}) ")
            } else {
                format!("(!BOUND({v})) {order} ")
            }
        }
    };
    let label_desc = matches!(&m.sort, Some(Sort { by: By::Key(k), desc: true }) if k == "label");
    let label_order = if label_desc {
        "DESC(LCASE(STR(?l))) ?s"
    } else {
        "LCASE(STR(?l)) ?s"
    };
    let offset = if offset > 0 {
        format!("\nOFFSET {offset}")
    } else {
        String::new()
    };
    Ok((
        format!(
            "SELECT {} WHERE {{\n  {}\n}}\nGROUP BY ?s\nORDER BY {by}{label_order}\nLIMIT {}{offset}",
            select.join(" "),
            pattern.join("\n  "),
            limit + 1
        ),
        set,
        columns,
    ))
}

pub(super) fn literal(s: &str) -> String {
    tripletrail::oxigraph::model::Literal::new_simple_literal(s).to_string()
}

/// A number as SPARQL writes it, or None.
fn number(s: &str) -> Option<String> {
    let s = s.trim();
    let n: f64 = s.parse().ok()?;
    (n.is_finite() && !s.contains(['i', 'n', 'I', 'N']))
        .then(|| s.trim_start_matches('+').to_owned())
}

/// The most values `/search/values` gives.
const MAX_VALUES: usize = 100;
/// The values of a number key it reads to put a number written in several ways together.
const MAX_NUMBERS: usize = 10_000;

/// The rows of [`values`] (a value, its resources) with a number written in several
/// ways once (#1751), counted again over `body` so that a resource with two of them counts once.
fn by_number(
    entry: &Entry,
    found: Vec<Vec<Option<Term>>>,
    body: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<Vec<Option<Term>>>, HttpError> {
    let count = |t: &Option<Term>| match t {
        Some(Term::Literal(l)) => l.value().parse::<u64>().unwrap_or(0),
        _ => 0,
    };
    let counted = found
        .into_iter()
        .map(|mut r| {
            let n = count(&r[1]);
            (r.swap_remove(0), n)
        })
        .collect();
    let mut merged = crate::numbers::merged(counted);
    if !merged.several.is_empty() {
        let query = format!(
            "SELECT ?same (COUNT(DISTINCT ?s) AS ?n) WHERE {{ {} {body} }} GROUP BY ?same",
            crate::numbers::same_values(&merged.several, "?v")
        );
        for r in crate::ogc::run(entry, &query, timeout, view)? {
            if let Some(c) = merged.counted.get_mut(count(&r[0]) as usize) {
                c.1 = count(&r[1]);
            }
        }
        merged.counted.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    }
    Ok(merged
        .counted
        .into_iter()
        .map(|(v, n)| {
            let n = tripletrail::oxigraph::model::Literal::from(n);
            vec![v, Some(n.into())]
        })
        .collect())
}

/// `GET /{ds}/search/values?m=&key=&at=&q=&limit=`: the values `key` takes among the
/// resources the search finds, most frequent first, with how many resources have each (and a
/// reference's label): to suggest values for a condition. `at` is the index of the condition
/// being edited, left out of the search; `q` keeps the values whose text (or label) contains it.
pub(crate) fn values(
    state: &State,
    entry: &Entry,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Reply, HttpError> {
    use tripletrail::oxigraph::model::Term;
    let m = model(params)?;
    let key = params
        .get("key")
        .ok_or_else(|| HttpError::bad_request("Missing the key parameter"))?;
    let at = match params.get("at") {
        Some(a) => Some(
            a.parse::<usize>()
                .map_err(|_| HttpError::bad_request("at is the index of a condition"))?,
        ),
        None => None,
    };
    let limit = match params.get("limit") {
        Some(l) => l
            .parse::<usize>()
            .ok()
            .filter(|l| (1..=MAX_VALUES).contains(l))
            .ok_or_else(|| {
                HttpError::bad_request(format!("limit is a number from 1 to {MAX_VALUES}"))
            })?,
        None => 20,
    };
    // A number key's values in equal-width buckets, for the facet's bar chart (#1270).
    let buckets = match params.get("buckets") {
        Some(b) => {
            if params.get("q").is_some() || params.get("limit").is_some() {
                return Err(HttpError::bad_request(
                    "buckets counts every value: it takes no q or limit",
                ));
            }
            Some(
                b.parse::<usize>()
                    .ok()
                    .filter(|b| (1..=MAX_BUCKETS).contains(b))
                    .ok_or_else(|| {
                        HttpError::bad_request(format!(
                            "buckets is a number from 1 to {MAX_BUCKETS}"
                        ))
                    })?,
            )
        }
        None => None,
    };
    let sets = sets_for(state, entry, view, Reader::Search)?;
    let area = area_of(&sets, &m, entry, view)?;
    let run = Run {
        entry,
        view,
        until: timeout.map(|t| std::time::Instant::now() + t),
    };
    let (set, mut pattern, _) = pattern(&sets, &m, area.as_ref(), at, Some(run))?;
    let timeout = run.left();
    let (kind, field, binds) = match of_geometry(set, key, "?v")? {
        Some((kind, binds)) => (kind, None, format!("{binds} FILTER(BOUND(?v))")),
        None => {
            let field = set
                .fields
                .iter()
                .find(|f| f.key == *key)
                .ok_or_else(|| HttpError(422, format!("{} has no key {key}", set.title)))?;
            (
                kind(&sets, field).0,
                Some(field),
                format!("?s {} ?v .", field.path),
            )
        }
    };
    if let Some(n) = buckets {
        match (kind, field) {
            ("number", _) => pattern.push(format!("{binds} FILTER(isNumeric(?v))")),
            ("year", Some(f)) => pattern.push(format!(
                "?s {} ?vy . BIND(YEAR(?vy) AS ?v) FILTER(BOUND(?v))",
                f.path
            )),
            _ => return Err(HttpError(422, format!("{key} is not a number"))),
        }
        let mut body = histogram(entry, &pattern, n, timeout, view)?;
        match key {
            LENGTH => body["unit"] = "m".into(),
            AREA => body["unit"] = "m2".into(),
            _ => {}
        }
        body["key"] = key.into();
        body["kind"] = kind.into();
        return Ok(Reply::bytes(
            200,
            "application/json",
            body.to_string().into_bytes(),
        ));
    }
    // A link to other records on the geometry way lists its values like any link (#1378, #2208).
    if kind == "object"
        || (kind != "reference" && field.is_some_and(|f| is_geometry(entry, set, f, view)))
    {
        return Err(HttpError(422, format!("{key} has no values to list")));
    }
    pattern.push(binds);
    let label = field.and_then(|f| label_path(&sets, f));
    if let Some(q) = params.get("q").map(|q| q.trim()).filter(|q| !q.is_empty()) {
        let text = if let Some(label) = &label {
            pattern.push(format!("OPTIONAL {{ ?v {label} ?vl }}"));
            "COALESCE(?vl, STR(?v))"
        } else {
            "STR(?v)"
        };
        pattern.push(format!(
            "FILTER(CONTAINS(LCASE({text}), {}))",
            literal(&q.to_lowercase())
        ));
    }
    let body = pattern.join("\n  ");
    let query = format!(
        "SELECT ?v (COUNT(DISTINCT ?s) AS ?n) WHERE {{\n  {body}\n}}\nGROUP BY ?v\nORDER BY DESC(?n) ?v\nLIMIT {}",
        // Numbers are listed by their value: another way to write one may lie beyond the cut.
        if kind == "number" {
            MAX_NUMBERS
        } else {
            limit + 1
        }
    );
    let mut found = crate::ogc::run(entry, &query, timeout, view)?;
    if kind == "number" {
        found = by_number(entry, found, &body, timeout, view)?;
    }
    let more = found.len() > limit;
    // The labels of the values listed, whichever label holds `q`.
    let labels = match &label {
        Some(path) => {
            let iris = found.iter().take(limit).filter_map(|r| match &r[0] {
                Some(Term::NamedNode(n)) => Some(n.clone()),
                _ => None,
            });
            labels_at(entry, path, iris, timeout, view)?
        }
        None => Default::default(),
    };
    let values: Vec<_> = found
        .iter()
        .take(limit)
        .filter_map(|r| {
            let count = match &r[1] {
                Some(Term::Literal(l)) => l.value().parse::<u64>().unwrap_or(0),
                _ => 0,
            };
            let mut v = match r[0].as_ref()? {
                Term::NamedNode(n) => json!({"value": n.as_str(), "iri": true}),
                t @ Term::Literal(_) => json!({"value": crate::numbers::value_text(t)}),
                other => json!({"value": other.to_string()}),
            };
            if let Some(Term::NamedNode(n)) = &r[0]
                && let Some(l) = labels.get(n)
            {
                v["label"] = l.as_str().into();
            }
            v["count"] = count.into();
            Some(v)
        })
        .collect();
    let body = json!({"key": key, "kind": kind, "values": values, "more": more});
    Ok(Reply::bytes(
        200,
        "application/json",
        body.to_string().into_bytes(),
    ))
}

/// The most buckets `/search/values?buckets=` makes.
const MAX_BUCKETS: usize = 50;

/// A number key's values (`?v` of `?s` in `pattern`, numeric only) in `n` equal-width buckets
/// (#1270): `min`, `max`, `total` (the resources with a value) and `buckets`, each
/// `{from, to, count}`, `[from, to)` and the last `[from, to]`. A resource is counted in every
/// bucket that holds one of its values, as `between` finds it. When every value is a whole
/// number and the range holds fewer than `n`, a bucket per whole number (`from` = `to`).
fn histogram(
    entry: &Entry,
    pattern: &[String],
    n: usize,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Value, HttpError> {
    use tripletrail::oxigraph::model::Term;
    let number = |t: &Option<Term>| match t {
        Some(Term::Literal(l)) => l.value().trim().parse::<f64>().ok(),
        _ => None,
    };
    let body = pattern.join("\n  ");
    let range = crate::ogc::run(
        entry,
        &format!(
            "SELECT (MIN(?v) AS ?lo) (MAX(?v) AS ?hi) (COUNT(DISTINCT ?s) AS ?t) \
             (MIN(?w) AS ?whole) WHERE {{\n  {body}\n  BIND(IF(?v = FLOOR(?v), 1, 0) AS ?w)\n}}"
        ),
        timeout,
        view,
    )?;
    let empty = || Ok(json!({ "min": null, "max": null, "total": 0, "buckets": [] }));
    let Some(row) = range.first() else {
        return empty();
    };
    let (lo, hi) = match (number(&row[0]), number(&row[1])) {
        (Some(lo), Some(hi)) if lo.is_finite() && hi.is_finite() => (lo, hi),
        _ => return empty(),
    };
    let total = number(&row[2]).unwrap_or(0.0) as u64;
    let whole = number(&row[3]) == Some(1.0);
    bars((lo, hi), total, whole, n, |n, width| {
        let lit = |x: f64| format!("({x})");
        let found = crate::ogc::run(
            entry,
            &format!(
                "SELECT ?b (COUNT(DISTINCT ?s) AS ?c) WHERE {{\n  {body}\n  \
                 BIND(IF(?v >= {hi}, {last}, FLOOR((?v - {lo}) / {width})) AS ?b)\n}}\nGROUP BY ?b",
                hi = lit(hi),
                last = n - 1,
                lo = lit(lo),
                width = lit(width),
            ),
            timeout,
            view,
        )?;
        let mut counts = vec![0u64; n];
        for r in &found {
            if let (Some(b), Some(c)) = (number(&r[0]), number(&r[1])) {
                let b = (b.max(0.0) as usize).min(n - 1);
                counts[b] += c as u64;
            }
        }
        Ok(counts)
    })
}

/// The answer of [`histogram`] for `total` resources with values from `lo` to `hi`, `whole`
/// when all are whole numbers. `counts` gives the resources in each of a number of buckets of
/// a width.
fn bars(
    (lo, hi): (f64, f64),
    total: u64,
    whole: bool,
    n: usize,
    counts: impl FnOnce(usize, f64) -> Result<Vec<u64>, HttpError>,
) -> Result<Value, HttpError> {
    let range = json!({ "min": lo, "max": hi, "total": total });
    if lo == hi {
        let mut out = range;
        out["buckets"] = json!([{ "from": lo, "to": hi, "count": total }]);
        return Ok(out);
    }
    // A bar per whole number when they are fewer than n.
    let per_value = whole && hi - lo + 1.0 < n as f64;
    let (n, width) = if per_value {
        ((hi - lo) as usize + 1, 1.0)
    } else {
        (n, (hi - lo) / n as f64)
    };
    let counts = counts(n, width)?;
    let buckets: Vec<Value> = counts
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let from = lo + i as f64 * width;
            let to = if per_value {
                from
            } else if i + 1 == n {
                hi
            } else {
                lo + (i + 1) as f64 * width
            };
            json!({ "from": from, "to": to, "count": c })
        })
        .collect();
    let mut out = range;
    out["buckets"] = buckets.into();
    Ok(out)
}

/// `GET /{ds}/search/sparql?m=`: the SPARQL of a search, to run or edit elsewhere.
pub(crate) fn query_text(
    state: &State,
    entry: &Entry,
    params: &Params,
    view: &View,
) -> Result<Reply, HttpError> {
    let m = model(params)?;
    let sets = sets_for(state, entry, view, Reader::Search)?;
    let area = area_of(&sets, &m, entry, view)?;
    let (query, _, _) = sparql(
        &sets,
        &m,
        area.as_ref(),
        rows(params)?,
        0,
        Ask::Whole,
        view.language(),
        None,
    )?;
    Ok(Reply::bytes(
        200,
        "application/sparql-query; charset=utf-8",
        query.into_bytes(),
    ))
}

fn rows(params: &Params) -> Result<usize, HttpError> {
    rows_up_to(params, MAX_ROWS, DEFAULT_ROWS)
}

/// `limit`, from 1 to `max`, or `default`.
fn rows_up_to(params: &Params, max: usize, default: usize) -> Result<usize, HttpError> {
    match params.get("limit") {
        Some(l) => l
            .parse::<usize>()
            .ok()
            .filter(|l| (1..=max).contains(l))
            .ok_or_else(|| HttpError::bad_request(format!("limit is a number from 1 to {max}"))),
        None => Ok(default),
    }
}

/// The most rows a CSV of a search gives (`f=csv`, #81).
const MAX_CSV_ROWS: usize = 10_000;
/// The furthest a search pages (`offset`).
const MAX_OFFSET: usize = 1_000_000;

/// `GET /{ds}/search/results?m=`: the resources a search finds: how many, and the first
/// `limit` (100; at most 1,000) by label, each with its label and the values of the
/// conditions' and shown properties (a reference with its label), and the SPARQL it ran.
#[allow(clippy::too_many_arguments)]
pub(crate) fn results(
    state: &State,
    entry: &Entry,
    params: &Params,
    origin: &str,
    ds: &str,
    timeout: Option<Duration>,
    view: &View,
    lang: &str,
) -> Result<Reply, HttpError> {
    let m = model(params)?;
    let csv = match params.get("f") {
        None | Some("json") => false,
        Some("csv") => true,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "Unknown format {other}: json or csv"
            )));
        }
    };
    // A CSV is a file to keep, not a page: nothing in it would say that it stopped at 100 rows
    // (#1789).
    let limit = if csv {
        rows_up_to(params, MAX_CSV_ROWS, MAX_CSV_ROWS)?
    } else {
        rows(params)?
    };
    let offset = match params.get("offset") {
        None => 0,
        Some(o) => o
            .parse::<usize>()
            .ok()
            .filter(|o| *o <= MAX_OFFSET)
            .ok_or_else(|| {
                HttpError::bad_request(format!("offset is a number from 0 to {MAX_OFFSET}"))
            })?,
    };
    let sets = sets_for(state, entry, view, Reader::Search)?;
    let area = area_of(&sets, &m, entry, view)?;
    let area = area.as_ref();
    let run = Run {
        entry,
        view,
        until: timeout.map(|t| std::time::Instant::now() + t),
    };
    let left = || run.left();
    let (query, set, columns) = sparql(&sets, &m, area, limit, offset, Ask::Rows, lang, Some(run))?;
    let (counting, _, _) = sparql(&sets, &m, area, limit, 0, Ask::Count, lang, Some(run))?;
    let found = crate::ogc::run(entry, &query, left(), view)?;
    let total = match crate::ogc::run(entry, &counting, left(), view)?
        .first()
        .and_then(|r| r.first().cloned().flatten())
    {
        Some(Term::Literal(l)) => l.value().parse::<u64>().unwrap_or(0),
        _ => 0,
    };
    let shown: Vec<(&NamedNode, &Vec<Option<Term>>)> = found
        .iter()
        .take(limit)
        .filter_map(|r| match &r[0] {
            Some(Term::NamedNode(s)) => Some((s, r)),
            _ => None,
        })
        .collect();
    // Each row's values per column: from the search's row, or for a column with several
    // values from a query of its own on the rows shown, the first MAX_SHOWN in order, with
    // how many more there are. The condition on a shown property chooses the resources, not
    // which of their values to show. A CSV has every value of every column: importing the file
    // again must not delete what it left out (#2419).
    let listed = |c: &Column| c.many || csv || (!c.field.single && m.show.contains(&c.field.key));
    let most = if csv { usize::MAX } else { MAX_SHOWN };
    let mut cells: Vec<Vec<(Vec<Term>, usize)>> = vec![Vec::new(); shown.len()];
    let one: Vec<&Column> = columns.iter().filter(|c| !listed(c)).collect();
    let others = other_values(entry, &shown, &one, left(), view)?;
    let mut at = 2;
    for c in &columns {
        if !listed(c) {
            for (row, (s, r)) in cells.iter_mut().zip(&shown) {
                let more = others.get(&((*s).clone(), c.field.key.as_str())).copied();
                row.push((r[at].clone().into_iter().collect(), more.unwrap_or(0)));
            }
            at += 1;
            continue;
        }
        at += usize::from(!c.many);
        let mut of: HashMap<&NamedNode, (Vec<Term>, usize)> = HashMap::new();
        if !shown.is_empty() {
            // References in the order of their labels (the IRI where there is none), as the
            // rows are; other values in their own order.
            let order = match &c.label {
                Some(path) => format!(
                    "OPTIONAL {{ ?v {path} ?label }} }} GROUP BY ?s ?v ORDER BY ?s (COALESCE({}, STR(?v))) ?v",
                    best_label("?label", lang)
                ),
                None => "} GROUP BY ?s ?v ORDER BY ?s ?v".to_owned(),
            };
            let query = format!(
                "SELECT ?s ?v WHERE {{ VALUES ?s {{ {} }} ?s {} ?v {order}",
                shown
                    .iter()
                    .map(|(s, _)| s.to_string())
                    .collect::<Vec<_>>()
                    .join(" "),
                c.field.path
            );
            let iris: HashMap<&NamedNode, &NamedNode> =
                shown.iter().map(|(s, _)| (*s, *s)).collect();
            for r in crate::ogc::run(entry, &query, left(), view)? {
                if let (Some(Term::NamedNode(s)), Some(v)) = (&r[0], &r[1])
                    && let Some(s) = iris.get(s)
                {
                    let e = of.entry(s).or_default();
                    if e.0.len() < most {
                        e.0.push(v.clone());
                    } else {
                        e.1 += 1;
                    }
                }
            }
        }
        for (row, (s, _)) in cells.iter_mut().zip(&shown) {
            row.push(of.remove(s).unwrap_or_default());
        }
    }
    // The labels of the references shown, per label path: one query for each.
    let mut labels: HashMap<(&String, NamedNode), String> = HashMap::new();
    // A CSV gives their IRIs alone.
    let labelled = if csv { &[] } else { &columns[..] };
    let mut paths: Vec<&String> = labelled.iter().filter_map(|c| c.label.as_ref()).collect();
    paths.sort();
    paths.dedup();
    for path in paths {
        let iris: Vec<NamedNode> = cells
            .iter()
            .flat_map(|row| {
                columns
                    .iter()
                    .zip(row)
                    .filter(|(c, _)| c.label.as_ref() == Some(path))
                    .flat_map(|(_, (terms, _))| terms)
                    .filter_map(|t| match t {
                        Term::NamedNode(n) => Some(n.clone()),
                        _ => None,
                    })
            })
            .collect();
        for (iri, label) in labels_at(entry, path, iris, left(), view)? {
            labels.insert((path, iri), label);
        }
    }
    let value = |t: &Option<Term>, label: Option<&String>| match t {
        None => serde_json::Value::Null,
        Some(Term::NamedNode(n)) => {
            let mut v = json!({
                "iri": n.as_str(),
                "describe": describe_link(origin, ds, n.as_str()),
            });
            if let Some(l) = label {
                v["label"] = l.as_str().into();
            }
            v
        }
        Some(term) => plain(term),
    };
    let more = found.len() > limit;
    let rows: Vec<_> = shown
        .iter()
        .zip(&cells)
        .map(|((s, r), row)| {
            let mut values = serde_json::Map::new();
            let mut left_out = serde_json::Map::new();
            for (c, (terms, rest)) in columns.iter().zip(row) {
                let one = |t: &Term| {
                    let label = match (&c.label, t) {
                        (Some(path), Term::NamedNode(n)) => labels.get(&(path, n.clone())),
                        _ => None,
                    };
                    value(&Some(t.clone()), label)
                };
                let v = if listed(c) {
                    serde_json::Value::Array(terms.iter().map(one).collect())
                } else {
                    terms.first().map(one).unwrap_or(serde_json::Value::Null)
                };
                values.insert(c.field.key.clone(), v);
                if *rest > 0 {
                    left_out.insert(c.field.key.clone(), (*rest).into());
                }
            }
            let label = match &r[1] {
                Some(Term::Literal(l)) => Some(l.value().to_owned()),
                _ => None,
            };
            let mut row = json!({
                "iri": s.as_str(),
                "label": label,
                "describe": describe_link(origin, ds, s.as_str()),
                "values": values,
            });
            // In metres, the last column when the rows are sorted by it.
            if m.distance().is_some()
                && let Some(Some(Term::Literal(l))) = r.last()
                && let Ok(metres) = l.value().parse::<f64>()
            {
                row["distance"] = metres.into();
            }
            if !left_out.is_empty() {
                row["moreValues"] = left_out.into();
            }
            row
        })
        .collect();
    let columns: Vec<_> = columns
        .iter()
        .map(|c| {
            json!({
                "key": c.field.key,
                "title": c.field.title(lang),
                "kind": kind(&sets, c.field).0,
            })
        })
        .collect();
    if csv {
        let distance = m.distance().is_some();
        return Ok(csv_reply(&set.slug, &columns, &rows, distance));
    }
    let body = json!({
        "class": set.slug,
        "title": set.title,
        "count": total,
        "offset": offset,
        "more": more,
        "columns": columns,
        "rows": rows,
        // The list of those near another class is no query to read (#1677).
        "sparql": match m.near {
            Some(_) => sparql(&sets, &m, area, limit, offset, Ask::Rows, lang, None)?.0,
            None => query,
        },
    });
    Ok(Reply::bytes(
        200,
        "application/json",
        body.to_string().into_bytes(),
    ))
}

/// How many values the resources `shown` have beside the one that a column of `one` value shows:
/// a condition's property, or data with more values than its shape allows (#2419).
fn other_values<'a>(
    entry: &Entry,
    shown: &[(&NamedNode, &Vec<Option<Term>>)],
    one: &[&'a Column],
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<(NamedNode, &'a str), usize>, HttpError> {
    let mut others = HashMap::new();
    if shown.is_empty() || one.is_empty() {
        return Ok(others);
    }
    let of: Vec<String> = one
        .iter()
        .enumerate()
        .map(|(k, c)| format!("{{ ?s {} ?v BIND({k} AS ?k) }}", c.field.path))
        .collect();
    let query = format!(
        "SELECT ?s ?k (COUNT(DISTINCT ?v) AS ?n) WHERE {{ VALUES ?s {{ {} }} {} }} \
         GROUP BY ?s ?k HAVING(COUNT(DISTINCT ?v) > 1)",
        shown
            .iter()
            .map(|(s, _)| s.to_string())
            .collect::<Vec<_>>()
            .join(" "),
        of.join(" UNION ")
    );
    for r in crate::ogc::run(entry, &query, timeout, view)? {
        if let [
            Some(Term::NamedNode(s)),
            Some(Term::Literal(k)),
            Some(Term::Literal(n)),
        ] = &r[..]
            && let (Ok(k), Ok(n)) = (k.value().parse::<usize>(), n.value().parse::<usize>())
            && let Some(c) = one.get(k)
        {
            others.insert((s.clone(), c.field.key.as_str()), n - 1);
        }
    }
    Ok(others)
}

/// A value as the search's answer gives it: a number or boolean as one, other values as text.
fn plain(term: &Term) -> Value {
    match term {
        Term::NamedNode(n) => n.as_str().into(),
        Term::Literal(l) => {
            let dt = l.datatype().as_str();
            let number = matches!(
                dt.strip_prefix("http://www.w3.org/2001/XMLSchema#"),
                Some("integer" | "decimal" | "double" | "float" | "int" | "long" | "short")
            );
            // With all its digits, as the REST API gives it (#2270).
            if number && let Some(n @ Value::Number(_)) = crate::ogc::value(term) {
                return n;
            }
            if dt.ends_with("#boolean") {
                return (l.value() == "true" || l.value() == "1").into();
            }
            l.value().into()
        }
        other => other.to_string().into(),
    }
}

/// A value as a CSV of a search has it.
pub(super) fn csv_text(term: &Term) -> String {
    csv_cell(&plain(term))
}

/// A value of the answer as the text of a CSV's cell.
fn csv_cell(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(csv_cell).collect::<Vec<_>>().join(" | "),
        Value::Object(o) => o
            .get("iri")
            .and_then(|i| i.as_str())
            .unwrap_or_default()
            .to_owned(),
        Value::Number(n) => crate::json_number::plain(n.as_str()).unwrap_or_else(|| n.to_string()),
        other => other.to_string(),
    }
}

/// Whether a spreadsheet would run a cell of a CSV as a formula: it gets a `'` before it.
fn risky(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r']) && text.parse::<f64>().is_err()
}

/// A cell without the `'` that a CSV puts before what a spreadsheet would run.
pub(super) fn unguarded(cell: &str) -> &str {
    match cell.strip_prefix('\'') {
        Some(text) if risky(text) => text,
        _ => cell,
    }
}

/// The rows of a search as CSV (#81): `iri`, `label`, then a column per key; a resource is its
/// IRI, several values are joined with ` | `, and a cell that a spreadsheet would run as a
/// formula gets a `'` before it, as the REST API's CSV does. With `distance`, the metres the
/// rows are sorted by come last.
fn csv_reply(class: &str, columns: &[Value], rows: &[Value], distance: bool) -> Reply {
    fn quote(text: &str) -> String {
        let text = if risky(text) {
            format!("'{text}")
        } else {
            text.to_owned()
        };
        if text.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", text.replace('"', "\"\""))
        } else {
            text
        }
    }
    let keys: Vec<&str> = columns.iter().filter_map(|c| c["key"].as_str()).collect();
    let mut out = String::new();
    let header: Vec<String> = ["iri", "label"]
        .into_iter()
        .chain(keys.iter().copied())
        .chain(distance.then_some("distance (m)"))
        .map(quote)
        .collect();
    out.push_str(&header.join(","));
    out.push_str("\r\n");
    for row in rows {
        let mut line = vec![
            quote(&csv_cell(&row["iri"])),
            quote(&csv_cell(&row["label"])),
        ];
        for k in &keys {
            line.push(quote(&csv_cell(&row["values"][*k])));
        }
        if distance {
            line.push(quote(&csv_cell(&row["distance"])));
        }
        out.push_str(&line.join(","));
        out.push_str("\r\n");
    }
    let mut reply = Reply::bytes(200, "text/csv; charset=utf-8", out.into_bytes());
    reply.headers.push((
        "Content-Disposition",
        format!(
            "attachment; filename=\"{}.csv\"",
            class.replace(['"', '\\', '/'], "_")
        ),
    ));
    reply
}

/// The datatype of the vectors that `/{ds}/search/similar` searches (#219).
const VECTOR: &str = "http://w3id.org/tripletrail/fn#vector";

/// `GET /{ds}/search/vectors` (#1354): the properties with vector values, each with a label and
/// how many such values a sample of each class holds, most first. What the Search page's
/// Meaning mode offers, from the dataset's own search: so the tools app, which asks for nothing
/// under `/$/`, has it too. From the profile of what the caller may read (`view`), with the
/// sample the admin UI asked for (1,000 per class).
pub(crate) fn vectors(
    state: &State,
    entry: &Entry,
    params: &crate::Params,
    view: &View,
) -> Result<Reply, HttpError> {
    let mut asked = crate::Params(vec![("sample".to_owned(), "1000".to_owned())]);
    if let Some(t) = params.get("timeout") {
        asked.0.push(("timeout".to_owned(), t.to_owned()));
    }
    let profile = crate::profile::compute(state, entry, &asked, view)?;
    let mut found: Vec<(String, Option<String>, u64)> = Vec::new();
    for class in &profile.classes {
        for p in &class.properties {
            let n: u64 = p
                .datatypes
                .iter()
                .filter(|(d, _)| d.as_str() == VECTOR)
                .map(|(_, n)| *n)
                .sum();
            if n == 0 {
                continue;
            }
            match found
                .iter_mut()
                .find(|(iri, ..)| iri == p.property.as_str())
            {
                Some(f) => {
                    f.2 += n;
                    if f.1.is_none() {
                        f.1.clone_from(&p.label);
                    }
                }
                None => found.push((p.property.as_str().to_owned(), p.label.clone(), n)),
            }
        }
    }
    found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    let properties: Vec<serde_json::Value> = found
        .into_iter()
        .map(|(iri, label, count)| {
            let mut v = serde_json::json!({ "property": iri, "count": count });
            if let Some(label) = label {
                v["label"] = serde_json::json!(label);
            }
            v
        })
        .collect();
    Ok(crate::json_reply(
        200,
        &serde_json::json!({ "properties": properties }),
    ))
}
