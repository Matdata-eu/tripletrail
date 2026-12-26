//! tripletrail (ent#282): a body sent in chunks (RFC 9112, 7.1), read with a limit on all that is
//! not its data, and read to its end or the connection is given up.

use std::convert::TryFrom;
use std::io::{Error, ErrorKind, Read, Result as IoResult};

use super::StopReading;

/// How long the rest of an unread body is waited for (as `EqualReader` does).
const LINGER: std::time::Duration = std::time::Duration::from_secs(30);

/// The hexadecimal digits of a chunk's size, leading zeros included.
const DIGITS: usize = 16;

/// How much a body may have of what is not data (extensions, trailers) beyond what goes with its
/// chunks: 16 bytes for each, and twice its data.
const OVERHEAD: usize = 16 << 10;

enum State {
    /// Before the size of a chunk.
    Size,
    /// In a chunk, with so many bytes to come.
    Data(usize),
    /// After the data of a chunk, before its line end.
    DataEnd,
    /// All of it was read.
    Done,
    /// It is not what it should be: nothing after it can be told apart.
    Failed,
}

/// Reads the data of a body in chunks from `source`, and no byte past the body. An error ends the
/// reading from the connection, as there is no telling where a next request would start. So does
/// the end of the body, when it was not read and takes too long to come.
pub(crate) struct ChunkedReader<R: Read> {
    source: R,
    state: State,
    overhead: usize,
    give_up: Option<StopReading>,
}

fn invalid(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, format!("its chunks are not valid: {what}"))
}

impl<R: Read> ChunkedReader<R> {
    pub(crate) fn new(source: R, give_up: Option<StopReading>) -> Self {
        Self {
            source,
            state: State::Size,
            overhead: 0,
            give_up,
        }
    }

    fn byte(&mut self) -> IoResult<u8> {
        let mut byte = [0];
        self.source.read_exact(&mut byte).map_err(|e| {
            if e.kind() == ErrorKind::UnexpectedEof {
                Error::new(e.kind(), "it ended before its last chunk")
            } else {
                e
            }
        })?;
        Ok(byte[0])
    }

    /// Counts a byte that is not data.
    fn count(&mut self) -> IoResult<()> {
        self.overhead += 1;
        if self.overhead > OVERHEAD {
            return Err(invalid("too much in them is not data"));
        }
        Ok(())
    }

    fn line_feed(&mut self) -> IoResult<()> {
        match self.byte()? {
            b'\n' => Ok(()),
            _ => Err(invalid("a line does not end")),
        }
    }

    /// Reads a chunk's line: its size, and extensions that are dropped.
    fn size(&mut self) -> IoResult<usize> {
        let mut size = 0;
        let mut digits = 0;
        let mut byte = self.byte()?;
        while let Some(digit) = (byte as char).to_digit(16) {
            digits += 1;
            if digits > DIGITS {
                return Err(invalid("a size is too long"));
            }
            size = size << 4 | u64::from(digit);
            self.count()?;
            byte = self.byte()?;
        }
        if digits == 0 {
            return Err(invalid("a size is missing"));
        }
        while matches!(byte, b' ' | b'\t') {
            self.count()?;
            byte = self.byte()?;
        }
        if byte == b';' {
            while byte != b'\r' {
                if byte == b'\n' {
                    return Err(invalid("a line does not end"));
                }
                self.count()?;
                byte = self.byte()?;
            }
        }
        if byte != b'\r' {
            return Err(invalid("a size is not a hexadecimal number"));
        }
        self.line_feed()?;
        usize::try_from(size).map_err(|_| invalid("a size is too large"))
    }

    /// Reads the trailers after the last chunk, which are dropped, and the empty line.
    fn trailers(&mut self) -> IoResult<()> {
        loop {
            let mut byte = self.byte()?;
            if byte == b'\r' {
                return self.line_feed();
            }
            while byte != b'\r' {
                if byte == b'\n' {
                    return Err(invalid("a line does not end"));
                }
                self.count()?;
                byte = self.byte()?;
            }
            self.line_feed()?;
        }
    }

    fn step(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        loop {
            match self.state {
                State::Size => {
                    let size = self.size()?;
                    if size == 0 {
                        self.trailers()?;
                        self.state = State::Done;
                    } else {
                        let allowed = size.saturating_mul(2).saturating_add(16);
                        self.overhead = self.overhead.saturating_sub(allowed);
                        self.state = State::Data(size);
                    }
                }
                State::Data(left) => {
                    let most = left.min(buf.len());
                    let n = self.source.read(&mut buf[..most])?;
                    if n == 0 {
                        return Err(Error::new(
                            ErrorKind::UnexpectedEof,
                            "it ended before its last chunk",
                        ));
                    }
                    self.state = if n == left {
                        State::DataEnd
                    } else {
                        State::Data(left - n)
                    };
                    return Ok(n);
                }
                State::DataEnd => {
                    if self.byte()? != b'\r' {
                        return Err(invalid("one is longer than its size"));
                    }
                    self.line_feed()?;
                    self.state = State::Size;
                }
                State::Done => return Ok(0),
                State::Failed => return Err(invalid("an earlier one was not")),
            }
        }
    }

