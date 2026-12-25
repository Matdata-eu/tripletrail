//! Values that only the thread that made them may use (#2039): the results of a query, whose
//! evaluation shares unsynchronized state. pyo3's `unsendable` panics in another thread, with an
//! exception that `except Exception` does not catch; this raises a `RuntimeError`.

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, ThreadId};

/// A value that another thread can hold, but not use.
pub struct ThreadBound<T: 'static> {
    value: ManuallyDrop<T>,
    thread: ThreadId,
}

#[expect(unsafe_code)]
// SAFETY: `get`, `get_mut` and `drop` touch the value only in the thread that made it.
unsafe impl<T> Send for ThreadBound<T> {}
#[expect(unsafe_code)]
// SAFETY: as for `Send`.
unsafe impl<T> Sync for ThreadBound<T> {}

impl<T> ThreadBound<T> {
    pub fn new(value: T) -> Self {
        drop_left_behind();
        Self {
            value: ManuallyDrop::new(value),
            thread: thread::current().id(),
        }
    }

    pub fn get(&self) -> PyResult<&T> {
        self.check()?;
        Ok(&self.value)
    }

    pub fn get_mut(&mut self) -> PyResult<&mut T> {
        self.check()?;
        Ok(&mut self.value)
    }

    fn check(&self) -> PyResult<()> {
        if thread::current().id() == self.thread {
            return Ok(());
        }
        Err(PyRuntimeError::new_err(
            "a query result can only be read in the thread that ran the query: read it whole \
             there, for example asyncio.to_thread(lambda: list(engine.query(q)))",
        ))
    }
}

impl<T> Drop for ThreadBound<T> {
    fn drop(&mut self) {
        #[expect(unsafe_code)]
        // SAFETY: the value is not used again.
        let value = unsafe { ManuallyDrop::take(&mut self.value) };
        if thread::current().id() == self.thread {
            drop(value);
        } else {
            LEFT_BEHIND
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(LeftBehind {
                    value: Box::new(value),
                    thread: self.thread,
                });
        }
    }
}

/// A value whose holder let go of it in another thread. Its own thread drops it when it makes
/// its next one, as the threads of a pool do; until then it stays.
struct LeftBehind {
    value: Box<dyn Any>,
    thread: ThreadId,
}

#[expect(unsafe_code)]
// SAFETY: only `drop_left_behind` touches the value, in the thread that made it.
unsafe impl Send for LeftBehind {}

static LEFT_BEHIND: Mutex<Vec<LeftBehind>> = Mutex::new(Vec::new());

fn drop_left_behind() {
    let thread = thread::current().id();
    let mine: Vec<LeftBehind> = LEFT_BEHIND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extract_if(.., |v| v.thread == thread)
        .collect();
    // Outside the lock.
    for left in mine {
        drop(left.value);
    }
}
