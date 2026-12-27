//! The map's feature list and its extent (#447, decision record 0005): `GET /{ds}/tiles/features`
//! lists the features that the filters of `/tiles/facets` keep, collection by collection and
//! a page at a time, with the box around all of them. RINF Atlas's results list and its
//! "zoom to results" read it.
//!
//! The kept features of a collection, with their boxes, are read once for a data version and
//! a set of filters and kept here, so the next page costs only its labels.

use super::{
    KEPT_INDEXED_WINDOW, LABEL_BATCH, MAX_FACET_COLLECTIONS, PARALLEL, SCOPE_WORDS, capped,
    facet_filter, labels_of, scope_filter,
};
use crate::View;
use crate::admin::Entry;
use crate::ogc::{Collection, DataVersion};
use crate::{HttpError, Params};
use geo::Rect;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tripletrail::oxigraph::model::{NamedNode, Term};

/// Features a page has without `limit`.
const DEFAULT_LIMIT: usize = 100;
/// Features a page has at most.
const MAX_LIMIT: usize = 500;
/// Kept features named in one query that tests the filters besides the box.
const NAMED_CHUNK: usize = 5_000;
/// Lists kept at most, and features in all of them: past either, they are let go.
const KEPT_LISTS: usize = 256;
const KEPT_ROWS: usize = 2_000_000;

/// The features a collection's filters keep, by IRI, each with its box in CRS84 when it has
/// a geometry, and the box around all of them.
struct Kept {
    rows: Vec<(Arc<str>, Option<[f64; 4]>)>,
    bbox: Option<[f64; 4]>,
    /// Read with the boxes of an older data version's index, after a write and until the map
    /// is warmed for it (#559): a feature found in a box by its old box, or not yet found.
    stale: bool,
    /// How well the label of each of `rows` matches the search (`q=`, part of the list's key),
    /// once a request asked for that order (#2197).
    matched: OnceLock<Vec<Matched>>,
}

/// How well a feature's label matches a search, best first (#2197).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Matched {
    Equal,
    Starts,
    AllWords,
    /// Not by its label: by another text, say.
    Other,
}

impl Matched {
    const ALL: [Self; 4] = [Self::Equal, Self::Starts, Self::AllWords, Self::Other];

    /// `label` against `words`, the search's words as the text index folds them. The last one
    /// is the start of a word, as in the search.
    fn of(label: &str, words: &[String]) -> Self {
        let has: Vec<String> = tripletrail::text::words(label).collect();
        if has == words {
            return Self::Equal;
        }
        let Some((last, rest)) = words.split_last() else {
            return Self::Other;
        };
        if has.len() >= words.len()
            && has[..rest.len()] == *rest
            && has[rest.len()].starts_with(last.as_str())
        {
            return Self::Starts;
        }
        if rest.iter().all(|w| has.contains(w)) && has.iter().any(|h| h.starts_with(last.as_str()))
        {
            return Self::AllWords;
        }
        Self::Other
    }
}

