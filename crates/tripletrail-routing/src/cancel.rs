//! Cooperative cancellation for long-running algorithms.
//!
//! A caller (the `pgr` SERVICE, with the query's timeout) runs an algorithm inside
//! [`scope`] with a check; the algorithms call [`stopped`] in their main loops and end early
//! once it says so. Their result is then incomplete, so the caller must test the check itself
//! afterwards and discard it. Outside a scope [`stopped`] is always `false`.
//!
//! A scope may also have a [`Budget`]: the bytes its results may take. An algorithm whose answer
//! can be far larger than the network (every circuit, every pair of vertices) counts what it
//! holds with a [`Tally`], and the caller what it keeps with [`hold`]. Past the budget the work
//! stops as it does when cancelled, and [`Budget::is_over`] says why.
//!
//! Both are per thread: work handed to other threads takes them along with [`current`] and
//! a [`scope`] of its own.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Whether the work should stop. Must be cheap and safe to call from any thread.
pub type Check = Arc<dyn Fn() -> bool + Send + Sync>;

/// The bytes that the results made in a [`scope`] may take. They are counted until the budget is
/// dropped.
#[derive(Debug)]
pub struct Budget {
    limit: usize,
    /// All that is held against the limit, here and elsewhere.
    held: Arc<AtomicUsize>,
    /// The part of it that is held here.
    own: AtomicUsize,
    over: AtomicBool,
}

impl Drop for Budget {
    fn drop(&mut self) {
        self.held.fetch_sub(*self.own.get_mut(), Ordering::Relaxed);
    }
}

impl Budget {
    pub fn new(limit: usize) -> Arc<Self> {
        Self::on(Arc::default(), limit)
    }

    /// A budget of what `held` leaves of `limit`: what is held here is added to it.
    pub fn on(held: Arc<AtomicUsize>, limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            held,
            own: AtomicUsize::new(0),
            over: AtomicBool::new(false),
        })
    }

    /// Whether `bytes` fit next to what is held; if not, it is over.
    fn has_room(&self, bytes: usize) -> bool {
        let fits = self.held.load(Ordering::Relaxed).saturating_add(bytes) <= self.limit;
        if !fits {
            self.over.store(true, Ordering::Relaxed);
        }
        fits
    }

    /// Whether the results went past the limit, so that the work stopped.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }
}

/// What a [`scope`] stops its work with.
#[derive(Clone)]
pub struct Control {
    check: Check,
    budget: Option<Arc<Budget>>,
}

impl Control {
    pub fn new(check: Check) -> Self {
        Self {
            check,
            budget: None,
        }
    }

    #[must_use]
    pub fn with_budget(self, budget: Arc<Budget>) -> Self {
        Self {
            budget: Some(budget),
            ..self
        }
    }

    /// Whether the work should stop: for work that takes the control itself to other threads.
    pub fn says_stop(&self) -> bool {
        (self.check)() || self.budget.as_ref().is_some_and(|b| b.is_over())
    }

    /// [`fits`] for such work: whether to go on, and hold `bytes` next to what is kept.
    pub fn may_hold(&self, bytes: usize) -> bool {
        self.budget.as_ref().is_none_or(|b| b.has_room(bytes)) && !self.says_stop()
    }
}

/// How many calls to [`stopped`] go by between two calls of the check.
const EVERY: u32 = 1024;

thread_local! {
    static CONTROL: RefCell<Option<Control>> = const { RefCell::new(None) };
    static COUNT: Cell<u32> = const { Cell::new(0) };
    static STOPPED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with `control` as this thread's, then restores the previous one (also when `f`
/// panics).
pub fn scope<R>(control: Option<Control>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Control>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            CONTROL.with(|c| *c.borrow_mut() = self.0.take());
            STOPPED.with(|s| s.set(self.1));
        }
    }
    let previous = CONTROL.with(|c| c.replace(control));
    let _restore = Restore(previous, STOPPED.with(|s| s.replace(false)));
    f()
}

/// This thread's control, to pass to the threads it hands work to.
pub fn current() -> Option<Control> {
    CONTROL.with(|c| c.borrow().clone())
}

/// Whether the current work should stop. Calls the check only every [`EVERY`] calls, so it
/// can sit in an inner loop; once it said yes, stays yes until the scope ends.
#[inline]
pub fn stopped() -> bool {
    stopped_after(1)
}

/// [`stopped`] for a step that costs as much as `work` small ones, such as a comparison of two
/// geometries with that many vertices: the check is called after about as much work either way.
#[inline]
pub fn stopped_after(work: usize) -> bool {
    if STOPPED.with(Cell::get) {
        return true;
    }
    let due = COUNT.with(|c| {
        let n = c
            .get()
            .saturating_add(u32::try_from(work).unwrap_or(u32::MAX));
        let due = n >= EVERY;
        c.set(if due { 0 } else { n });
        due
    });
    due && stopped_now()
}

