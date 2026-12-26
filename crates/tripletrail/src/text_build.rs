//! The full-text index of the whole store, kept up to date on a thread of its own: a search waits
//! for it no longer than its own time limit, and a build that a search began goes on for the next
//! one.

use crate::Error;
use crate::text::{Source, TextIndex};
use oxigraph::model::NamedNode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long every search waits, whatever the [limit](Kept::set_waiting) on those that wait.
const SHORT_WAIT: Duration = Duration::from_millis(250);
/// How often a search that waits looks whether it was cancelled.
const LOOK: Duration = Duration::from_millis(5);

#[derive(Default)]
struct State {
    index: Option<Arc<TextIndex>>,
    /// Whether a thread is making the index or bringing it up to date.
    building: bool,
    /// The generation that could not be indexed, and why.
    failed: Option<(u64, String)>,
    /// The searches that wait longer than [`SHORT_WAIT`].
    waiting: usize,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    most_waiting: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The index, shared by the copies of an engine.
#[derive(Clone)]
pub(crate) struct Kept(Arc<Shared>);

impl Default for Kept {
    fn default() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            most_waiting: AtomicUsize::new(usize::MAX),
        }))
    }
}

/// Counts a search that waits, until it is dropped.
struct Waiting<'a>(&'a Shared);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.lock().waiting -= 1;
    }
}

/// Says that the thread is done, also when it panics.
struct Building {
    shared: std::sync::Weak<Shared>,
    generation: u64,
    result: Option<Result<Arc<TextIndex>, String>>,
}

impl Drop for Building {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let mut state = shared.lock();
        state.building = false;
        match self.result.take() {
            Some(Ok(index)) => {
                state.index = Some(index);
                state.failed = None;
            }
            Some(Err(why)) => state.failed = Some((self.generation, why)),
            None => {
                let why = "the full-text index could not be built".to_owned();
                state.failed = Some((self.generation, why));
            }
        }
        shared.changed.notify_all();
    }
}

impl Kept {
    /// At most this many searches with a time limit wait for a build; the others are told at
    /// once, so that they do not hold every worker of a server.
    pub(crate) fn set_waiting(&self, most: usize) {
        self.0.most_waiting.store(most, Ordering::Relaxed);
    }

    pub(crate) fn clear(&self) {
        let mut state = self.0.lock();
        state.index = None;
        state.failed = None;
    }

    /// The index as it is, unless it is being built.
    pub(crate) fn current(&self) -> Option<Arc<TextIndex>> {
        self.0.state.try_lock().ok()?.index.clone()
    }

