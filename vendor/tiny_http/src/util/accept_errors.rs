//! tripletrail (#1035): what the accept thread does when a connection fails to start.

use std::time::{Duration, Instant};

/// How often the accept thread reports dropped connections.
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// The first pause after an error, doubled while the errors last, up to `MAX_PAUSE`.
const FIRST_PAUSE: Duration = Duration::from_millis(5);
const MAX_PAUSE: Duration = Duration::from_millis(500);

/// The errors of the accept thread since its last report, and its pause.
#[derive(Default)]
pub(crate) struct AcceptErrors {
    dropped: u64,
    reported: Option<Instant>,
    pause: Option<Duration>,
}

impl AcceptErrors {
    /// A connection could not be accepted or set up: it is dropped (closed), the error is
    /// reported at most once a minute, and the thread pauses so that it does not spin while
    /// no file descriptor is free.
    pub(crate) fn failed(&mut self, e: &std::io::Error) {
        self.dropped += 1;
        if self.reported.is_none_or(|at| at.elapsed() >= REPORT_EVERY) {
            let hint = if is_out_of_descriptors(e) {
                "; the open file limit is reached (each connection takes three file descriptors)"
            } else {
                ""
            };
            eprintln!(
                "dropped {} connection(s) that could not be set up: {e}{hint}",
                self.dropped
            );
            self.dropped = 0;
            self.reported = Some(Instant::now());
        }
        let pause = self.pause.map_or(FIRST_PAUSE, |p| (p * 2).min(MAX_PAUSE));
        self.pause = Some(pause);
        std::thread::sleep(pause);
    }

    /// A connection was set up: the pause starts again from the first.
    pub(crate) fn ok(&mut self) {
        self.pause = None;
    }
}

/// Whether `e` says the process (EMFILE) or the system (ENFILE) has no file descriptor left.
fn is_out_of_descriptors(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(23 | 24))
}
