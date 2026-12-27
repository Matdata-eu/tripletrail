//! What the library says beside its answers (#2238): a checkpoint that failed and is tried
//! again, a slow commit, a function name that nothing knows.
//!
//! The messages go to standard error, until the application sets a handler with
//! [`set_handler`] that takes them instead: into its own log file, onto a screen, or nowhere.

pub use tripletrail_geo::messages::{HandlerAlreadySet, Level};

/// Gives every message of the library to `handler`, in place of standard error. Once per
/// process, before the first dataset is opened, so that it misses none.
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
    tripletrail_geo::messages::set_handler(handler)?;
    oxrdfxml::set_warning_handler(|warning| {
        tripletrail_geo::messages::warning(format_args!("{warning}"));
    });
    Ok(())
}