/// How well the features of `kept` match `words` by their labels: the best of a feature's
/// labels, in any language, each without what the collection's `tts:labelStrip` takes off.
fn matched(
    entry: &Entry,
    collection: &Collection,
    kept: &Kept,
    words: &[String],
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<Matched>, HttpError> {
    let deadline = timeout.map(|t| Instant::now() + t);
    let mut out = vec![Matched::Other; kept.rows.len()];
    for (batch, out) in kept
        .rows
        .chunks(LABEL_BATCH)
        .zip(out.chunks_mut(LABEL_BATCH))
    {
        let left = match deadline.map(|d| d.checked_duration_since(Instant::now())) {
            None => None,
            Some(Some(left)) if !left.is_zero() => Some(left),
            Some(_) => return Err(HttpError(503, crate::TIMED_OUT.to_owned())),
        };
        let names: String = batch
            .iter()
            .filter(|(iri, _)| NamedNode::new(iri.as_ref()).is_ok())
            .map(|(iri, _)| format!("<{iri}> "))
            .collect();
        crate::ogc::each_row(entry, &super::labels_query(&names), left, view, |row| {
            let (Some(Some(Term::NamedNode(f))), Some(Some(Term::Literal(l)))) =
                (row.first(), row.get(1))
            else {
                return;
            };
            // Sorted by IRI.
            if let Ok(i) = batch.binary_search_by(|(iri, _)| iri.as_ref().cmp(f.as_str())) {
                let label = crate::ogc::stripped(l.value(), collection.label_strip.as_ref());
                let found = Matched::of(&label, words);
                if (found as u8) < out[i] as u8 {
                    out[i] = found;
                }
            }
        })?;
    }
    Ok(out)
}

/// A collection's kept features, once read.
type Read = Result<Arc<Kept>, HttpError>;

/// A row of the page: its collection, its feature and the feature's box.
type Row<'a> = (&'a Collection, &'a Arc<str>, Option<[f64; 4]>);

/// Grants' fingerprint, data version, and the collection with its filters' signature: the
/// key of the facet counts.
type Key = (Option<u64>, DataVersion, String);

/// The feature lists kept of one dataset: a field of its [`crate::map_state::MapState`],
/// dropped with it (#584).
#[derive(Default)]
pub(crate) struct FeatureLists {
    kept: Mutex<HashMap<Key, Arc<Kept>>>,
}

impl FeatureLists {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Key, Arc<Kept>>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops the kept lists, under the dataset's memory quota (#583): read again on request.
    pub(crate) fn forget(&self) {
        self.lock().clear();
    }

    /// One of the lists kept, to see when it is freed, for the tests.
    #[cfg(test)]
    pub(crate) fn any(&self) -> Option<std::sync::Weak<dyn std::any::Any + Send + Sync>> {
        self.lock().values().next().map(|k| {
            let k: Arc<dyn std::any::Any + Send + Sync> = k.clone();
            Arc::downgrade(&k)
        })
    }

    /// Bytes the kept lists hold, roughly (#392).
    pub(crate) fn bytes(&self) -> usize {
        const ROW: usize = size_of::<(Arc<str>, Option<[f64; 4]>)>() + 16;
        self.lock()
            .iter()
            .map(|(k, kept)| {
                super::KEY_BYTES
                    + k.2.capacity()
                    + kept
                        .rows
                        .iter()
                        .map(|(iri, _)| ROW + iri.len())
                        .sum::<usize>()
                    + kept.matched.get().map_or(0, Vec::len)
            })
            .sum()
    }
}

/// The answer of `GET /{ds}/tiles/features`: the collections named by `collection=`
/// (repeated, in that order) under the filters of their facets, and `limit` (100 by default,
/// at most 500) features of them from `offset` on. With `sort=match`, those whose label matches
/// `q` best come first, over all the collections together (#2197). `now` is the data version as it is, which
/// `version` (that the collections were made for) is not yet after a write.
#[allow(clippy::too_many_arguments)]
pub(super) fn list(
    entry: &Entry,
    collections: &[Collection],
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<DataVersion>,
    now: Option<DataVersion>,
    lang: &str,
) -> Result<serde_json::Value, HttpError> {
    use serde_json::json;
    let mut chosen: Vec<&Collection> = Vec::new();
    for (k, id) in &params.0 {
        if k != "collection" {
            continue;
        }
        let c = collections
            .iter()
            .find(|c| c.id == *id)
            .ok_or_else(|| HttpError(404, format!("No collection {id}")))?;
        if !chosen.iter().any(|x| x.id == c.id) {
            chosen.push(c);
        }
    }
    if chosen.is_empty() {
        return Err(HttpError::bad_request(
            "Name the collections: collection=ID, repeated",
        ));
    }
    if chosen.len() > MAX_FACET_COLLECTIONS {
        return Err(HttpError::bad_request(format!(
            "More than {MAX_FACET_COLLECTIONS} collections"
        )));
    }
    let number = |name: &str, default: usize| -> Result<usize, HttpError> {
        match params.get(name) {
            None | Some("") => Ok(default),
            Some(v) => v.parse::<usize>().map_err(|_| {
                HttpError::bad_request(format!("{name} must be a whole number, not {v}"))
            }),
        }
    };
    let limit = number("limit", DEFAULT_LIMIT)?;
    if limit > MAX_LIMIT {
        return Err(HttpError::bad_request(format!(
            "limit is at most {MAX_LIMIT}"
        )));
    }
    let offset = number("offset", 0)?;

    // `sort` was a facet's filter before it was an order: any value but `match` still is one,
    // of a collection that has such a facet.
    let mut unsorted = None;
    let by_match = match params.get("sort") {
        None | Some("") => false,
        Some("match") => {
            let rest = params.0.iter().filter(|(k, _)| k != "sort").cloned();
            unsorted = Some(Params(rest.collect()));
            true
        }
        Some(_)
            if chosen
                .iter()
                .any(|c| c.facets.iter().any(|f| f.key == "sort")) =>
        {
            false
        }
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "sort is match, the features whose label matches q best first, not {other}"
            )));
        }
    };
    let params = unsorted.as_ref().unwrap_or(params);
    // As many words as the search takes; without any, the usual order.
    let words: Vec<String> = tripletrail::text::words(params.get("q").unwrap_or_default())
        .take(SCOPE_WORDS)
        .collect();
    let by_match = by_match && !words.is_empty();

    // One deadline for the whole request, and the collections on as many threads as facets.
    let deadline = timeout.map(|t| Instant::now() + t);
    let left = || -> Result<Option<Duration>, HttpError> {
        match deadline {
            Some(d) => match d.checked_duration_since(Instant::now()) {
                Some(left) if !left.is_zero() => Ok(Some(left)),
                _ => Err(HttpError(503, crate::TIMED_OUT.to_owned())),
            },
            None => Ok(None),
        }
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Read>>> = chosen.iter().map(|_| Mutex::new(None)).collect();
    // The request's query memory, shared by the collections read at once (#771).
    let view = &view.share(chosen.len().clamp(1, PARALLEL));
    std::thread::scope(|scope| {
        for _ in 0..chosen.len().clamp(1, PARALLEL) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(c) = chosen.get(i) else {
                        break;
                    };
                    let result = left().and_then(|left| {
                        kept(entry, c, collections, params, left, view, version, now)
                    });
                    let result = result.and_then(|kept| {
                        if by_match && kept.matched.get().is_none() {
                            let found = matched(entry, c, &kept, &words, left()?, view)?;
                            // Another request may have been first, with the same.
                            let _ = kept.matched.set(found);
                        }
                        Ok(kept)
                    });
                    let failed = result.is_err();
                    *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                    if failed {
                        next.store(chosen.len(), std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                }
            });
        }
    });
    let mut each = Vec::with_capacity(chosen.len());
    for slot in slots {
        match slot.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(result) => each.push(result?),
            None => return Err(HttpError(503, crate::TIMED_OUT.to_owned())),
        }
    }

    let total: usize = each.iter().map(|k| k.rows.len()).sum();
    let bbox = each.iter().filter_map(|k| k.bbox).reduce(union);
    // The page: a slice of the collections' lists one after the other, or of those of each
    // way to match in turn.
    let ways: &[Option<Matched>] = if by_match {
        &Matched::ALL.map(Some)
    } else {
        &[None]
    };
    let page: Vec<Row> = ways
        .iter()
        .flat_map(|way| {
            chosen
                .iter()
                .zip(&each)
                .map(move |(c, kept)| (way, c, kept))
        })
        .flat_map(|(way, c, kept)| {
            let matched = kept.matched.get().map(Vec::as_slice).unwrap_or_default();
            kept.rows
                .iter()
                .enumerate()
                .filter(move |(i, _)| way.is_none_or(|way| matched.get(*i) == Some(&way)))
                .map(move |(_, (iri, b))| (*c, iri, *b))
        })
        .skip(offset)
        .take(limit)
        .collect();
    // Labels of the page's features only, with each collection's `tts:labelStrip`.
    let mut labels: HashMap<&str, HashMap<String, String>> = HashMap::new();
    for c in &chosen {
        let iris: Vec<String> = page
            .iter()
            .filter(|(of, _, _)| of.id == c.id)
            .map(|(_, iri, _)| iri.to_string())
            .collect();
        if !iris.is_empty() {
            let found = labels_of(
                entry,
                iris,
                lang,
                c.label_strip.as_ref(),
                left()?,
                view,
                version,
            )?;
            labels.insert(c.id.as_str(), found);
        }
    }
    let features: Vec<serde_json::Value> = page
        .iter()
        .map(|(c, iri, b)| {
            let centre = b.map(|b| ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0));
            json!({
                "iri": iri.as_ref(),
                "collection": c.id,
                "class": c.class.as_str(),
                "label": labels.get(c.id.as_str()).and_then(|l| l.get(iri.as_ref())),
                "lon": centre.map(|c| c.0),
                "lat": centre.map(|c| c.1),
            })
        })
        .collect();
    let mut answer = json!({
        "total": total,
        "bbox": bbox,
        "limit": limit,
        "offset": offset,
        "features": features,
    });
    if each.iter().any(|k| k.stale) {
        answer["stale"] = true.into();
    }
    Ok(answer)
}

