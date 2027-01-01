//! What a `SERVICE` call may do at the address of the server that makes it (enterprise #376): ask
//! a dataset's query endpoint, and only so many at once, as the call waits for a worker of the
//! server while it holds one.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The server whose queries make the calls, as its calls could reach it.
#[derive(Debug)]
pub struct OwnServer {
    /// Where it listens.
    addresses: Vec<SocketAddr>,
    /// The names it is reached by, such as through a reverse proxy.
    names: Vec<String>,
    /// The path that the reverse proxy serves it under, without a slash at the end.
    base_path: String,
    /// The calls to itself that may run at once.
    most: usize,
    running: AtomicUsize,
}

/// A call to the server itself, while it runs.
#[derive(Debug)]
pub(crate) struct Place(Arc<OwnServer>);

/// Why a call to the server itself is not made.
#[derive(Debug)]
pub(crate) enum NoPlace {
    /// Its path is not that of a dataset's query endpoint.
    Path,
    /// As many run as may: the message.
    Busy(String),
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::AcqRel);
    }
}

impl OwnServer {
    /// A server that answers on `addresses` with `threads` workers, and behind a reverse proxy
    /// under `names` and `base_path`. `names` may have patterns (`*`, `.example.org`): they say
    /// nothing about one server, and are left out.
    pub fn new(
        addresses: Vec<SocketAddr>,
        names: &[String],
        base_path: &str,
        threads: usize,
    ) -> Self {
        Self {
            addresses,
            names: names
                .iter()
                .map(|n| n.trim().trim_end_matches('.').to_ascii_lowercase())
                .filter(|n| !n.is_empty() && n != "*" && !n.starts_with('.'))
                .collect(),
            base_path: base_path.to_owned(),
            // Each takes two workers, the one that waits and the one that answers; one worker is
            // left for the others.
            most: match threads {
                0 | 1 => 0,
                n => ((n - 1) / 2).max(1),
            },
            running: AtomicUsize::new(0),
        }
    }

    /// Lets a call to `endpoint` begin: `None` when that is another server, else a place, which
    /// the call holds while it runs; or why it can't.
    pub(crate) fn place_for(self: &Arc<Self>, endpoint: &str) -> Result<Option<Place>, NoPlace> {
        let Some((host, port, path)) = tripletrail_fx::remote::host_port_path(endpoint) else {
            return Ok(None);
        };
        let path = if self.listens_at(&host, port) {
            path.as_str()
        } else if self.is_named(&host, port) {
            // The proxy takes the base path off.
            path.strip_prefix(&self.base_path).unwrap_or(&path)
        } else {
            return Ok(None);
        };
        if !is_query_endpoint(path) {
            return Err(NoPlace::Path);
        }
        let free = self
            .running
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.most).then_some(n + 1)
            });
        match free {
            Ok(_) => Ok(Some(Place(Arc::clone(self)))),
            Err(_) => Err(NoPlace::Busy(format!(
                "this server takes at most {} at once of the calls to itself, as each holds two \
                 of its workers (--threads): try again later, or query the other dataset directly",
                self.most
            ))),
        }
    }

    /// Whether a connection to `host` and `port` arrives at this server.
    fn listens_at(&self, host: &str, port: u16) -> bool {
        let on_port: Vec<IpAddr> = self
            .addresses
            .iter()
            .filter(|a| a.port() == port)
            .map(|a| a.ip().to_canonical())
            .collect();
        // Only then is the name looked up.
        if on_port.is_empty() {
            return false;
        }
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let Ok(found) = (bare, port).to_socket_addrs() else {
            return false;
        };
        found
            .map(|a| a.ip().to_canonical())
            .any(|ip| on_port.iter().any(|own| reaches(ip, *own)))
    }

    /// Whether `host` is a name of this server, at a port that it or a proxy answers on.
    fn is_named(&self, host: &str, port: u16) -> bool {
        let host = host.trim_end_matches('.');
        (matches!(port, 80 | 443) || self.addresses.iter().any(|a| a.port() == port))
            && self.names.iter().any(|n| n.eq_ignore_ascii_case(host))
    }
}

/// Whether a connection to `ip` arrives at a listener on `own`.
fn reaches(ip: IpAddr, own: IpAddr) -> bool {
    // A connection to 0.0.0.0 or :: goes to this machine.
    let loops = ip.is_loopback() || ip.is_unspecified();
    if own.is_unspecified() {
        loops || is_of_this_machine(ip)
    } else {
        ip == own || (loops && own.is_loopback())
    }
}

/// Whether `ip` is an address of this machine: what it would send to `ip` leaves from `ip`.
/// Nothing is sent.
fn is_of_this_machine(ip: IpAddr) -> bool {
    let any: IpAddr = if ip.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    UdpSocket::bind((any, 0))
        .and_then(|socket| {
            socket.connect((ip, 9))?;
            socket.local_addr()
        })
        .is_ok_and(|from| from.ip() == ip)
}