/// [`stopped`], calling the check now: for outer loops whose iterations are long.
pub fn stopped_now() -> bool {
    if STOPPED.with(Cell::get) {
        return true;
    }
    let hit = CONTROL.with(|c| c.borrow().as_ref().is_some_and(Control::says_stop));
    if hit {
        STOPPED.with(|s| s.set(true));
    }
    hit
}

/// Counts `bytes` of results that are kept until the scope ends. `false` once the work should
/// stop, for the budget or another reason: there is no use in keeping them then.
pub fn hold(bytes: usize) -> bool {
    count(bytes, true)
}

/// Whether `bytes` more, held for a while, fit in the budget next to what is kept; past it the
/// work stops. `false` once the work should stop.
pub fn fits(bytes: usize) -> bool {
    count(bytes, false)
}

/// How many bytes fit in the budget next to what is kept, for a choice between two ways to work.
pub fn room() -> usize {
    CONTROL.with(|c| {
        let control = c.borrow();
        let budget = control.as_ref().and_then(|c| c.budget.as_ref());
        budget.map_or(usize::MAX, |b| {
            b.limit.saturating_sub(b.held.load(Ordering::Relaxed))
        })
    })
}

fn count(bytes: usize, keep: bool) -> bool {
    if STOPPED.with(Cell::get) {
        return false;
    }
    let over = CONTROL.with(|c| {
        let control = c.borrow();
        let Some(budget) = control.as_ref().and_then(|c| c.budget.as_ref()) else {
            return false;
        };
        let held = if keep {
            budget.own.fetch_add(bytes, Ordering::Relaxed);
            budget.held.fetch_add(bytes, Ordering::Relaxed)
        } else {
            budget.held.load(Ordering::Relaxed)
        };
        let over = held.saturating_add(bytes) > budget.limit;
        if over {
            budget.over.store(true, Ordering::Relaxed);
        }
        over
    });
    if over {
        STOPPED.with(|s| s.set(true));
    }
    !over
}

/// The bytes an algorithm holds until it returns, against the scope's budget.
#[derive(Default)]
pub(crate) struct Tally(usize);

impl Tally {
    /// Counts `bytes` more. `false` once the work should stop.
    pub(crate) fn add(&mut self, bytes: usize) -> bool {
        self.0 = self.0.saturating_add(bytes);
        fits(self.0)
    }

    /// [`Tally::add`] for a path.
    pub(crate) fn path(&mut self, path: &crate::search::Path) -> bool {
        self.add(size_of_val(path) + size_of_val(path.steps.as_slice()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_inside_the_scope_only() {
        let flag = Arc::new(AtomicBool::new(false));
        let f = Arc::clone(&flag);
        let check: Check = Arc::new(move || f.load(Ordering::Relaxed));
        assert!(!stopped_now());
        scope(Some(Control::new(check)), || {
            assert!(!stopped_now());
            flag.store(true, Ordering::Relaxed);
            assert!((0..=EVERY).any(|_| stopped()));
            assert!(stopped());
            let inner = current();
            assert!(inner.is_some());
            // A nested scope without a check does not stop, and the outer state comes back.
            scope(None, || assert!(!stopped_now()));
            assert!(stopped());
        });
        assert!(!stopped_now());
        assert!(!stopped());
    }

    #[test]
    fn budgets_on_one_total_share_the_limit() {
        let total = Arc::new(AtomicUsize::new(30));
        let first = Budget::on(Arc::clone(&total), 100);
        let control = |b: &Arc<Budget>| Control::new(Arc::new(|| false)).with_budget(Arc::clone(b));
        scope(Some(control(&first)), || {
            assert_eq!(room(), 70);
            assert!(hold(50));
        });
        let second = Budget::on(Arc::clone(&total), 100);
        scope(Some(control(&second)), || assert!(!hold(21)));
        assert!(second.is_over() && !first.is_over());
        drop(second);
        drop(first);
        assert_eq!(total.load(Ordering::Relaxed), 30);
    }

    #[test]
    fn a_budget_stops_the_work_of_every_thread() {
        let budget = Budget::new(100);
        let control = Control::new(Arc::new(|| false)).with_budget(Arc::clone(&budget));
        scope(Some(control), || {
            assert!(hold(60));
            // What is held for a while counts next to it, and not after.
            assert!(fits(40));
            assert!(fits(40));
            let other = current();
            std::thread::scope(|s| {
                s.spawn(|| scope(other, || assert!(!hold(41))));
            });
            assert!(budget.is_over());
            assert!(stopped_now());
            assert!(!fits(0));
        });
        // Without a budget nothing is counted.
        assert!(hold(usize::MAX) && fits(usize::MAX));
    }
}
