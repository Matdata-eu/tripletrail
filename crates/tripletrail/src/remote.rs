//! `SERVICE <https://…>`: SPARQL 1.1 Federated Query against remote endpoints (#192).
//!
//! Off unless [`crate::Engine::with_remote_services`] gives an allowlist: a query may only call
//! endpoints whose IRI starts with one of its entries. Each call sends the SERVICE pattern as a
//! `SELECT *` query (POST, `application/sparql-query`), waits at most [`RemoteConfig::timeout`]
//! and no longer than the query it is for runs, reads at most [`RemoteConfig::max_bytes`] of answer, and can be cached for
//! [`RemoteConfig::cache_ttl`]. `SERVICE SILENT` and `SERVICE ?endpoint` (with the endpoint
//! bound by a `LATERAL` or a sub-query before it) are evaluated by the query engine around
//! these calls. [`RemoteConfig::calls`] limits how many run at once.

use crate::own_address::NoPlace;
pub use crate::own_address::OwnServer;
use oxigraph::model::Variable;
use oxigraph::sparql::QuerySolution;
use oxigraph::sparql::QuerySolutionIter;
use oxigraph::sparql::results::{
    QueryResultsFormat, QueryResultsParser, ReaderQueryResultsParserOutput,
};
use oxiri::Iri;
use spareval::ServiceRefused;
use spargebra::Query;
use spargebra::algebra::GraphPattern;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tripletrail_fx::remote::until_stopped;
use tripletrail_geo::cancel;

/// Which remote endpoints a query may call, and how.
#[derive(Clone, Debug)]
pub struct RemoteConfig {
    /// The endpoints that may be called (`https://query.wikidata.org/sparql`, or
    /// `https://data-interop.era.europa.eu/` for every endpoint under it): same scheme, host
    /// and port, and a path prefix on a `/` boundary. Empty: none.
    pub allow: Vec<String>,
    /// The longest one call may take, connecting and reading included.
    pub timeout: Duration,
    /// The largest answer read from one call; a larger one is an error.
    pub max_bytes: usize,
    /// How long an answer is reused for the same endpoint and query; zero to never reuse.
    pub cache_ttl: Duration,
    /// The server whose queries these are, if any: what a call to itself may do.
    pub own: Option<Arc<OwnServer>>,
    /// How many calls run at once: over every engine whose configuration is a clone of this one.
    pub calls: CallLimit,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            allow: Vec::new(),
            timeout: Duration::from_secs(30),
            max_bytes: 64 << 20,
            cache_ttl: Duration::ZERO,
            own: None,
            calls: CallLimit::default(),
        }
    }
}

/// How long a call waits for one of those that run to end.
const WAIT: Duration = Duration::from_secs(5);

/// How many calls run at once, and how many more wait for a turn; clones count together. The
/// default has no limit.
#[derive(Clone, Debug, Default)]
pub struct CallLimit(Option<Arc<Turns>>);

#[derive(Debug)]
struct Turns {
    running: usize,
    waiting: usize,
    /// The calls that run, and those that wait.
    now: Mutex<(usize, usize)>,
    ended: Condvar,
}

/// A call's turn, until it is dropped.
struct Turn(Option<Arc<Turns>>);

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(turns) = &self.0 {
            lock(&turns.now).0 -= 1;
            turns.ended.notify_one();
        }
    }
}

impl CallLimit {
    /// At most `running` calls at once, and `waiting` more that wait for a turn.
    pub fn at_most(running: usize, waiting: usize) -> Self {
        Self(Some(Arc::new(Turns {
            running,
            waiting,
            now: Mutex::default(),
            ended: Condvar::new(),
        })))
    }

    /// For a server with `threads` workers: `running` calls, by default a quarter of them, and as
    /// many waiting, as long as that leaves a worker free: a call to the server itself holds two.
    pub fn of_server(threads: usize, running: Option<usize>) -> Self {
        let running = running.unwrap_or(threads / 4).max(1);
        Self::at_most(
            running,
            running.min(threads.saturating_sub(2 * running + 1)),
        )
    }

