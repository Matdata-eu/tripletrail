//! tripletrail (ent#275): the body of a request, given up when it comes too slowly.

use std::io::{Error, ErrorKind, Read, Result as IoResult};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Ends the reading from a connection for good: no further request is read from it.
pub(crate) type StopReading = Arc<dyn Fn() + Send + Sync>;

/// The least a body has to bring, in bytes per second of waiting for it. Far below any line in
/// use, and what other servers ask for.
const LEAST_PER_SECOND: u64 = 240;

/// Reads a body whose client may take as long as it needs, as long as something useful comes:
/// over each `pace` of waiting, [`LEAST_PER_SECOND`]. Only the time spent waiting for the client
/// counts, not what the server does between reads.
pub(crate) struct Paced<R> {
    inner: R,
    pace: Option<Duration>,
    waited: Duration,
    bytes: u64,
    given_up: bool,
    stop: StopReading,
}

impl<R: Read> Paced<R> {
    pub(crate) fn new(inner: R, pace: Option<Duration>, stop: StopReading) -> Self {
        Self {
            inner,
            pace,
            waited: Duration::ZERO,
            bytes: 0,
            given_up: false,
            stop,
        }
    }

    fn give_up(&mut self) -> Error {
        self.given_up = true;
        (self.stop)();
        Error::new(ErrorKind::TimedOut, "it came too slowly")
    }
}

impl<R: Read> Read for Paced<R> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.given_up {
            return Err(Error::new(ErrorKind::TimedOut, "it came too slowly"));
        }
        let Some(pace) = self.pace else {
            return self.inner.read(buf);
        };
        let started = Instant::now();
        let n = match self.inner.read(buf) {
            Ok(n) => n,
            // The socket's own timeout: nothing came at all.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                return Err(self.give_up());
            }
            Err(e) => return Err(e),
        };
        self.waited += started.elapsed();
        self.bytes += n as u64;
        if self.waited >= pace {
            if n > 0 && self.bytes < (self.waited.as_secs_f64() * LEAST_PER_SECOND as f64) as u64 {
                return Err(self.give_up());
            }
            self.waited = Duration::ZERO;
            self.bytes = 0;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Gives `.0` bytes at a time, each after `.1`.
    struct Drip(usize, Duration);

    impl Read for Drip {
        fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
            std::thread::sleep(self.1);
            Ok(self.0.min(buf.len()))
        }
    }

    #[test]
    fn a_body_is_given_up_only_when_little_comes() {
        let stopped = Arc::new(AtomicUsize::new(0));
        let pace = Duration::from_millis(200);
        let read = |bytes, pace, n: usize| {
            let count = stopped.clone();
            let stop: StopReading = Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            });
            let mut body = Paced::new(Drip(bytes, Duration::from_millis(20)), pace, stop);
            let mut buf = [0; 1024];
            (0..n).try_for_each(|_| body.read(&mut buf).map(drop))
        };
        // 50 bytes a second, then 5,000, then without a pace.
        let error = read(1, Some(pace), 100).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(stopped.load(Ordering::Relaxed), 1);
        read(100, Some(pace), 30).unwrap();
        read(1, None, 30).unwrap();
        assert_eq!(stopped.load(Ordering::Relaxed), 1);
    }
}
