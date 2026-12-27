//! RDF that a client sends, read so that a client that leaves, a timeout or the query memory ends
//! the reading: the parsers know nothing of them.

use tripletrail::geo::cancel;
use tripletrail::oxigraph::io::RdfParser;
use tripletrail::oxigraph::model::Quad;

use crate::{HttpError, TIMED_OUT, stop};

/// How many quads go by between two looks at whether to go on.
const EVERY: usize = 4096;

/// Why reading a body ended before its end.
pub(crate) enum BodyError {
    /// It is not RDF of its format.
    Syntax(String),
    /// The request ended: its client left, or it ran out of time or memory.
    Ended(HttpError),
}

impl BodyError {
    /// The answer to it, `syntax` giving the one to a body that does not parse.
    pub(crate) fn answer(self, syntax: impl FnOnce(String) -> HttpError) -> HttpError {
        match self {
            Self::Syntax(message) => syntax(message),
            Self::Ended(answer) => answer,
        }
    }
}

/// Lets the JSON-LD parser look at whether to go on, as it converts a whole document in one step.
pub(crate) fn watch_parsers() {
    oxjsonld::set_stop_check(|| ended().is_some());
}

/// The answer to the request of this thread once it should end.
pub(crate) fn ended() -> Option<HttpError> {
    if let Some(answer) = stop::current().and_then(|request| request.error()) {
        return Some(answer);
    }
    // Which limit it was, the scope's owner says.
    cancel::stopped_now().then(|| HttpError(503, TIMED_OUT.to_owned()))
}

/// The quads of a reader that knows nothing of the request, looking at whether to go on.
pub(crate) fn watched(
    quads: impl Iterator<Item = Result<Quad, String>>,
) -> impl Iterator<Item = Result<Quad, BodyError>> {
    quads.enumerate().map(|(n, quad)| match quad {
        Ok(_)
            if n % EVERY == EVERY - 1
                && let Some(answer) = ended() =>
        {
            Err(BodyError::Ended(answer))
        }
        quad => quad.map_err(BodyError::Syntax),
    })
}

/// The quads of `body`. A JSON-LD body's remote contexts are not fetched.
pub(crate) fn quads(
    parser: RdfParser,
    body: &[u8],
) -> impl Iterator<Item = Result<Quad, BodyError>> {
    parser
        .for_slice(body)
        .with_document_loader(tripletrail::store::no_remote_context)
        .enumerate()
        .map(|(n, quad)| match quad {
            Ok(_)
                if n % EVERY == EVERY - 1
                    && let Some(answer) = ended() =>
            {
                Err(BodyError::Ended(answer))
            }
            Ok(quad) => Ok(quad),
            Err(e) => Err(match ended() {
                Some(answer) => BodyError::Ended(answer),
                None => BodyError::Syntax(e.to_string()),
            }),
        })
}