    /// A turn, `None` when there is none within `wait` or the query has `stopped` before.
    fn take(&self, wait: Duration, stopped: impl Fn() -> bool) -> Option<Turn> {
        let Some(turns) = &self.0 else {
            return Some(Turn(None));
        };
        let until = Instant::now() + wait;
        let mut now = lock(&turns.now);
        if now.0 >= turns.running {
            if now.1 >= turns.waiting {
                return None;
            }
            now.1 += 1;
            while now.0 >= turns.running {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() || stopped() {
                    now.1 -= 1;
                    return None;
                }
                // A short step, so that a query that stops is seen.
                let step = left.min(Duration::from_millis(50));
                let (again, _) =
                    (turns.ended.wait_timeout(now, step)).unwrap_or_else(PoisonError::into_inner);
                now = again;
            }
            now.1 -= 1;
        }
        now.0 += 1;
        Some(Turn(Some(Arc::clone(turns))))
    }
}

/// Answers kept in the cache at most.
const CACHE_ENTRIES: usize = 256;
/// ureq 2's connect timeout, kept with ureq 3 (which has none by default).
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

type Answer = (
    Arc<[Variable]>,
    Arc<Vec<Vec<Option<oxigraph::model::Term>>>>,
);

/// Answers by (endpoint, query), with when they were fetched.
type Cache = HashMap<(String, String), (Instant, Answer)>;

/// The remote SERVICE caller (cheap to clone: the cache is shared).
#[derive(Clone)]
pub struct RemoteService {
    config: Arc<RemoteConfig>,
    /// The agents no call uses, with the connections they keep open. Each call has one of its own
    /// while it runs, as ending a call shuts its agent down.
    idle: Arc<Mutex<Vec<ureq::Agent>>>,
    cache: Arc<Mutex<Cache>>,
}

/// Agents kept for later calls at most.
const IDLE_AGENTS: usize = 16;

/// What an endpoint answered: the body of an error only in part.
struct Response {
    code: u16,
    media: String,
    body: Vec<u8>,
}

/// What a query says whose call got no turn ([`RemoteConfig::calls`]).
pub const TOO_MANY_CALLS: &str = "the server already makes as many calls to other endpoints as it may at once: try again shortly";

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error("{0}")]
    Failed(String),
    /// No turn for the call: the query ends, also under `SILENT`.
    #[error("{0}")]
    Busy(#[source] ServiceRefused),
}

impl RemoteService {
    pub fn new(config: RemoteConfig) -> Self {
        Self {
            config: Arc::new(config),
            idle: Arc::default(),
            cache: Arc::default(),
        }
    }

