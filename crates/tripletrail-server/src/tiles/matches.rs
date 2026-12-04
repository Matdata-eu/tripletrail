//! The features a map text filter (`q=`) finds, found once for a view, a data version and a
//! search, and shared by the tiles, `/tiles/features` and `/tiles/facets` that filter by it
//! (#935): a screen of tiles with `q=` over RINF's 31 collections ran the same search dozens of
//! times, once per tile and once per collection.
//!
//! The matches are kept within a budget of their own, in the dataset's map caches: a search
//! that finds more than it is answered the way it was before, each request finding its own.
//! A request that asks for a search another one is finding waits for that one.

use crate::View;
use crate::admin::Entry;
use crate::ogc::DataVersion;
use crate::{HttpError, TIMED_OUT};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tripletrail::oxigraph::model::Term;

/// What the kept matches of a dataset hold at most: as the kept tiles ([`super::CACHE_BYTES`]),
/// or a quarter of the facet indexes' budget when that is less.
const MATCHES_BYTES: usize = 256 << 20;
/// Searches kept at most.
const KEPT: usize = 64;
/// How often a request that waits for another one's search sees whether it was stopped.
const WAIT_STEP: Duration = Duration::from_millis(100);
/// A key's bytes besides its search, roughly.
const KEY_BYTES: usize = 64;

/// The features a search finds, by IRI.
pub(crate) type Matches = HashSet<Arc<str>>;

/// A map text filter (`q=`, [`super::Scope::search`]): the pattern over `?f` that finds the
/// features with every word, and each word (as searched, the last with `*`) with its own
/// pattern, which finds the features with that word.
#[derive(Clone, Debug, Default)]
pub(crate) struct Search {
    pub(crate) pattern: String,
    pub(crate) words: Vec<(String, String)>,
}

/// Features a word is tested among by name, at most: past them, its pattern is read whole.
const NAMED_MAX: usize = 50_000;
/// Features named in one query.
const NAMED_CHUNK: usize = 2_000;

/// The bytes a found feature holds in a [`Matches`], roughly: its name, its `Arc` and its slot.
fn row_bytes(iri: &str) -> usize {
    iri.len() + 16 + 2 * size_of::<Arc<str>>()
}

/// The features `search` finds, as its pattern finds them, one word at a time, rarest first
/// (#939): the features with the word fewest texts hold, then those of them with the next
/// word, tested by name. Its pattern in one query joined every feature of each word: a
/// search for `272000-1` held every feature with a `1` on RINF (125,000) and took minutes.
/// `grow` is told the bytes of each feature found (those of the first word: the others keep
/// fewer), and may end the search with its error.
pub(crate) fn find(
    entry: &Entry,
    view: &View,
    search: &Search,
    timeout: Option<Duration>,
    grow: &mut dyn FnMut(usize) -> Result<(), HttpError>,
) -> Result<Matches, HttpError> {
    let deadline = timeout.map(|t| Instant::now() + t);
    let left = || match deadline {
        Some(d) => match d.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => Ok(Some(left)),
            _ => Err(HttpError(503, TIMED_OUT.to_owned())),
        },
        None => Ok(None),
    };
    let mut found = Matches::new();
    let read = |pattern: &str, each: &mut dyn FnMut(&str) -> Result<(), HttpError>| {
        crate::ogc::try_each_row(
            entry,
            &format!("SELECT DISTINCT ?f WHERE {{ {pattern} }}"),
            left()?,
            view,
            |row| match row.first() {
                Some(Some(Term::NamedNode(f))) => each(f.as_str()),
                _ => Ok(()),
            },
        )
    };
    if search.words.len() < 2 {
        read(&search.pattern, &mut |f| {
            grow(row_bytes(f))?;
            found.insert(f.into());
            Ok(())
        })?;
        return Ok(found);
    }
    // The texts each word is in, as the text index counts them: a word too common for the
    // query memory to count is tested last.
    let mut order: Vec<(u64, usize)> = Vec::with_capacity(search.words.len());
    for (i, (word, _)) in search.words.iter().enumerate() {
        let counted = crate::ogc::run(
            entry,
            &format!(
                "SELECT (COUNT(*) AS ?n) WHERE {{ ?f <{}> \"{word}\" }}",
                super::SEARCH
            ),
            left()?,
            view,
        );
        let n = match counted {
            Ok(rows) => match rows.first().and_then(|r| r.first()) {
                Some(Some(Term::Literal(l))) => l.value().parse().unwrap_or(u64::MAX),
                _ => 0,
            },
            Err(e) if e.0 == 400 => u64::MAX,
            Err(e) => return Err(e),
        };
        order.push((n, i));
    }
    order.sort_unstable();
    let pattern = |at: usize| search.words[order[at].1].1.as_str();
    read(pattern(0), &mut |f| {
        grow(row_bytes(f))?;
        found.insert(f.into());
        Ok(())
    })?;
    for at in 1..order.len() {
        if found.is_empty() {
            break;
        }
        let mut kept = Matches::new();
        if found.len() <= NAMED_MAX {
            let mut names: Vec<&Arc<str>> = found.iter().collect();
            names.sort_unstable();
            for chunk in names.chunks(NAMED_CHUNK) {
                let named: Vec<String> = chunk.iter().map(|f| format!("<{f}>")).collect();
                read(
                    &format!("VALUES ?f {{ {} }} {}", named.join(" "), pattern(at)),
                    &mut |f| {
                        if let Some(f) = found.get(f) {
                            kept.insert(Arc::clone(f));
                        }
                        Ok(())
                    },
                )?;
            }
        } else {
            read(pattern(at), &mut |f| {
                if let Some(f) = found.get(f) {
                    kept.insert(Arc::clone(f));
                }
                Ok(())
            })?;
        }
        found = kept;
    }
    Ok(found)
}

