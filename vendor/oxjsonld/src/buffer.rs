//! tripletrail: what keeps the memory and the time of a parse in bounds.

use json_event_parser::JsonEvent;
use std::mem::replace;
use std::ops::Range;
use std::sync::OnceLock;

static STOP_CHECK: OnceLock<fn() -> bool> = OnceLock::new();

/// Sets a function that says whether the parse running on this thread should end with an error.
/// The object at the root is converted in one step, once it is read, so whoever reads the quads
/// cannot stop it. Only the first call counts.
pub fn set_stop_check(check: fn() -> bool) {
    let _: Result<(), _> = STOP_CHECK.set(check);
}

/// Whether the parse should end.
pub(crate) fn stopped() -> bool {
    STOP_CHECK.get().is_some_and(|check| check())
}

/// The items of a buffer in order, giving back its memory on the way.
pub(crate) struct Replay<T>(Vec<T>);

/// Smaller buffers are not worth moving.
const SMALL: usize = 64;

impl<T> Replay<T> {
    pub(crate) fn new(mut items: Vec<T>) -> Self {
        items.reverse();
        Self(items)
    }
}

impl<T> Iterator for Replay<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        let item = self.0.pop();
        if self.0.capacity() > SMALL && self.0.len() < self.0.capacity() / 2 {
            self.0.shrink_to_fit();
        }
        item
    }
}

/// The events of an object, with where each object and array in it ends, so that the objects in
/// it are read in place.
pub(crate) struct Buffered {
    /// An event that was taken is a `Null`.
    events: Vec<JsonEvent<'static>>,
    /// Of the start of an object or array the place of its end, of any other event its own.
    ends: Vec<usize>,
}

impl Buffered {
    pub(crate) fn new(events: Vec<JsonEvent<'static>>) -> Self {
        let mut ends: Vec<usize> = (0..events.len()).collect();
        let mut open = Vec::new();
        for (i, event) in events.iter().enumerate() {
            match event {
                JsonEvent::StartObject | JsonEvent::StartArray => open.push(i),
                JsonEvent::EndObject | JsonEvent::EndArray => {
                    if let Some(start) = open.pop() {
                        ends[start] = i;
                    }
                }
                _ => (),
            }
        }
        Self { events, ends }
    }

    pub(crate) fn len(&self) -> usize {
        self.events.len()
    }

    pub(crate) fn take(&mut self, at: usize) -> JsonEvent<'static> {
        replace(&mut self.events[at], JsonEvent::Null)
    }

    pub(crate) fn take_all(&mut self, range: Range<usize>) -> Vec<JsonEvent<'static>> {
        range.map(|i| self.take(i)).collect()
    }

    /// Puts events that were taken back, from `at`.
    pub(crate) fn put_back(&mut self, at: usize, events: Vec<JsonEvent<'static>>) {
        for (place, event) in self.events[at..].iter_mut().zip(events) {
            *place = event;
        }
    }

    /// Where the object or array that starts at `at` ends.
    pub(crate) fn object_end(&self, at: usize) -> Option<usize> {
        Some(self.ends[at]).filter(|end| *end > at)
    }

    /// The keys of the object whose events, without its start and end, are at `range`, each with
    /// where its value is.
    pub(crate) fn entries(&mut self, range: Range<usize>) -> Vec<(String, Range<usize>)> {
        let mut entries = Vec::new();
        let mut at = range.start;
        while at + 1 < range.end {
            let JsonEvent::ObjectKey(key) = self.take(at) else {
                unreachable!("an object without a key")
            };
            let end = self.ends[at + 1] + 1;
            entries.push((key.into_owned(), at + 1..end));
            at = end;
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replay_keeps_the_order_and_gives_memory_back() {
        let mut replay = Replay::new((0..1000).collect());
        for i in 0..900 {
            assert_eq!(replay.next(), Some(i));
        }
        assert!(replay.0.capacity() <= 200);
        assert_eq!(replay.collect::<Vec<_>>(), (900..1000).collect::<Vec<_>>());
    }
}