/// The box around two boxes.
fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn corners(r: Rect<f64>) -> [f64; 4] {
    [r.min().x, r.min().y, r.max().x, r.max().y]
}

/// The features a box keeps and the filters still to test on them, when the facet index does
/// not hold all their values (#1624).
struct Rest {
    met: Vec<u32>,
    /// The filters' SPARQL over `?f`, without the parts tested already.
    sparql: String,
    /// Whether it holds a search or an area that each query would find again as a whole.
    joins: bool,
}

/// Reads the features of a query's first column within a time limit.
type ReadWithin<'a> =
    dyn Fn(&str, Option<Duration>, &mut Vec<Arc<str>>) -> Result<(), HttpError> + 'a;

impl Rest {
    /// Of the features `met`, those that the area and the search of `scope` keep too, when
    /// `index` can tell: it does so for the data `version` it was made for only (None: not
    /// that data). `sparql` is every filter but the box.
    #[allow(clippy::too_many_arguments)]
    fn of(
        entry: &Entry,
        scope: &super::Scope,
        index: &crate::facet_index::Index,
        mut met: Vec<u32>,
        mut sparql: String,
        view: &View,
        version: Option<DataVersion>,
        timeout: Option<Duration>,
    ) -> Result<Self, HttpError> {
        let mut joins = scope.other_layer;
        if let Some((test, part)) = &scope.area {
            let deadline = timeout.map(|t| Instant::now() + t);
            let related = match version {
                Some(_) => index.related(test, deadline)?,
                None => None,
            };
            match related {
                Some(related) => {
                    met.retain(|i| related.binary_search(i).is_ok());
                    sparql = sparql.replacen(part.as_str(), "", 1);
                }
                None => joins = true,
            }
        }
        if let Some((search, part)) = &scope.search {
            let found = match version {
                Some(v) => super::matches::shared(entry, view, v, search, timeout)?,
                None => None,
            };
            match found {
                Some(found) => {
                    met.retain(|&i| found.contains(index.iri(i)));
                    sparql = sparql.replacen(part.as_str(), "", 1);
                }
                None => joins = true,
            }
        }
        Ok(Self { met, sparql, joins })
    }

