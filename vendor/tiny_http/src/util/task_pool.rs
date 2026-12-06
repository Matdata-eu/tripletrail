use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// Manages a collection of threads.
///
/// A new thread is created every time all the existing threads are full.
/// Any idle thread will automatically die after a few seconds.
pub struct TaskPool {
    sharing: Arc<Sharing>,
    /// tripletrail (#1035): the stack size of new threads (the default when `None`).
    stack_size: Option<usize>,
    /// tripletrail (#1051): runs first on each new thread.
    on_start: Option<fn()>,
}

struct Sharing {
    // list of the tasks to be done by worker threads
    todo: Mutex<VecDeque<Box<dyn FnMut() + Send>>>,

    // condvar that will be notified whenever a task is added to `todo`
    condvar: Condvar,

    // number of total worker threads running
    active_tasks: AtomicUsize,

    // number of idle worker threads
    waiting_tasks: AtomicUsize,
}

/// Minimum number of active threads.
static MIN_THREADS: usize = 4;

struct Registration<'a> {
    nb: &'a AtomicUsize,
}

impl<'a> Registration<'a> {
    fn new(nb: &'a AtomicUsize) -> Registration<'a> {
        nb.fetch_add(1, Ordering::Release);
        Registration { nb }
    }
}

impl<'a> Drop for Registration<'a> {
    fn drop(&mut self) {
        self.nb.fetch_sub(1, Ordering::Release);
    }
}

impl TaskPool {
    pub fn new() -> TaskPool {
        Self::with_stack_size(None)
    }

    /// tripletrail (#1035): a pool whose threads have this stack size.
    pub(crate) fn with_stack_size(stack_size: Option<usize>) -> TaskPool {
        Self::with_thread_setup(stack_size, None)
    }

    /// tripletrail (#1051): a pool whose threads have this stack size and run `on_start` first.
    pub(crate) fn with_thread_setup(stack_size: Option<usize>, on_start: Option<fn()>) -> TaskPool {
        let pool = TaskPool {
            sharing: Arc::new(Sharing {
                todo: Mutex::new(VecDeque::new()),
                condvar: Condvar::new(),
                active_tasks: AtomicUsize::new(0),
                waiting_tasks: AtomicUsize::new(0),
            }),
            stack_size,
            on_start,
        };

        // Threads that cannot be started now are started with the first tasks.
        for _ in 0..MIN_THREADS {
            if pool.add_thread(None).is_err() {
                break;
            }
        }

        pool
    }

    /// Executes a function in a thread.
    /// If no thread is available, spawns a new one.
    /// tripletrail (#1035): or returns the error of starting it (a process or memory limit),
    /// and drops `code`.
    pub fn spawn(&self, code: Box<dyn FnMut() + Send>) -> std::io::Result<()> {
        let mut queue = self
            .sharing
            .todo
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        // tripletrail (#690): a waiting thread is free only if no queued task is already its
        // own. Threads woken for queued tasks count as waiting until they take the `todo`
        // lock, which this holds, so a burst of connections saw them all as free, queued
        // behind keep-alive connections that may never close.
        if self.sharing.waiting_tasks.load(Ordering::Acquire) <= queue.len() {
            self.add_thread(Some(code))
        } else {
            queue.push_back(code);
            self.sharing.condvar.notify_one();
            Ok(())
        }
    }

    fn add_thread(&self, initial_fn: Option<Box<dyn FnMut() + Send>>) -> std::io::Result<()> {
        let sharing = self.sharing.clone();
        let on_start = self.on_start;

        let mut builder = thread::Builder::new();
        if let Some(size) = self.stack_size {
            builder = builder.stack_size(size);
        }
        builder.spawn(move || {
            if let Some(f) = on_start {
                f();
            }
            let sharing = sharing;
            let _active_guard = Registration::new(&sharing.active_tasks);

            if let Some(mut f) = initial_fn {
                f();
            }

            loop {
                let mut task: Box<dyn FnMut() + Send> = {
                    let mut todo = sharing.todo.lock().unwrap();

                    let task;
                    loop {
                        if let Some(poped_task) = todo.pop_front() {
                            task = poped_task;
                            break;
                        }
                        let _waiting_guard = Registration::new(&sharing.waiting_tasks);

                        let received =
                            if sharing.active_tasks.load(Ordering::Acquire) <= MIN_THREADS {
                                todo = sharing.condvar.wait(todo).unwrap();
                                true
                            } else {
                                let (new_lock, waitres) = sharing
                                    .condvar
                                    .wait_timeout(todo, Duration::from_millis(5000))
                                    .unwrap();
                                todo = new_lock;
                                !waitres.timed_out()
                            };

                        if !received && todo.is_empty() {
                            return;
                        }
                    }

                    task
                };

                task();
            }
        })?;
        Ok(())
    }
}

impl Drop for TaskPool {
    fn drop(&mut self) {
        self.sharing
            .active_tasks
            .store(999_999_999, Ordering::Release);
        self.sharing.condvar.notify_all();
    }
}

/// tripletrail (#1035): whether a pool goes on after a thread fails to start: the task is
/// dropped with an error, the pool's lock and counts stay usable, and the next task runs.
#[doc(hidden)]
pub fn pool_survives_a_failed_thread() -> bool {
    // No system gives a thread a stack this large, so every spawn fails.
    let failing = TaskPool::with_stack_size(Some(1 << 60));
    let (send, receive) = std::sync::mpsc::channel();
    let dropped = {
        let send = send.clone();
        failing.spawn(Box::new(move || send.send(1).unwrap()))
    };
    if dropped.is_ok() || failing.spawn(Box::new(|| ())).is_ok() {
        return false;
    }
    let pool = TaskPool::new();
    for _ in 0..2 * MIN_THREADS {
        let send = send.clone();
        if pool.spawn(Box::new(move || send.send(2).unwrap())).is_err() {
            return false;
        }
    }
    (0..2 * MIN_THREADS).all(|_| receive.recv_timeout(Duration::from_secs(10)) == Ok(2))
}