    fn fail(&mut self) {
        self.state = State::Failed;
        if let Some(give_up) = &self.give_up {
            give_up();
        }
    }
}

impl<R: Read> Read for ChunkedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let read = self.step(buf);
        match &read {
            // The caller reads again after this one.
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) if !matches!(self.state, State::Failed) => self.fail(),
            _ => {}
        }
        read
    }
}

impl<R: Read> Drop for ChunkedReader<R> {
    fn drop(&mut self) {
        if matches!(self.state, State::Done | State::Failed) {
            return;
        }
        // tripletrail (ent#281)
        let _unread = crate::UnreadBody::start();
        let mut buf = [0; 8 << 10];
        let started = std::time::Instant::now();
        loop {
            if started.elapsed() > LINGER {
                self.fail();
                return;
            }
            match self.read(&mut buf) {
                Ok(0) => return,
                Err(e) if e.kind() != ErrorKind::Interrupted => return,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// What `body` reads as, what is left of it after that, and how often it was given up.
    fn read(body: &[u8]) -> (IoResult<String>, usize, usize) {
        let given_up = Arc::new(AtomicUsize::new(0));
        let count = given_up.clone();
        let mut source = body;
        let mut reader = ChunkedReader::new(
            &mut source,
            Some(Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
            })),
        );
        let mut text = String::new();
        let result = reader.read_to_string(&mut text).map(|_| text);
        drop(reader);
        (result, source.len(), given_up.load(Ordering::Relaxed))
    }

    #[test]
    fn valid_bodies_are_read_to_their_end_and_no_further() {
        for (body, text) in [
            ("3\r\nhel\r\nb\r\nlo world!!!\r\n0\r\n\r\n", "hello world!!!"),
            ("0\r\n\r\n", ""),
            ("00\r\n\r\n", ""),
            ("000A\r\n0123456789\r\n0\r\n\r\n", "0123456789"),
            ("1  \r\na\r\n1;x\r\nb\r\n1 ; name=\"v\"\r\nc\r\n0;last\r\n\r\n", "abc"),
            ("1\r\na\r\n0\r\nDigest: x\r\nOther: y\r\n\r\n", "a"),
        ] {
            let (read, left, given_up) = read(format!("{body}GET /").as_bytes());
            assert_eq!((read.unwrap().as_str(), left, given_up), (text, 5, 0), "{body}");
        }
    }

    #[test]
    fn what_is_not_valid_is_refused_and_given_up_once() {
        for body in [
            "", "1", "X\r\n", "\r\n", "1X\r\na", "-1\r\n", "+1\r\na", "1\ra", "1\na", "1;x\na",
            "1 1\r\na", "1\r\nab\r\n0\r\n\r\n", "3\r\nab", "1\r\na\r\n", "1\r\na\r\n0\r\n",
            "1\r\na\r\n0\r\nx: y\n\r\n", "00000000000000001\r\na\r\n0\r\n\r\n",
        ] {
            let (read, _, given_up) = read(body.as_bytes());
            assert!(read.is_err(), "{:?}", body);
            assert_eq!(given_up, 1, "{body:?}");
        }
    }

    #[test]
    fn lines_have_a_limit() {
        let long = 64 << 10;
        for start in ["", "1", "1 ", "1;", "0\r\nx: "] {
            let fill = if start == "1 " { " " } else { "0" };
            let body = format!("{start}{}", fill.repeat(long));
            let (read, left, given_up) = read(body.as_bytes());
            assert_eq!(read.unwrap_err().kind(), ErrorKind::InvalidData, "{start}");
            assert!(left > long - OVERHEAD - 32, "{}: {}", start, left);
            assert_eq!(given_up, 1);
        }
        // Many small ones add up, while large chunks may each have some.
        let chunks = |size: usize, extension: usize, n: usize| {
            let chunk = format!("{size:x};{}\r\n{}\r\n", "x".repeat(extension), "a".repeat(size));
            format!("{}0\r\n\r\n", chunk.repeat(n))
        };
        assert!(read(chunks(1, 100, 1000).as_bytes()).0.is_err());
        assert_eq!(read(chunks(1, 10, 9000).as_bytes()).0.unwrap().len(), 9000);
        assert_eq!(read(chunks(100, 100, 1000).as_bytes()).0.unwrap().len(), 100_000);
    }

    #[test]
    fn an_unread_rest_is_dropped() {
        let mut source = &b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\nGET /"[..];
        let mut reader = ChunkedReader::new(&mut source, None);
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        reader.read_exact(&mut [0; 2]).unwrap();
        drop(reader);
        assert_eq!(source, b"GET /");
    }
}