/// The view's fingerprint (`None`: every graph, no row rules), the data version and the search
/// pattern: a limited caller's matches are never another view's.
type Key = (Option<u64>, DataVersion, String);

/// The outcome of a search: its matches, or `None` when they are more than may be kept.
type Outcome = Result<Option<Arc<Matches>>, HttpError>;

/// A search being made, which other requests for it wait for.
#[derive(Default)]
struct Finding {
    done: Mutex<Option<Outcome>>,
    ready: Condvar,
}

/// The kept matches of one dataset: a field of its [`crate::map_state::MapState`].
#[derive(Default)]
pub(crate) struct SearchMatches {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The matches, their bytes and when they were last asked for.
    kept: HashMap<Key, (Arc<Matches>, usize, u64)>,
    /// The searches being made.
    finding: HashMap<Key, Arc<Finding>>,
    /// Bytes of `kept`, and those the searches being made hold now.
    bytes: usize,
    tick: u64,
}

impl Inner {
    /// Lets the least recently asked matches go until `more` bytes fit in `limit`: whether
    /// they do.
    fn make_room(&mut self, more: usize, limit: usize) -> bool {
        while self.bytes + more > limit {
            if !self.let_oldest_go() {
                return false;
            }
        }
        true
    }

    /// Lets the least recently asked matches go: whether there were any.
    fn let_oldest_go(&mut self) -> bool {
        let Some(oldest) = self
            .kept
            .iter()
            .min_by_key(|(_, (_, _, t))| *t)
            .map(|(k, _)| k.clone())
        else {
            return false;
        };
        if let Some((_, b, _)) = self.kept.remove(&oldest) {
            self.bytes -= b;
        }
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl SearchMatches {
    /// Bytes the kept matches and the searches being made hold, roughly.
    pub(crate) fn bytes(&self) -> usize {
        lock(&self.inner).bytes
    }

    /// Drops the kept matches, under the dataset's memory quota (#583): found again on request.
    pub(crate) fn forget(&self) {
        let mut inner = lock(&self.inner);
        let kept: usize = inner.kept.values().map(|(_, b, _)| b).sum();
        inner.kept.clear();
        inner.bytes -= kept;
    }

    /// Drops the matches of data versions other than `now`, which no request asks for again.
    pub(crate) fn forget_older(&self, now: DataVersion) {
        let mut inner = lock(&self.inner);
        let going: Vec<Key> = inner
            .kept
            .keys()
            .filter(|k| super::older(k.1, now))
            .cloned()
            .collect();
        for key in going {
            if let Some((_, b, _)) = inner.kept.remove(&key) {
                inner.bytes -= b;
            }
        }
    }

    /// Searches kept, for the tests.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        lock(&self.inner).kept.len()
    }
}

/// What the kept matches of `entry` may hold: [`MATCHES_BYTES`], or a quarter of its facet
/// indexes' budget when that is less.
fn limit(entry: &Entry) -> usize {
    match entry.map.facets.budget() {
        0 => MATCHES_BYTES,
        b => MATCHES_BYTES.min((b / 4).max(1)),
    }
}

/// The features `pattern` (over `?f`, [`super::Scope::search`]) finds in the data of `version`
/// as `view` reads it, found once and shared (#935): from the kept matches, by waiting for a
/// request that finds them now, or by finding them, within the kept matches' budget. `None`
/// when they are more than that budget: the caller then finds them its own way.
pub(crate) fn shared(
    entry: &Entry,
    view: &View,
    version: DataVersion,
    search: &Search,
    timeout: Option<Duration>,
) -> Outcome {
    let pattern = search.pattern.as_str();
    let key: Key = (view.fingerprint(), version, pattern.to_owned());
    let cache = &entry.map.matches;
    let finding = {
        let mut inner = lock(&cache.inner);
        inner.tick += 1;
        let tick = inner.tick;
        if let Some((found, _, asked)) = inner.kept.get_mut(&key) {
            *asked = tick;
            return Ok(Some(Arc::clone(found)));
        }
        match inner.finding.get(&key) {
            Some(finding) => Err(Arc::clone(finding)),
            None => {
                let finding = Arc::new(Finding::default());
                inner.finding.insert(key.clone(), Arc::clone(&finding));
                Ok(finding)
            }
        }
    };
    let finding = match finding {
        Ok(mine) => mine,
        // Another request finds them: its matches, within this one's time. When it failed
        // (its client went away, its time ran out, #878), this one finds its own: its error
        // is not this request's.
        Err(theirs) => {
            let deadline = timeout.map(|t| Instant::now() + t);
            let mut done = lock(&theirs.done);
            loop {
                match done.as_ref() {
                    Some(Ok(found)) => return Ok(found.clone()),
                    Some(Err(_)) => return Ok(None),
                    None => {}
                }
                // This request's own stop, every so often.
                view.check()?;
                let mut wait = WAIT_STEP;
                if let Some(d) = deadline {
                    match d.checked_duration_since(Instant::now()) {
                        Some(left) if !left.is_zero() => wait = wait.min(left),
                        _ => return Err(HttpError(503, TIMED_OUT.to_owned())),
                    }
                }
                done = theirs
                    .ready
                    .wait_timeout(done, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
    };
    // This request finds them; the others wait for its outcome, also when it panics.
    struct Done<'a> {
        cache: &'a SearchMatches,
        key: &'a Key,
        finding: Arc<Finding>,
        held: usize,
        outcome: Option<Outcome>,
    }
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            let outcome = self
                .outcome
                .take()
                .unwrap_or_else(|| Err(HttpError(500, "The search failed".to_owned())));
            {
                let mut inner = lock(&self.cache.inner);
                inner.bytes -= self.held;
                inner.finding.remove(self.key);
                if let Ok(Some(found)) = &outcome {
                    // Kept for later requests when it still fits.
                    let tick = inner.tick;
                    if inner.kept.len() >= KEPT {
                        inner.let_oldest_go();
                    }
                    inner.bytes += self.held;
                    inner
                        .kept
                        .insert(self.key.clone(), (Arc::clone(found), self.held, tick));
                }
            }
            *lock(&self.finding.done) = Some(outcome);
            self.finding.ready.notify_all();
        }
    }
    let mut done = Done {
        cache,
        key: &key,
        finding,
        held: 0,
        outcome: None,
    };
    let limit = limit(entry);
    let mut over = false;
    // Taken from the budget a megabyte at a time.
    let step = (limit / 16).clamp(1, 1 << 20);
    let mut pending = KEY_BYTES + pattern.len();
    let result = find(entry, view, search, timeout, &mut |bytes| {
        pending += bytes;
        if pending >= step {
            let mut inner = lock(&cache.inner);
            if !inner.make_room(pending, limit) {
                over = true;
                // Ends the search: more than may be kept.
                return Err(HttpError(507, String::new()));
            }
            inner.bytes += pending;
            done.held += pending;
            pending = 0;
        }
        Ok(())
    });
    done.outcome = Some(match result {
        Err(_) if over => Ok(None),
        Err(e) => Err(e),
        Ok(mut found) => {
            let mut inner = lock(&cache.inner);
            if inner.make_room(pending, limit) {
                inner.bytes += pending;
                done.held += pending;
                found.shrink_to_fit();
                Ok(Some(Arc::new(found)))
            } else {
                Ok(None)
            }
        }
    });
    let outcome = done.outcome.as_ref().map(|o| match o {
        Ok(found) => Ok(found.clone()),
        Err(e) => Err(HttpError(e.0, e.1.clone())),
    });
    drop(done);
    outcome.unwrap_or_else(|| Err(HttpError(500, "The search failed".to_owned())))
}

#[cfg(test)]
mod tests {
    use super::{View, shared};
    use crate::admin::{Entry, Mode};
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use tripletrail::oxigraph::io::RdfFormat;