/// Whether `path` is `/{dataset}/sparql` or `/{dataset}/query`, or one of these without the
/// dataset, as a server with one dataset has them.
fn is_query_endpoint(path: &str) -> bool {
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    let (dataset, service) = match path.split_once('/') {
        Some((dataset, service)) => (Some(dataset), service),
        None => (None, path),
    };
    let named = dataset.is_none_or(|d| {
        let d = d.to_ascii_lowercase();
        !d.is_empty() && !d.starts_with('$') && !d.starts_with("%24") && !d.contains("%2f")
    });
    named && matches!(service, "sparql" | "query")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(address: &str, threads: usize) -> Arc<OwnServer> {
        let names = ["kg.example.org", "*", ".example.com"].map(str::to_owned);
        Arc::new(OwnServer::new(
            vec![address.parse().unwrap()],
            &names,
            "/tt",
            threads,
        ))
    }

    /// Whether the call is known as one to the server itself, and may be made.
    fn may(own: &Arc<OwnServer>, endpoint: &str) -> Option<bool> {
        match own.place_for(endpoint) {
            Ok(None) => None,
            Ok(Some(_)) => Some(true),
            Err(NoPlace::Path) => Some(false),
            Err(NoPlace::Busy(e)) => panic!("{e}"),
        }
    }

    #[test]
    fn its_own_address_in_every_form() {
        for address in ["127.0.0.1:7878", "0.0.0.0:7878"] {
            let own = own(address, 4);
            for host in [
                "localhost",
                "LOCALHOST",
                "127.0.0.1",
                "127.1",
                "2130706433",
                "0x7f.0.0.1",
                "127.0.0.2",
                "0.0.0.0",
                "[::ffff:127.0.0.1]",
                "[::ffff:7f00:1]",
                "[::1]",
                "[::]",
                "[0:0:0:0:0:0:0:1]",
            ] {
                let at = |path: &str| may(&own, &format!("http://{host}:7878{path}"));
                assert_eq!(at("/$/datasets"), Some(false), "{address} {host}");
                assert_eq!(at("/kg/sparql"), Some(true), "{address} {host}");
            }
            // Another port is another server, and so is another machine.
            assert_eq!(may(&own, "http://localhost:7879/$/datasets"), None);
            assert_eq!(may(&own, "http://localhost/kg/update"), None);
            assert_eq!(may(&own, "http://192.0.2.1:7878/$/datasets"), None);
        }
        // Listening on one address, it isn't at the machine's others.
        let own = own("192.0.2.7:7878", 4);
        assert_eq!(may(&own, "http://192.0.2.7:7878/$/datasets"), Some(false));
        assert_eq!(may(&own, "http://127.0.0.1:7878/$/datasets"), None);
    }

    #[test]
    fn its_names() {
        let own = own("127.0.0.1:7878", 4);
        for (endpoint, expected) in [
            ("https://kg.example.org/$/datasets", Some(false)),
            ("https://KG.example.org./tt/$/datasets", Some(false)),
            ("https://kg.example.org/tt/kg/sparql", Some(true)),
            ("https://kg.example.org/kg/sparql", Some(true)),
            ("http://kg.example.org:7878/kg/update", Some(false)),
            // Something else on that machine, and names that are only under a pattern.
            ("https://kg.example.org:9000/other", None),
            ("https://a.example.com/other", None),
            ("https://query.wikidata.org/sparql", None),
        ] {
            assert_eq!(may(&own, endpoint), expected, "{endpoint}");
        }
    }

    #[test]
    fn query_endpoints() {
        for path in [
            "/kg/sparql",
            "/kg/query",
            "/sparql",
            "/query",
            "/a%20b/sparql",
        ] {
            assert!(is_query_endpoint(path), "{path}");
        }
        for path in [
            "",
            "/",
            "/kg",
            "/kg/",
            "/kg/update",
            "/kg/data",
            "/kg/sparql/",
            "/kg/api/sparql",
            "/$/sparql",
            "/%24/query",
            "//sparql",
            "/$/datasets",
            "/a%2Fb/sparql",
            "/update",
        ] {
            assert!(!is_query_endpoint(path), "{path}");
        }
    }

    #[test]
    fn places() {
        for (threads, most) in [(1, 0), (2, 1), (3, 1), (4, 1), (5, 2), (16, 7)] {
            let own = own("127.0.0.1:7878", threads);
            let ask = || own.place_for("http://localhost:7878/kg/sparql");
            let held: Vec<_> = (0..most).map(|_| ask().unwrap().unwrap()).collect();
            let Err(NoPlace::Busy(why)) = ask() else {
                panic!("a place beyond {most}");
            };
            assert!(why.contains(&format!("at most {most} at once")), "{why}");
            drop(held);
            assert_eq!(ask().is_ok(), most > 0);
        }
    }
}
