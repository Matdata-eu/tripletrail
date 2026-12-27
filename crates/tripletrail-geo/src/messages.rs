//! What the library says beside its answers: a checkpoint that failed and is tried again, a
//! slow commit, a function name that nothing knows (#2238).
//!
//! The messages go to standard error, until the application sets a handler with
//! [`set_handler`] that takes them instead: into its own log file, onto a screen, or nowhere.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

/// How much a message matters, the most serious first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Level {
    /// Something does not work until someone acts, such as a store that refuses writes after its
    /// disk failed.
    Error,
    /// Something went wrong or took long, and the library goes on, perhaps after a new try.
    Warning,
    /// Something worth knowing that went as it should, such as an upgrade of a store's files.
    Info,
}

impl Level {
    /// `error`, `warning` or `info`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The process has a handler already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HandlerAlreadySet;

impl fmt::Display for HandlerAlreadySet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the process has a handler of the library's messages already")
    }
}

impl std::error::Error for HandlerAlreadySet {}

type Handler = Box<dyn Fn(Level, &str) + Send + Sync>;

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// Gives every message of the library crates to `handler`, in place of standard error. Once per
/// process. An application calls `tripletrail::messages::set_handler`, which takes the warnings
/// of the parsers too.
///
/// The handler is called on the thread that has the message, which may hold locks of the store:
/// it must not call the library, and should return soon. A panic in it is caught, and the
/// message goes to standard error.
///
/// # Errors
///
/// A handler is set already: it stays.
pub fn set_handler(
    handler: impl Fn(Level, &str) + Send + Sync + 'static,
) -> Result<(), HandlerAlreadySet> {
    HANDLER
        .set(Box::new(handler))
        .map_err(|_| HandlerAlreadySet)
}

/// Says `message` at [`Level::Error`]. For the library crates.
#[doc(hidden)]
pub fn error(message: fmt::Arguments<'_>) {
    say(Level::Error, message);
}

/// Says `message` at [`Level::Warning`]. For the library crates.
#[doc(hidden)]
pub fn warning(message: fmt::Arguments<'_>) {
    say(Level::Warning, message);
}

/// Says `message` at [`Level::Info`]. For the library crates.
#[doc(hidden)]
pub fn info(message: fmt::Arguments<'_>) {
    say(Level::Info, message);
}

/// The one place where the library crates write to standard error.
#[allow(clippy::print_stderr)]
fn say(level: Level, message: fmt::Arguments<'_>) {
    if let Some(handler) = HANDLER.get() {
        let text = message.to_string();
        if catch_unwind(AssertUnwindSafe(|| handler(level, &text))).is_ok() {
            return;
        }
    }
    eprintln!("{message}");
}