    const SEARCH: &str = "?f <http://w3id.org/tripletrail/fn#search> \"line*\" .";

    fn entry(n: usize) -> Arc<Entry> {
        let engine = tripletrail::Engine::new_tripletrail();
        let mut ttl = String::new();
        for i in 0..n {
            ttl += &format!(
                "<http://example.com/t{i}> <http://www.w3.org/2000/01/rdf-schema#label> \"Line {i}\" .\n"
            );
        }
        ttl += "<http://example.com/x> <http://www.w3.org/2000/01/rdf-schema#label> \"Other\" .\n";
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        Arc::new(Entry::new("m".to_owned(), engine, None, Mode::ReadWrite))
    }

    /// A search of one word.
    fn one(pattern: &str) -> super::Search {
        super::Search {
            pattern: pattern.to_owned(),
            words: Vec::new(),
        }
    }

    fn queries(entry: &Entry) -> u64 {
        entry.stats.own_queries.load(Ordering::Relaxed)
    }

    /// A search is found once for a view and a data version, kept within its budget, and
    /// found again for another version, another view or after the kept matches were dropped.
    #[test]
    fn a_search_is_found_once_and_kept_for_its_view_and_version() {
        let entry = entry(10);
        let view = View::default();
        let first = shared(&entry, &view, (1, None), &one(SEARCH), None)
            .unwrap()
            .expect("kept");
        assert_eq!(first.len(), 10);
        assert!(!first.contains("http://example.com/x"));
        assert!(entry.map.matches.bytes() > 0);
        let ran = queries(&entry);
        let again = shared(&entry, &view, (1, None), &one(SEARCH), None)
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&first, &again), "the kept matches");
        assert_eq!(queries(&entry), ran, "no second search");
        // Another data version: found again; the older one goes once that one is warmed.
        shared(&entry, &view, (2, None), &one(SEARCH), None).unwrap();
        assert_eq!(queries(&entry), ran + 1);
        assert_eq!(entry.map.matches.len(), 2);
        entry.map.on_new_version((2, None));
        assert_eq!(entry.map.matches.len(), 1);
        // A limited view never takes the default view's matches.
        let limited = View {
            graphs: Some(tripletrail::ReadableGraphs {
                default_graph: false,
                named: Vec::new(),
            }),
            ..View::default()
        };
        let hidden = shared(&entry, &limited, (2, None), &one(SEARCH), None)
            .unwrap()
            .unwrap();
        assert!(hidden.is_empty(), "the default graph is not readable");
        assert_eq!(queries(&entry), ran + 2);
        // Under memory pressure they go with the map's other caches.
        entry.map.shrink(0);
        assert_eq!((entry.map.matches.len(), entry.map.matches.bytes()), (0, 0));
    }

    /// Matches past the budget are not kept, nor counted after the search: the caller finds
    /// its own.
    #[test]
    fn matches_past_the_budget_are_not_kept() {
        let entry = entry(2000);
        crate::facet_index::set_budget(&entry, Some(4 * 1024));
        let view = View::default();
        assert!(
            shared(&entry, &view, (1, None), &one(SEARCH), None)
                .unwrap()
                .is_none()
        );
        assert_eq!((entry.map.matches.len(), entry.map.matches.bytes()), (0, 0));
        // A small one fits.
        let few = "?f <http://w3id.org/tripletrail/fn#search> \"1999\" .";
        let found = shared(&entry, &view, (1, None), &one(few), None).unwrap();
        assert_eq!(found.map(|f| f.len()), Some(1));
    }

    /// Requests for the same search at once wait for one of them to find it.
    #[test]
    fn requests_at_once_wait_for_one_search() {
        let entry = entry(5000);
        let view = View::default();
        let ran = queries(&entry);
        let found: Vec<_> = std::thread::scope(|s| {
            let each: Vec<_> = (0..8)
                .map(|_| s.spawn(|| shared(&entry, &view, (1, None), &one(SEARCH), None).unwrap()))
                .collect();
            each.into_iter()
                .map(|h| h.join().unwrap().unwrap())
                .collect()
        });
        assert_eq!(queries(&entry), ran + 1, "one search");
        assert!(found.iter().all(|f| Arc::ptr_eq(f, &found[0])));
        assert_eq!(found[0].len(), 5000);
    }

    /// A request that waits for another one's search, which failed (its client went away or
    /// its time ran out, #878), is not answered that error: the caller finds its own.
    #[test]
    fn a_failed_search_is_not_the_waiting_request_s_error() {
        let entry = entry(10);
        let view = View::default();
        let key = (None, (1, None), SEARCH.to_owned());
        let failed = Arc::new(super::Finding::default());
        *super::lock(&failed.done) = Some(Err(crate::HttpError(503, "stopped".to_owned())));
        super::lock(&entry.map.matches.inner)
            .finding
            .insert(key.clone(), Arc::clone(&failed));
        assert!(
            shared(&entry, &view, (1, None), &one(SEARCH), None)
                .unwrap()
                .is_none()
        );
        // Once it is no longer found, the next request finds and keeps it.
        super::lock(&entry.map.matches.inner).finding.remove(&key);
        let found = shared(&entry, &view, (1, None), &one(SEARCH), None).unwrap();
        assert_eq!(found.map(|f| f.len()), Some(10));
        // A waiting request out of time answers its own timeout.
        let waiting = Arc::new(super::Finding::default());
        super::lock(&entry.map.matches.inner)
            .finding
            .insert((None, (2, None), SEARCH.to_owned()), waiting);
        let stopped = shared(
            &entry,
            &view,
            (2, None),
            &one(SEARCH),
            Some(std::time::Duration::ZERO),
        );
        assert_eq!(stopped.unwrap_err().0, 503);
    }

    /// A search of several words finds, word by word and rarest first, the features its
    /// pattern finds in one query (#939): with the words in different texts of a feature, at
    /// the end of a path, or not all there, and with more features than are named at once.
    #[test]
    fn a_search_word_by_word_finds_what_its_pattern_finds() {
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             ex:a rdfs:label \"Old line\" ; rdfs:comment \"km 12\" .\n\
             ex:b rdfs:label \"Old road\" ; ex:part [ rdfs:label \"line 12\" ] .\n\
             ex:c rdfs:label \"New line 1\" .\n\
             ex:d rdfs:label \"Line 120\" ; rdfs:comment \"old\" .\n",
        );
        // Common words: more features than one query names.
        for i in 0..(super::NAMED_CHUNK + 10) {
            ttl += &format!("ex:n{i} rdfs:label \"line n{i}\" .\n");
        }
        let engine = tripletrail::Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let entry = Entry::new("w".to_owned(), engine, None, Mode::ReadWrite);
        let view = View::default();
        let word = |i: usize, w: &str| {
            format!(
                "{{ ?f <http://w3id.org/tripletrail/fn#search> \"{w}\" . }} UNION \
                 {{ ?x{i} <http://jena.apache.org/text#query> \
                 (<http://www.w3.org/2000/01/rdf-schema#label> \"{w}\") . \
                 ?f <http://example.com/part> ?x{i} . }}"
            )
        };
        for q in [
            "old line*",
            "line old*",
            "line 12*",
            "old 1*",
            "line*",
            "line n1*",
            "line n*",
            "new old*",
            "missing line*",
        ] {
            let words: Vec<(String, String)> = q
                .split(' ')
                .enumerate()
                .map(|(i, w)| (w.to_owned(), word(i, w)))
                .collect();
            let pattern = words
                .iter()
                .map(|(_, p)| p.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let mut joined: Vec<String> = Vec::new();
            crate::ogc::each_row(
                &entry,
                &format!("SELECT DISTINCT ?f WHERE {{ {pattern} }}"),
                None,
                &view,
                |row| {
                    if let Some(Some(tripletrail::oxigraph::model::Term::NamedNode(f))) =
                        row.first()
                    {
                        joined.push(f.as_str().to_owned());
                    }
                },
            )
            .unwrap();
            let search = super::Search { pattern, words };
            let mut found: Vec<String> = super::find(&entry, &view, &search, None, &mut |_| Ok(()))
                .unwrap()
                .iter()
                .map(|f| f.to_string())
                .collect();
            joined.sort();
            found.sort();
            assert_eq!(found, joined, "{q}");
            if q == "old 1*" {
                let expect = [
                    "http://example.com/a",
                    "http://example.com/b",
                    "http://example.com/d",
                ];
                assert_eq!(found, expect, "{q}");
            }
        }
    }
}
