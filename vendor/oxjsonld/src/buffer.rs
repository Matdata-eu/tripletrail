//! tripletrail: what keeps the memory and the time of a parse in bounds.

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

/// The items of a buffer in order, giving back its memory on the way: each object in an object
/// is buffered again, and together the buffers hold each item once, not once per level.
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
