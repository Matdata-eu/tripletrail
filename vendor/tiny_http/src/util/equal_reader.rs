use std::io::Read;
use std::io::Result as IoResult;
use std::sync::mpsc::channel;
use std::sync::mpsc::{Receiver, Sender};

/// A `Reader` that reads exactly the number of bytes from a sub-reader.
///
/// If the limit is reached, it returns EOF. If the limit is not reached
/// when the destructor is called, the remaining bytes will be read and
/// thrown away.
pub struct EqualReader<R>
where
    R: Read,
{
    reader: R,
    size: usize,
    // tripletrail (ent#275): ends the connection when its rest takes too long to drop
    give_up: Option<super::StopReading>,
    last_read_signal: Sender<IoResult<()>>,
}

impl<R> EqualReader<R>
where
    R: Read,
{
    pub fn new(reader: R, size: usize) -> (EqualReader<R>, Receiver<IoResult<()>>) {
        let (tx, rx) = channel();

        let r = EqualReader {
            reader,
            size,
            give_up: None,
            last_read_signal: tx,
        };

        (r, rx)
    }

    /// tripletrail (ent#275): calls `give_up` when dropping the rest takes [`LINGER`].
    pub(crate) fn giving_up(mut self, give_up: super::StopReading) -> Self {
        self.give_up = Some(give_up);
        self
    }
}

impl<R> Read for EqualReader<R>
where
    R: Read,
{
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if self.size == 0 {
            return Ok(0);
        }

        let buf = if buf.len() < self.size {
            buf
        } else {
            &mut buf[..self.size]
        };

        match self.reader.read(buf) {
            Ok(len) => {
                self.size -= len;
                Ok(len)
            }
            err @ Err(_) => err,
        }
    }
}

/// tripletrail (ent#280): the bytes of an unread body that are read and dropped at a time.
const DROPPED_AT_ONCE: usize = 8 << 10;

/// tripletrail (ent#275): how long the rest of an unread body is waited for. Its client has the
/// answer by then; the connection ends instead of taking another request.
const LINGER: std::time::Duration = std::time::Duration::from_secs(30);

impl<R> Drop for EqualReader<R>
where
    R: Read,
{
    fn drop(&mut self) {
        let mut remaining_to_read = self.size;
        if remaining_to_read == 0 {
            return;
        }
        // tripletrail (ent#281)
        let _unread = crate::UnreadBody::start();

        // tripletrail (ent#280): through a buffer of a fixed size
        let mut buf = vec![0; remaining_to_read.min(DROPPED_AT_ONCE)];
        let started = std::time::Instant::now();
        while remaining_to_read > 0 {
            if let Some(give_up) = self.give_up.as_ref().filter(|_| started.elapsed() > LINGER) {
                give_up();
                break;
            }
            let most = remaining_to_read.min(buf.len());

            match self.reader.read(&mut buf[..most]) {
                Err(e) => {
                    self.last_read_signal.send(Err(e)).ok();
                    break;
                }
                Ok(0) => {
                    self.last_read_signal.send(Ok(())).ok();
                    break;
                }
                Ok(other) => {
                    remaining_to_read -= other;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EqualReader;
    use std::io::Read;

    #[test]
    fn test_limit() {
        use std::io::Cursor;

        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());

        {
            let (mut equal_reader, _) = EqualReader::new(org_reader.by_ref(), 5);

            let mut string = String::new();
            equal_reader.read_to_string(&mut string).unwrap();
            assert_eq!(string, "hello");
        }

        let mut string = String::new();
        org_reader.read_to_string(&mut string).unwrap();
        assert_eq!(string, " world");
    }

    #[test]
    fn test_not_enough() {
        use std::io::Cursor;

        let mut org_reader = Cursor::new("hello world".to_string().into_bytes());

        {
            let (mut equal_reader, _) = EqualReader::new(org_reader.by_ref(), 5);

            let mut vec = [0];
            equal_reader.read_exact(&mut vec).unwrap();
            assert_eq!(vec[0], b'h');
        }

        let mut string = String::new();
        org_reader.read_to_string(&mut string).unwrap();
        assert_eq!(string, " world");
    }

    /// tripletrail (ent#280)
    #[test]
    fn the_rest_is_dropped_in_small_pieces() {
        struct Pieces<'a>(&'a [u8], usize);
        impl Read for Pieces<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.1 = self.1.max(buf.len());
                self.0.read(buf)
            }
        }
        let body = vec![b'x'; 100_000];
        let mut reader = Pieces(&body, 0);
        drop(EqualReader::new(reader.by_ref(), 99_999));
        assert_eq!((reader.0.len(), reader.1), (1, super::DROPPED_AT_ONCE));
    }
}