    fn new_agent(&self) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(self.config.timeout))
            .timeout_connect(Some(CONNECT_TIMEOUT))
            // A redirect could lead off the allowlist (to a host inside the network).
            .max_redirects(0)
            // An error status is read below, for the endpoint's reason.
            .http_status_as_error(false)
            // No proxy from the environment, as before ureq 3.
            .proxy(None)
            .user_agent(concat!("tripletrail/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    }

    /// Whether `endpoint` is on the allowlist: an entry with the same scheme, host and port
    /// whose path is a prefix of the endpoint's on a segment boundary. Endpoints with user
    /// info are never allowed.
    pub fn allows(&self, endpoint: &str) -> bool {
        tripletrail_fx::remote::allows(&self.config.allow, endpoint)
    }

    /// Evaluates `pattern` at `endpoint`.
    pub fn call(
        &self,
        endpoint: &str,
        pattern: &GraphPattern,
        base_iri: Option<&Iri<String>>,
    ) -> Result<QuerySolutionIter<'static>, RemoteError> {
        if !self.allows(endpoint) {
            return Err(blocked(crate::blocked::not_listed(endpoint)));
        }
        let query = Query::Select {
            dataset: None,
            pattern: pattern.clone(),
            base_iri: base_iri.cloned(),
        }
        .to_string();
        let key = (endpoint.to_owned(), query);
        let ttl = self.config.cache_ttl;
        if !ttl.is_zero() {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            match cache.get(&key) {
                Some((at, answer)) if at.elapsed() < ttl => return Ok(iter(answer.clone())),
                Some(_) => {
                    cache.remove(&key);
                }
                None => {}
            }
        }
        let answer = self.fetch(endpoint, &key.1)?;
        if !ttl.is_zero() {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() >= CACHE_ENTRIES {
                cache.retain(|_, (at, _)| at.elapsed() < ttl);
                if cache.len() >= CACHE_ENTRIES {
                    cache.clear();
                }
            }
            cache.insert(key, (Instant::now(), answer.clone()));
        }
        Ok(iter(answer))
    }

    fn fetch(&self, endpoint: &str, query: &str) -> Result<Answer, RemoteError> {
        let fail = |e: String| RemoteError::Failed(format!("SERVICE <{endpoint}>: {e}"));
        let limit = self.config.max_bytes;
        let agent = lock(&self.idle).pop().unwrap_or_else(|| self.new_agent());
        let (to, text) = (endpoint.to_owned(), query.to_owned());
        let (own, calls) = (self.config.own.clone(), self.config.calls.clone());
        // Gone once nobody waits for the answer.
        let asks = Arc::new(());
        let asked = Arc::downgrade(&asks);
        let response = until_stopped(&agent, move |agent| {
            // Both held until the answer is read.
            let _place = match &own {
                Some(own) => own.place_for(&to)?,
                None => None,
            };
            let _turn = calls
                .take(WAIT, || asked.strong_count() == 0)
                .ok_or_else(|| NoPlace::Busy(TOO_MANY_CALLS.to_owned()))?;
            Ok(post(agent, &to, &text, limit))
        })
        .map_err(|e| fail(e.to_string()))?
        .ok_or_else(|| fail("the query stopped".to_owned()))?;
        drop(asks);
        {
            let mut idle = lock(&self.idle);
            if idle.len() < IDLE_AGENTS {
                idle.push(agent);
            }
        }
        let response = match response {
            Ok(response) => response,
            Err(NoPlace::Path) => return Err(blocked(crate::blocked::own_address(endpoint))),
            Err(NoPlace::Busy(why)) => {
                let message = format!("SERVICE <{endpoint}>: {why}");
                return Err(RemoteError::Busy(ServiceRefused(message)));
            }
        };
        let Response { code, media, body } = response.map_err(fail)?;
        if code >= 400 {
            let text = String::from_utf8_lossy(&body);
            return Err(fail(format!("HTTP {code}: {}", text.trim())));
        }
        let format = QueryResultsFormat::from_media_type(&media)
            .ok_or_else(|| fail(format!("unsupported results format {media}")))?;
        if body.len() > limit {
            return Err(fail(format!("the answer is larger than {limit} bytes")));
        }
        match QueryResultsParser::from_format(format)
            .for_reader(body.as_slice())
            .map_err(|e| fail(e.to_string()))?
        {
            ReaderQueryResultsParserOutput::Solutions(solutions) => {
                let variables: Arc<[Variable]> = solutions.variables().into();
                let mut rows = Vec::new();
                for solution in solutions {
                    if cancel::stopped() {
                        return Err(fail("the query stopped".to_owned()));
                    }
                    let solution = solution.map_err(|e| fail(e.to_string()))?;
                    rows.push(variables.iter().map(|v| solution.get(v).cloned()).collect());
                }
                Ok((variables, Arc::new(rows)))
            }
            ReaderQueryResultsParserOutput::Boolean(_) => {
                Err(fail("the endpoint answered a boolean".to_owned()))
            }
        }
    }
}