    /// Reads the features that pass into `iris`, named [`NAMED_CHUNK`] at a time, however many
    /// the box holds: one query that tests the box again on every feature took 5 s for RINF's
    /// running tracks, once its candidates passed the query memory (#1624). False when one
    /// query of every filter is better: each chunk would find a whole search or area again.
    fn read(
        self,
        index: &crate::facet_index::Index,
        members: &str,
        timeout: Option<Duration>,
        read: &ReadWithin<'_>,
        iris: &mut Vec<Arc<str>>,
    ) -> Result<bool, HttpError> {
        if self.sparql.trim().is_empty() {
            iris.extend(self.met.iter().map(|&i| Arc::clone(index.iri(i))));
            return Ok(true);
        }
        if self.joins && self.met.len() > KEPT_INDEXED_WINDOW {
            return Ok(false);
        }
        // The time limit is that of all the chunks together.
        let deadline = timeout.map(|t| Instant::now() + t);
        for chunk in self.met.chunks(NAMED_CHUNK) {
            let left = match deadline.map(|d| d.checked_duration_since(Instant::now())) {
                None => None,
                Some(Some(left)) if !left.is_zero() => Some(left),
                Some(_) => return Err(HttpError(503, crate::TIMED_OUT.to_owned())),
            };
            let names: Vec<String> = chunk.iter().map(|&i| index.name(i)).collect();
            read(
                &format!(
                    "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} {members}{} }}",
                    names.join(" "),
                    self.sparql
                ),
                left,
                iris,
            )?;
        }
        Ok(true)
    }
}