    /// The index of the data of `store` with `properties`. `cancelled` says whether the search
    /// was cancelled, when it can be.
    pub(crate) fn get(
        &self,
        store: &tripletrail_store::Store,
        properties: &Arc<[NamedNode]>,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<Arc<TextIndex>, Error> {
        let shared = &*self.0;
        // A later generation, of a write since, is as good.
        let wanted = store.generation();
        let start = Instant::now();
        let mut long: Option<Waiting<'_>> = None;
        // What failed before is tried again.
        let mut waited = false;
        let mut state = shared.lock();
        loop {
            if let Some(index) = &state.index
                && index.generation >= wanted
                && **index.properties() == **properties
            {
                let index = Arc::clone(index);
                // Before `long`, which takes the lock.
                drop(state);
                return Ok(index);
            }
            if !state.building {
                if waited
                    && let Some((generation, why)) = &state.failed
                    && *generation >= wanted
                {
                    let why = why.clone();
                    drop(state);
                    return Err(Error::Request(why));
                }
                state.building = true;
                let index = state.index.take();
                drop(state);
                self.start(store, properties, index);
                state = shared.lock();
                waited = true;
                continue;
            }
            if let Some(cancelled) = cancelled {
                let too_many = long.is_none() && start.elapsed() >= SHORT_WAIT && {
                    let full = state.waiting >= shared.most_waiting.load(Ordering::Relaxed);
                    if !full {
                        state.waiting += 1;
                        long = Some(Waiting(shared));
                    }
                    full
                };
                if too_many || cancelled() {
                    drop(state);
                    return Err(Error::IndexBuilding);
                }
            }
            waited = true;
            state = shared
                .changed
                .wait_timeout(state, LOOK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Makes the index, or brings `index` up to date, on a thread of its own.
    fn start(
        &self,
        store: &tripletrail_store::Store,
        properties: &Arc<[NamedNode]>,
        index: Option<Arc<TextIndex>>,
    ) {
        let source = Source {
            properties: Arc::clone(properties),
            ..Source::store(store)
        };
        let shared = Arc::downgrade(&self.0);
        let building = Building {
            shared: shared.clone(),
            generation: source.snapshot.generation().unwrap_or_default(),
            result: None,
        };
        // Without a thread, `building` is dropped and says that it failed.
        let _ = std::thread::Builder::new()
            .name("text-index".to_owned())
            .spawn(move || {
                // The whole of it, so that its end is told whatever happens here.
                let mut building = building;
                // Nobody is left who could use it.
                let stop = || match shared.strong_count() {
                    0 => Err(Error::IndexBuilding),
                    _ => Ok(()),
                };
                // Patched in place unless a search still holds it, then on a copy.
                let made = match index {
                    Some(mut index) => Arc::make_mut(&mut index)
                        .update_from(&source, &stop)
                        .map(|()| index),
                    None => TextIndex::build_from(&source, &stop).map(Arc::new),
                };
                // Before anyone hears of it: the store may be closed right after.
                drop(source);
                building.result = Some(made.map_err(|e| e.to_string()));
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use oxigraph::sparql::CancellationToken;

    fn engine() -> Engine {
        let engine = Engine::new_tripletrail();
        engine
            .update(
                "INSERT DATA { <http://e/a> <http://www.w3.org/2000/01/rdf-schema#label> \"one\" }",
            )
            .unwrap();
        engine
    }

    /// While a build runs, a search gives up at its deadline, and only so many wait that long.
    #[test]
    fn searches_do_not_wait_for_a_long_build() {
        let engine = engine();
        engine.text.0.lock().building = true;
        engine.set_text_waiting(1);
        let token = CancellationToken::new();
        let limited = engine.with_cancellation_token(token.clone());
        let search = || {
            let engine = limited.clone();
            std::thread::spawn(move || {
                let start = Instant::now();
                let query = "SELECT ?s { ?s <http://w3id.org/tripletrail/fn#search> \"one\" }";
                let found = engine.query(query).map(|_| ());
                (matches!(found, Err(Error::IndexBuilding)), start.elapsed())
            })
        };
        let first = search();
        while engine.text.0.lock().waiting == 0 {
            std::thread::sleep(LOOK);
        }
        let (building, took) = search().join().unwrap();
        assert!(building && took >= SHORT_WAIT, "{building} {took:?}");
        assert!(!first.is_finished());
        token.cancel();
        assert!(first.join().unwrap().0);
        assert_eq!(engine.text.0.lock().waiting, 0);

        // One without a time limit waits until it is done.
        let waits = engine.clone();
        let waits = std::thread::spawn(move || waits.text_index().map(|i| i.len()));
        std::thread::sleep(2 * SHORT_WAIT);
        assert!(!waits.is_finished());
        engine.text.0.lock().building = false;
        assert_eq!(waits.join().unwrap().unwrap(), 1);
    }

    /// A build that ends without an index, by a panic too, is an error and not a wait for ever.
    #[test]
    fn a_failed_build_is_an_error() {
        let engine = engine();
        let shared = Arc::downgrade(&engine.text.0);
        engine.text.0.lock().building = true;
        let waits = engine.clone();
        let waits = std::thread::spawn(move || waits.text_index().map(|_| ()));
        std::thread::sleep(4 * LOOK);
        drop(Building {
            shared,
            generation: u64::MAX,
            result: None,
        });
        assert!(waits.join().unwrap().is_err());
        // The next search tries again.
        assert_eq!(engine.text_index().unwrap().len(), 1);
    }
}