/// The error of a call that isn't made, which `SERVICE SILENT` leaves out: so it is noted for the
/// answer's warning too.
fn blocked(message: String) -> RemoteError {
    tripletrail_geo::blocked_call(&message);
    RemoteError::Failed(message)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends `query` to `endpoint` and reads the answer: at most a byte more than `limit`, or the
/// start of an error's text.
fn post(
    agent: &ureq::Agent,
    endpoint: &str,
    query: &str,
    limit: usize,
) -> Result<Response, String> {
    let response = agent
        .post(endpoint)
        .header("Content-Type", "application/sparql-query")
        .header(
            "Accept",
            "application/sparql-results+json, application/sparql-results+xml;q=0.9, \
             text/tab-separated-values;q=0.8",
        )
        .send(query)
        .map_err(|e| e.to_string())?;
    let code = response.status().as_u16();
    let media = response
        .headers()
        .get("Content-Type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/sparql-results+xml")
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let mut body = Vec::new();
    let read = |most: u64, body: &mut Vec<u8>| {
        let reader = response.into_body().into_reader();
        reader.take(most).read_to_end(body)
    };
    if code >= 400 {
        // The status says enough when its text cannot be read.
        let _ = read(500, &mut body);
    } else {
        read(limit as u64 + 1, &mut body).map_err(|e| e.to_string())?;
    }
    Ok(Response { code, media, body })
}

fn iter((variables, rows): Answer) -> QuerySolutionIter<'static> {
    let vars = Arc::clone(&variables);
    QuerySolutionIter::new(
        variables,
        (0..rows.len()).map(move |i| Ok(QuerySolution::from((Arc::clone(&vars), rows[i].clone())))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_keeps_a_worker_without_a_call() {
        let of = |threads, running| {
            let limit = CallLimit::of_server(threads, running).0.unwrap();
            (limit.running, limit.waiting)
        };
        assert_eq!(
            [1, 2, 3, 4].map(|n| of(n, None)),
            [(1, 0), (1, 0), (1, 0), (1, 1)]
        );
        assert_eq!([8, 64].map(|n| of(n, None)), [(2, 2), (16, 16)]);
        // As the option has it, which may leave none.
        assert_eq!(
            [0, 3, 6, 9].map(|n| of(8, Some(n))),
            [(1, 1), (3, 1), (6, 0), (9, 0)]
        );
    }

    #[test]
    fn a_call_waits_for_a_turn_and_no_longer_than_it_may() {
        let limit = CallLimit::at_most(1, 1);
        let soon = Duration::from_millis(100);
        let first = limit.take(soon, || false).unwrap();
        assert!(limit.clone().take(soon, || false).is_none());
        std::thread::scope(|scope| {
            let waits = scope.spawn(|| limit.take(Duration::from_secs(30), || false).is_some());
            while lock(&limit.0.as_ref().unwrap().now).1 == 0 {
                std::thread::yield_now();
            }
            // No place to wait either.
            let started = Instant::now();
            assert!(limit.take(Duration::from_secs(30), || false).is_none());
            assert!(started.elapsed() < Duration::from_secs(10));
            drop(first);
            assert!(waits.join().unwrap());
        });
        assert_eq!(*lock(&limit.0.as_ref().unwrap().now), (0, 0));
        // A query that stops gives its place up.
        let _turn = limit.take(soon, || false).unwrap();
        assert!(limit.take(Duration::from_secs(30), || true).is_none());
        assert_eq!(lock(&limit.0.as_ref().unwrap().now).1, 0);
    }

    fn allows(entry: &str, endpoint: &str) -> bool {
        RemoteService::new(RemoteConfig {
            allow: vec![entry.to_owned()],
            ..RemoteConfig::default()
        })
        .allows(endpoint)
    }

    #[test]
    fn allowlist() {
        // Host-only entries cover that host only.
        assert!(allows("https://example.org", "https://example.org/sparql"));
        assert!(allows("https://example.org/", "https://example.org/sparql"));
        assert!(allows(
            "https://example.org",
            "https://EXAMPLE.org:443/sparql"
        ));
        assert!(!allows(
            "https://example.org",
            "https://example.org.evil.com/sparql"
        ));
        assert!(!allows(
            "https://example.org",
            "https://example.org@evil.com/sparql"
        ));
        assert!(!allows(
            "https://example.org",
            "https://user@example.org/sparql"
        ));
        assert!(!allows(
            "http://10.0.0.5:8080",
            "http://10.0.0.5:80801/sparql"
        ));
        assert!(allows(
            "http://10.0.0.5:8080",
            "http://10.0.0.5:8080/sparql"
        ));
        assert!(!allows("https://example.org", "http://example.org/sparql"));
        assert!(!allows(
            "https://example.org",
            "https://example.org:8443/sparql"
        ));
        // Paths match on segment boundaries, with or without a trailing slash.
        assert!(allows("https://example.org/kg", "https://example.org/kg"));
        assert!(allows(
            "https://example.org/kg",
            "https://example.org/kg/sparql"
        ));
        assert!(allows(
            "https://example.org/kg/",
            "https://example.org/kg/sparql"
        ));
        assert!(!allows(
            "https://example.org/kg",
            "https://example.org/kgx/sparql"
        ));
        assert!(!allows("https://example.org/kg/", "https://example.org/kg"));
        assert!(allows(
            "https://example.org/sparql",
            "https://example.org/sparql?default-graph-uri=x"
        ));
        // IPv6 and other schemes.
        assert!(allows("http://[::1]:7878", "http://[::1]:7878/kg/sparql"));
        assert!(!allows("http://[::1]:7878", "http://[::1]:7879/kg/sparql"));
        assert!(!allows("file:///etc", "file:///etc/passwd"));
        // Dot segments could leave the allowed path once the client normalises them.
        assert!(!allows(
            "https://host/public",
            "https://host/public/../private/sparql"
        ));
        assert!(!allows(
            "https://host/public",
            "https://host/public/%2E%2E/private"
        ));
        assert!(!allows(
            "https://host/public",
            "https://host/public/./sparql"
        ));
        assert!(!allows("https://host/public", "https://host/public/.%2e/x"));
        assert!(allows(
            "https://host/public",
            "https://host/public/..data/sparql"
        ));
    }
}