/// The features of `collection` that the filters of `params` keep, as its facets count them,
/// with those without a geometry (unless a filter on the geometry leaves them out), sorted by
/// IRI. Kept for the data version when there is one.
///
/// After a write (`now`, with no `version` yet), until the warm-up made the facet index again,
/// the boxes come from the index made for `now` already or from that of the version before,
/// and only the features it lacks have their geometries read (#559): reading every feature's
/// geometry took 16.7 s for RINF's running tracks. Such a list is marked stale and not kept.
#[allow(clippy::too_many_arguments)]
fn kept(
    entry: &Entry,
    collection: &Collection,
    layers: &[Collection],
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    version: Option<DataVersion>,
    now: Option<DataVersion>,
) -> Result<Arc<Kept>, HttpError> {
    let scope = scope_filter(entry, view, collection, layers, None, params, true, timeout)?;
    let all = facet_filter(collection, params, true, None, &scope)?;
    let key = version.map(|v| {
        (
            view.fingerprint(),
            v,
            format!("{}\n{}", collection.id, all.signature),
        )
    });
    if let Some(key) = &key
        && let Some(kept) = entry.map.features.lock().get(key)
    {
        return Ok(Arc::clone(kept));
    }
    // The collection's features (#448: without those of more specific collections, when its
    // set says so), as every query of the map reads them.
    let members = collection.members("?f");
    let filtered = capped(timeout, all.computed);
    // The boxes the warm-up read into the collection's facet index (#483), when it read them.
    let mut stale = false;
    let index = version
        .and_then(|v| crate::facet_index::of(entry, view, v, &collection.id))
        .filter(|i| i.has_boxes())
        .or_else(|| {
            let now = now?;
            let (index, older) = crate::facet_index::of(entry, view, now, &collection.id)
                .map(|i| (i, false))
                .or_else(|| {
                    crate::facet_index::before(entry, view, now, &collection.id)
                        .map(|(_, i)| (i, true))
                })?;
            index.has_boxes().then(|| {
                stale = older;
                index
            })
        });
    let read_within = |query: &str, within: Option<Duration>, iris: &mut Vec<Arc<str>>| {
        crate::ogc::each_row(entry, query, within, view, |row| {
            if let Some(Some(Term::NamedNode(f))) = row.first() {
                iris.push(f.as_str().into());
            }
        })
    };
    let read_iris = |query: &str, iris: &mut Vec<Arc<str>>| read_within(query, filtered, iris);
    let mut iris: Vec<Arc<str>> = Vec::new();
    // A text filter's features, found once for the data as it is and shared with the tiles
    // and facets (#935), tested with the other filters in the index of this version: those
    // with a geometry (or in the box), and those without one, named, tested with a query
    // that does not search again.
    let searched = match (&index, all.search.as_ref(), &scope.search, version) {
        (Some(index), Some(search), Some((_, part)), Some(v))
            if !stale && all.answered_by(index) =>
        {
            let undrawn = match &scope.window {
                Some(_) => Some(Vec::new()),
                None => super::lock(&entry.map.tiles.undrawn)
                    .get(&(entry.id, view.fingerprint(), v, collection.id.clone()))
                    .and_then(|kept| kept.as_ref().clone()),
            };
            let base = match &scope.window {
                Some((window, _)) => index.in_window(window),
                None => Some(index.located_positions()),
            };
            match (undrawn, base) {
                (Some(undrawn), Some(base)) => {
                    super::matches::shared(entry, view, v, search, timeout)?
                        .map(|found| (found, undrawn, base, part))
                }
                _ => None,
            }
        }
        _ => None,
    };
    let searched = match (&index, searched) {
        (Some(index), Some((found, undrawn, base, part))) => {
            match super::kept_in_index(index, &base, Some(&found), &all) {
                Some(kept) => {
                    iris.extend(kept.iter().map(|&i| Arc::clone(index.iri(i))));
                    let named: Vec<&String> = undrawn
                        .iter()
                        .filter(|n| found.contains(n.trim_start_matches('<').trim_end_matches('>')))
                        .collect();
                    let rest = all.sparql.replacen(part.as_str(), "", 1);
                    for chunk in named.chunks(NAMED_CHUNK) {
                        let names: Vec<&str> = chunk.iter().map(|n| n.as_str()).collect();
                        read_iris(
                            &format!(
                                "SELECT DISTINCT ?f WHERE {{ VALUES ?f {{ {} }} {members}{rest} }}",
                                names.join(" ")
                            ),
                            &mut iris,
                        )?;
                    }
                    true
                }
                None => false,
            }
        }
        _ => false,
    };
    // A box's features found from their boxes in the index, as the facets find them, and the
    // other filters tested on those only.
    let windowed = searched
        || match (&index, &scope.window) {
            (Some(index), Some((window, part))) => match index.in_window(window) {
                Some(met) if all.sparql.len() == part.len() || met.is_empty() => {
                    iris.extend(met.iter().map(|&i| Arc::clone(index.iri(i))));
                    true
                }
                Some(met) => {
                    // Filters the index holds the values of are tested there, however many
                    // features the box holds, as the facets test them (#1544): past
                    // [`KEPT_INDEXED_WINDOW`] one query tested the box again on every feature,
                    // and took seconds once its candidates passed the query memory (#1619).
                    // Not on a stale index: the filters are tested on the data as it is now.
                    let tested = if stale || all.search.is_some() {
                        None
                    } else {
                        super::kept_in_index(index, &met, None, &all)
                    };
                    if let Some(kept) = tested {
                        iris.extend(kept.iter().map(|&i| Arc::clone(index.iri(i))));
                        true
                    } else {
                        let rest = all.sparql.replacen(part.as_str(), "", 1);
                        let left = Rest::of(
                            entry,
                            &scope,
                            index,
                            met,
                            rest,
                            view,
                            version.filter(|_| !stale),
                            filtered,
                        )?;
                        left.read(index, &members, filtered, &read_within, &mut iris)?
                    }
                }
                None => false,
            },
            _ => false,
        };
    if !windowed {
        read_iris(
            &format!("SELECT DISTINCT ?f WHERE {{ {members}{} }}", all.sparql),
            &mut iris,
        )?;
    }
    iris.sort_unstable();
    iris.dedup();
    // Each feature's box: from the index, or else from its geometries, in CRS84.
    let read_boxes = |pattern: &str, boxes: &mut HashMap<Arc<str>, [f64; 4]>| {
        crate::ogc::each_row(
            entry,
            &format!(
                "SELECT ?f ?w WHERE {{ {pattern} {} }}",
                collection.geometry.pattern("?f", "?w")
            ),
            filtered,
            view,
            |row| {
                let (Some(Some(Term::NamedNode(f))), Some(Some(w))) = (row.first(), row.get(1))
                else {
                    return;
                };
                let Some(r) = crate::lon_lat::lon_lat_box(&entry.engine, w) else {
                    return;
                };
                boxes
                    .entry(f.as_str().into())
                    .and_modify(|b| *b = union(*b, r))
                    .or_insert(r);
            },
        )
    };
    let mut boxes: HashMap<Arc<str>, [f64; 4]> = HashMap::new();
    let rows: Vec<(Arc<str>, Option<[f64; 4]>)> = match &index {
        // An index of this data version holds every feature: one without a box has none.
        Some(index) if !stale => iris
            .into_iter()
            .map(|iri| {
                let b = index.box_of(&iri).map(corners);
                (iri, b)
            })
            .collect(),
        // One of the version before: the features added since are read.
        Some(index) => {
            let added: Vec<String> = iris
                .iter()
                .filter(|iri| !index.holds(iri))
                .map(|iri| format!("<{iri}>"))
                .collect();
            for chunk in added.chunks(NAMED_CHUNK) {
                read_boxes(&format!("VALUES ?f {{ {} }}", chunk.join(" ")), &mut boxes)?;
            }
            iris.into_iter()
                .map(|iri| {
                    let b = if index.holds(&iri) {
                        index.box_of(&iri).map(corners)
                    } else {
                        boxes.get(&iri).copied()
                    };
                    (iri, b)
                })
                .collect()
        }
        None => {
            if !iris.is_empty() {
                read_boxes(&format!("{members}{}", all.sparql), &mut boxes)?;
            }
            iris.into_iter()
                .map(|iri| {
                    let b = boxes.get(&iri).copied();
                    (iri, b)
                })
                .collect()
        }
    };
    let bbox = rows.iter().filter_map(|(_, b)| *b).reduce(union);
    let kept = Arc::new(Kept {
        rows,
        bbox,
        stale,
        matched: OnceLock::new(),
    });
    // A list longer than all the lists may hold together is read again for each page.
    if let Some(key) = key.filter(|_| kept.rows.len() <= KEPT_ROWS && !stale) {
        let mut lists = entry.map.features.lock();
        // Older data versions are listed no more.
        lists.retain(|k, _| k.1 == key.1);
        let rows: usize = lists.values().map(|k| k.rows.len()).sum();
        if lists.len() >= KEPT_LISTS || rows + kept.rows.len() > KEPT_ROWS {
            lists.clear();
        }
        lists.insert(key, Arc::clone(&kept));
    }
    Ok(kept)
}
