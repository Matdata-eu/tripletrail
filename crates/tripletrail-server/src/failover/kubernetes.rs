//! The lease in Kubernetes (#780, decision record 0012): a `coordination.k8s.io/v1` `Lease`
//! per dataset, named `{name}-{dataset}` (`--failover-name`), in the namespace of the server's
//! pod, read and written with `ureq` through the API server.
//!
//! - The holder is `spec.holderIdentity` (this node's URL of the dataset), its time to live
//!   `spec.leaseDurationSeconds`, and **the epoch is `spec.leaseTransitions`**, which
//!   TripleTrail raises on every acquire, also when the same node takes the lease again. It
//!   takes `max(leaseTransitions + 1, at_least)` ([`next_epoch`]), so a `Lease` that was deleted
//!   and made again does not make the epoch go back.
//! - Every change is a compare-and-swap: a `PUT` with the `resourceVersion` that was read, which
//!   the API server refuses (`409`) when someone else wrote the `Lease` in between.
//! - The API server does not let a lease run out: a member judges it by its own clock, as
//!   Kubernetes' own leader election does. A lease whose `resourceVersion` has not changed for
//!   `leaseDurationSeconds` since this member first saw it has run out. The holder renews it
//!   every `renew_every`, which changes the version. So the wall clocks of the members and the
//!   API server do not matter, and a member that just started waits one time to live before it
//!   takes a lease that someone holds.
//! - Releasing clears `holderIdentity`; the `Lease` stays, with its epoch.
//! - In a pod, the holder also labels its own pod `tripletrail.eu/leader-{dataset}: "true"`
//!   while it holds the lease, and takes the label off when it no longer does (also at start,
//!   after a crash), so that a `Service` can send the dataset's writes to its leader. A member
//!   that cannot reach the API server keeps a stale label until it can, but it takes no writes
//!   past its lease's deadline either way.
//!
//! In a pod, the API server, the service account's token (read again for each call, as
//! Kubernetes rotates it) and its CA come from the pod's environment and
//! `/var/run/secrets/kubernetes.io/serviceaccount/` (`--failover kubernetes`). For a test, or
//! outside the cluster, `--failover kubernetes+http://127.0.0.1:8001/NAMESPACE` reaches the
//! API through `kubectl proxy`, which adds the credentials.

use super::{Epoch, LeaseBackend, next_epoch};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tripletrail::geo::sync::LockUnpoisoned;
use ureq3 as ureq;

/// Where a pod finds its service account.
const SERVICE_ACCOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

/// Whether `--failover` names the Kubernetes backend rather than etcd.
pub fn is_kubernetes(url: &str) -> bool {
    url == "kubernetes" || url.starts_with("kubernetes+")
}

/// A cluster's lease in Kubernetes, as one node (`node`, its dataset's URL) sees it.
pub struct KubernetesLease {
    /// The `Lease`'s URL, `…/apis/coordination.k8s.io/v1/namespaces/NS/leases/NAME`.
    url: String,
    /// Its collection's URL, to create it.
    collection: String,
    name: String,
    node: String,
    /// The service account's token, read for each call; none through `kubectl proxy`.
    token: Option<PathBuf>,
    agent: ureq::Agent,
    /// The lease this node holds: its epoch, the `Lease` as last written, and when the write
    /// that took or renewed it was sent.
    held: Mutex<Option<(Epoch, Value, Instant)>>,
    /// The `resourceVersion` last seen, and when it was first seen: a lease not renewed for its
    /// time to live since then has run out.
    seen: Mutex<Option<(String, Instant)>>,
    /// This node's pod, labelled while it holds the lease: its URL in the API, and whether it
    /// has the label (`None` before the first try).
    pod: Option<String>,
    label: String,
    labelled: Mutex<Option<bool>>,
}

impl KubernetesLease {
    /// `backend`: `kubernetes` in a pod, or `kubernetes+http://HOST:PORT/NAMESPACE` (through
    /// `kubectl proxy`); `name`: the cluster's name (`--failover-name`); `dataset`: the
    /// dataset's name; `node`: this node's URL of the dataset; `timeout`: of each call.
    pub fn new(
        backend: &str,
        name: &str,
        dataset: &str,
        node: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        let lease = format!("{name}-{dataset}");
        if !is_dns_subdomain(&lease) {
            return Err(format!(
                "--failover {backend}: the Lease of {dataset} would be named {lease:?}, which \
                 Kubernetes refuses: --failover-name and the dataset's name need lower-case \
                 letters, digits, '-' or '.', and must start and end with a letter or digit"
            ));
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            // The API server is reached directly, never through --outbound-proxy.
            .proxy(None);
        let (api, namespace, token, config, pod) = if backend == "kubernetes" {
            let host = std::env::var("KUBERNETES_SERVICE_HOST").map_err(|_| {
                "--failover kubernetes: KUBERNETES_SERVICE_HOST is not set: run in a pod, or \
                 give kubernetes+http://HOST:PORT/NAMESPACE (kubectl proxy)"
                    .to_owned()
            })?;
            let port =
                std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".to_owned());
            let host = if host.contains(':') {
                format!("[{host}]")
            } else {
                host
            };
            let dir = PathBuf::from(SERVICE_ACCOUNT);
            let namespace = std::fs::read_to_string(dir.join("namespace"))
                .map_err(|e| format!("--failover kubernetes: {SERVICE_ACCOUNT}/namespace: {e}"))?;
            let ca = std::fs::read(dir.join("ca.crt"))
                .map_err(|e| format!("--failover kubernetes: {SERVICE_ACCOUNT}/ca.crt: {e}"))?;
            let certs: Vec<_> = ureq::tls::parse_pem(&ca)
                .filter_map(|item| match item {
                    Ok(ureq::tls::PemItem::Certificate(c)) => Some(c),
                    _ => None,
                })
                .collect();
            if certs.is_empty() {
                return Err(format!(
                    "--failover kubernetes: {SERVICE_ACCOUNT}/ca.crt holds no certificate"
                ));
            }
            let config = config.tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::Specific(std::sync::Arc::new(certs)))
                    .build(),
            );
            // The pod's name: POD_NAME where the pod gives it (the Helm chart does), else its
            // host name, which is its name.
            let pod = ["POD_NAME", "HOSTNAME"]
                .iter()
                .find_map(|v| std::env::var(v).ok().filter(|h| is_dns_subdomain(h)));
            (
                format!("https://{host}:{port}"),
                namespace.trim().to_owned(),
                Some(dir.join("token")),
                config,
                pod,
            )
        } else {
            let rest = backend.strip_prefix("kubernetes+").unwrap_or(backend);
            let (scheme, rest) = rest
                .split_once("://")
                .filter(|(s, _)| *s == "http" || *s == "https")
                .ok_or_else(|| {
                    format!(
                        "--failover {backend}: give kubernetes (in a pod) or \
                         kubernetes+http://HOST:PORT/NAMESPACE"
                    )
                })?;
            let (host, namespace) = rest.split_once('/').unwrap_or((rest, ""));
            let namespace = namespace.trim_matches('/');
            let namespace = if namespace.is_empty() {
                "default"
            } else {
                namespace
            };
            (
                format!("{scheme}://{host}"),
                namespace.to_owned(),
                None,
                config,
                None,
            )
        };
        if !is_dns_label(&namespace) {
            return Err(format!(
                "--failover {backend}: {namespace:?} is not a namespace"
            ));
        }
        let collection = format!("{api}/apis/coordination.k8s.io/v1/namespaces/{namespace}/leases");
        let label = format!("tripletrail.eu/leader-{dataset}");
        if dataset.len() > 63 - "leader-".len() {
            return Err(format!(
                "--failover {backend}: the dataset's name {dataset:?} is too long for a \
                 Kubernetes label (at most 56 characters)"
            ));
        }
        Ok(Self {
            pod: pod.map(|p| format!("{api}/api/v1/namespaces/{namespace}/pods/{p}")),
            label,
            labelled: Mutex::new(None),
            url: format!("{collection}/{lease}"),
            collection,
            name: lease,
            node: node.to_owned(),
            token,
            agent: config.build().into(),
            held: Mutex::new(None),
            seen: Mutex::new(None),
        })
    }

    fn bearer(&self) -> Result<Option<String>, String> {
        self.token
            .as_ref()
            .map(|path| {
                std::fs::read_to_string(path)
                    .map(|t| format!("Bearer {}", t.trim()))
                    .map_err(|e| format!("{}: {e}", path.display()))
            })
            .transpose()
    }

    /// Sends `method` to `url` with `body`, and gives the status and the answer's JSON.
    fn call(&self, method: &str, url: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
        self.call_as(method, url, body, "application/json")
    }

    /// [`Self::call`], with the body's content type.
    fn call_as(
        &self,
        method: &str,
        url: &str,
        body: Option<&Value>,
        content_type: &str,
    ) -> Result<(u16, Value), String> {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(url)
            .header("Accept", "application/json");
        if let Some(bearer) = self.bearer()? {
            request = request.header("Authorization", bearer);
        }
        let response = match body {
            Some(body) => self.agent.run(
                request
                    .header("Content-Type", content_type)
                    .body(body.to_string())
                    .map_err(|e| e.to_string())?,
            ),
            None => self.agent.run(request.body(()).map_err(|e| e.to_string())?),
        };
        let mut response = response.map_err(|e| format!("{method} {url}: {e}"))?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("{method} {url}: {e}"))?;
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Ok((status, value))
    }

    /// The `Lease`, `None` when there is none yet.
    fn get(&self) -> Result<Option<Value>, String> {
        match self.call("GET", &self.url, None)? {
            (200, lease) => Ok(Some(lease)),
            (404, _) => Ok(None),
            (status, v) => Err(format!("GET {}: {status} {}", self.url, v["message"])),
        }
    }

    /// The holder of `lease` and its epoch, unless it holds none or its lease ran out: not
    /// renewed (the `resourceVersion` unchanged) for its time to live since this node first
    /// saw that version.
    fn live_holder(&self, lease: &Value) -> Option<(String, Epoch)> {
        let version = lease["metadata"]["resourceVersion"]
            .as_str()
            .unwrap_or_default();
        let now = Instant::now();
        let first_seen = {
            let mut seen = self.seen.lock_unpoisoned();
            match &*seen {
                Some((v, at)) if v == version => *at,
                _ => {
                    *seen = Some((version.to_owned(), now));
                    now
                }
            }
        };
        let spec = &lease["spec"];
        let holder = spec["holderIdentity"].as_str().filter(|h| !h.is_empty())?;
        let ttl = Duration::from_secs(spec["leaseDurationSeconds"].as_u64().unwrap_or(0));
        (now.duration_since(first_seen) < ttl).then(|| (holder.to_owned(), epoch_of(lease)))
    }

    /// Writes `lease` (with the `resourceVersion` it was read at) and keeps the answer as the
    /// lease this node holds at `epoch`, taken or renewed at `sent`. `false` when the API
    /// server refused it, as someone else wrote the `Lease` in between.
    fn put(&self, lease: &Value, epoch: Epoch, sent: Instant) -> bool {
        match self.call("PUT", &self.url, Some(lease)) {
            Ok((200, written)) => {
                self.saw(&written);
                *self.held.lock_unpoisoned() = Some((epoch, written, sent));
                true
            }
            _ => false,
        }
    }

    /// Labels this node's pod as the leader of the dataset, or takes the label off, unless it
    /// already is so.
    fn mark(&self, leader: bool) {
        let Some(pod) = &self.pod else {
            return;
        };
        let mut labelled = self.labelled.lock_unpoisoned();
        if *labelled == Some(leader) {
            return;
        }
        let value = if leader { json!("true") } else { Value::Null };
        let patch = json!({ "metadata": { "labels": { self.label.clone(): value } } });
        match self.call_as("PATCH", pod, Some(&patch), "application/merge-patch+json") {
            Ok((200, _)) => *labelled = Some(leader),
            Ok((status, v)) => eprintln!(
                "tripletrail: --failover: cannot {} the label {} of this pod: {status} {}",
                if leader { "set" } else { "take off" },
                self.label,
                v["message"]
            ),
            Err(e) => eprintln!("tripletrail: --failover: {e}"),
        }
    }

    /// Notes the version this node wrote itself, as seen now.
    fn saw(&self, written: &Value) {
        if let Some(v) = written["metadata"]["resourceVersion"].as_str() {
            *self.seen.lock_unpoisoned() = Some((v.to_owned(), Instant::now()));
        }
    }
}

/// The epoch of a `Lease`: its `leaseTransitions`.
fn epoch_of(lease: &Value) -> Epoch {
    lease["spec"]["leaseTransitions"].as_u64().unwrap_or(0)
}

/// Now, as Kubernetes writes a `MicroTime`: `2026-12-04T10:00:00.123000Z`.
fn micro_time() -> String {
    crate::admin::rfc3339(SystemTime::now()).replace('Z', "000Z")
}

/// A DNS subdomain name (RFC 1123), as Kubernetes wants the name of a `Lease`.
fn is_dns_subdomain(name: &str) -> bool {
    name.len() <= 253 && name.split('.').all(is_dns_label)
}

/// A DNS label (RFC 1123), as Kubernetes wants the name of a namespace.
fn is_dns_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && bytes[0] != b'-'
        && bytes[bytes.len() - 1] != b'-'
}

impl LeaseBackend for KubernetesLease {
    fn acquire(&self, ttl: Duration, at_least: Epoch) -> Option<Epoch> {
        let seconds = ttl.as_secs_f64().ceil().max(1.0) as u64;
        let sent = Instant::now();
        let now = micro_time();
        match self.get().ok()? {
            None => {
                let epoch = next_epoch(0, Some(at_least));
                let lease = json!({
                    "apiVersion": "coordination.k8s.io/v1",
                    "kind": "Lease",
                    "metadata": { "name": self.name },
                    "spec": {
                        "holderIdentity": self.node,
                        "leaseDurationSeconds": seconds,
                        "acquireTime": now,
                        "renewTime": now,
                        "leaseTransitions": epoch,
                    },
                });
                // A `Lease` another node made meanwhile answers 409.
                match self.call("POST", &self.collection, Some(&lease)) {
                    Ok((201 | 200, written)) => {
                        self.saw(&written);
                        *self.held.lock_unpoisoned() = Some((epoch, written, sent));
                        self.mark(true);
                        Some(epoch)
                    }
                    _ => None,
                }
            }
            Some(mut lease) => {
                if self.live_holder(&lease).is_some() {
                    return None;
                }
                let epoch = next_epoch(epoch_of(&lease), Some(at_least));
                lease["spec"] = json!({
                    "holderIdentity": self.node,
                    "leaseDurationSeconds": seconds,
                    "acquireTime": now,
                    "renewTime": now,
                    "leaseTransitions": epoch,
                });
                let taken = self.put(&lease, epoch, sent);
                if taken {
                    self.mark(true);
                }
                taken.then_some(epoch)
            }
        }
    }

    fn renew(&self, epoch: Epoch) -> bool {
        let renewed = self.renew_lease(epoch);
        self.mark(renewed);
        renewed
    }

    fn release(&self, epoch: Epoch) {
        self.release_lease(epoch);
        if self.held.lock_unpoisoned().is_none() {
            self.mark(false);
        }
    }

    fn holder(&self) -> Option<(String, Epoch)> {
        // A label left by a run that ended without taking it off goes, as does one whose
        // lease this node lost.
        if self.held.lock_unpoisoned().is_none() {
            self.mark(false);
        }
        let lease = self.get().ok()??;
        self.live_holder(&lease)
    }
}

impl KubernetesLease {
    fn renew_lease(&self, epoch: Epoch) -> bool {
        let Some((held, mut lease, renewed)) = self.held.lock_unpoisoned().clone() else {
            return false;
        };
        let ttl = Duration::from_secs(lease["spec"]["leaseDurationSeconds"].as_u64().unwrap_or(0));
        // Past its time to live, another node may have taken it: as etcd does, a lease that
        // ran out is not renewed.
        if held != epoch || renewed.elapsed() >= ttl {
            self.held.lock_unpoisoned().take();
            return false;
        }
        let sent = Instant::now();
        lease["spec"]["renewTime"] = json!(micro_time());
        if self.put(&lease, epoch, sent) {
            return true;
        }
        // Written by someone else (a label, an annotation): renew what is there if this node
        // still holds it at `epoch`.
        match self.get() {
            Ok(Some(mut now))
                if now["spec"]["holderIdentity"].as_str() == Some(&self.node)
                    && epoch_of(&now) == epoch =>
            {
                now["spec"]["renewTime"] = json!(micro_time());
                self.put(&now, epoch, sent)
            }
            Ok(_) => {
                self.held.lock_unpoisoned().take();
                false
            }
            Err(_) => false,
        }
    }

    fn release_lease(&self, epoch: Epoch) {
        let Some((held, mut lease, _)) = self.held.lock_unpoisoned().take() else {
            return;
        };
        if held != epoch {
            return;
        }
        lease["spec"]["holderIdentity"] = Value::Null;
        lease["spec"]["acquireTime"] = Value::Null;
        lease["spec"]["renewTime"] = Value::Null;
        // A release that fails leaves the lease to run out.
        let _ = self.call("PUT", &self.url, Some(&lease));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(url: &str, name: &str, node: &str) -> KubernetesLease {
        KubernetesLease::new(url, name, "rail", node, Duration::from_millis(2000)).unwrap()
    }

    /// The lease's rules, against the API server that `url` reaches.
    fn a_lease(url: &str, name: &str) {
        let (a, b) = (
            lease(url, name, "http://a/rail"),
            lease(url, name, "http://b/rail"),
        );
        let ttl = Duration::from_secs(2);
        assert_eq!(a.holder(), None);
        assert_eq!(a.acquire(ttl, 3), Some(3));
        assert_eq!(a.holder(), Some(("http://a/rail".to_owned(), 3)));
        assert_eq!(b.holder(), Some(("http://a/rail".to_owned(), 3)));
        for _ in 0..5 {
            assert!(a.renew(3));
        }
        assert_eq!(b.acquire(ttl, 1), None);
        assert!(!b.renew(3));
        a.release(3);
        assert!(!a.renew(3));
        assert_eq!(a.holder(), None);
        // The epoch never goes back: b asks for 1 and gets 4.
        assert_eq!(b.acquire(ttl, 1), Some(4));
        // a sees b's lease; not renewed, it runs out for a after the time to live, and a
        // takes it at the next epoch. b, which did not renew in time, cannot renew it.
        assert_eq!(a.holder(), Some(("http://b/rail".to_owned(), 4)));
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(a.acquire(ttl, 0), None);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(a.holder(), None);
        assert_eq!(a.acquire(ttl, 0), Some(5));
        assert!(!b.renew(4));
        assert_eq!(b.holder(), Some(("http://a/rail".to_owned(), 5)));
        // A Lease deleted and made again starts its transitions at 0: asked for 6, the next
        // holder still goes on from there.
        a.release(5);
        let (status, _) = a.call("DELETE", &a.url, None).unwrap();
        assert_eq!(status, 200);
        assert_eq!(b.acquire(ttl, 6), Some(6));
        b.release(6);
        let _ = b.call("DELETE", &b.url, None);
    }

    /// Against a Kubernetes API server, when `TRIPLETRAIL_TEST_KUBERNETES` gives its URL as
    /// `kubectl proxy` serves it (`http://127.0.0.1:8001/NAMESPACE`): CI runs it on kind.
    #[test]
    fn a_lease_in_kubernetes() {
        let Ok(url) = std::env::var("TRIPLETRAIL_TEST_KUBERNETES") else {
            return;
        };
        a_lease(
            &format!("kubernetes+{url}"),
            &format!("unit-{}", std::process::id()),
        );
    }

    /// Against [`FakeApi`], the part of the API server the lease uses.
    #[test]
    fn a_lease_in_a_fake_api_server() {
        let api = FakeApi::start();
        a_lease(&format!("kubernetes+{}/ns", api.url), "unit");
    }

    /// The holder's pod is labelled while it holds the lease.
    #[test]
    fn the_holder_labels_its_pod() {
        let api = FakeApi::start();
        let in_pod = |node: &str, pod: &str| {
            let mut l = lease(&format!("kubernetes+{}/ns", api.url), "label", node);
            l.pod = Some(format!("{}/api/v1/namespaces/ns/pods/{pod}", api.url));
            l
        };
        let labels = |pod: &str| {
            let (_, v) = lease(&format!("kubernetes+{}/ns", api.url), "x", "n")
                .call(
                    "GET",
                    &format!("{}/api/v1/namespaces/ns/pods/{pod}", api.url),
                    None,
                )
                .unwrap();
            v["metadata"]["labels"].clone()
        };
        let (a, b) = (
            in_pod("http://a/rail", "a-0"),
            in_pod("http://b/rail", "b-1"),
        );
        let ttl = Duration::from_secs(2);
        assert_eq!(a.acquire(ttl, 1), Some(1));
        assert_eq!(labels("a-0"), json!({"tripletrail.eu/leader-rail": "true"}));
        assert_eq!(b.holder(), Some(("http://a/rail".to_owned(), 1)));
        assert_eq!(labels("b-1"), json!({}));
        a.release(1);
        assert_eq!(labels("a-0"), json!({}));
        assert_eq!(b.acquire(ttl, 0), Some(2));
        assert_eq!(labels("b-1"), json!({"tripletrail.eu/leader-rail": "true"}));
        // b lets its lease run out: its next renew fails, and takes the label off.
        std::thread::sleep(Duration::from_millis(2100));
        assert!(!b.renew(2));
        assert_eq!(labels("b-1"), json!({}));
    }

    #[test]
    fn names_kubernetes_takes() {
        let ok = |name: &str| {
            KubernetesLease::new(
                "kubernetes+http://k:1/ns",
                name,
                "rail",
                "n",
                Duration::from_secs(1),
            )
            .is_ok()
        };
        assert!(ok("tripletrail"));
        assert!(ok("a.b-c"));
        assert!(!ok("Tripletrail"));
        assert!(!ok("trip_letrail"));
        assert!(
            KubernetesLease::new(
                "kubernetes+http://k:1/ns",
                "tt",
                "Rail",
                "n",
                Duration::from_secs(1)
            )
            .is_err()
        );
        assert!(
            KubernetesLease::new(
                "kubernetes+http://k:1/NS",
                "tt",
                "rail",
                "n",
                Duration::from_secs(1)
            )
            .is_err()
        );
        assert!(
            KubernetesLease::new(
                "kubernetes+ftp://k:1",
                "tt",
                "rail",
                "n",
                Duration::from_secs(1)
            )
            .is_err()
        );
        let a = KubernetesLease::new(
            "kubernetes+http://k:1",
            "tt",
            "rail",
            "n",
            Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(
            a.url,
            "http://k:1/apis/coordination.k8s.io/v1/namespaces/default/leases/tt-rail"
        );
        assert!(is_kubernetes("kubernetes"));
        assert!(is_kubernetes("kubernetes+http://127.0.0.1:8001"));
        assert!(!is_kubernetes("http://etcd:2379"));
        assert!(micro_time().ends_with("000Z"));
        assert_eq!(micro_time().len(), "2026-12-04T10:00:00.123000Z".len());
    }

    /// The `Lease` part of an API server: one collection, GET, POST (409 when it exists), PUT
    /// (409 on another `resourceVersion`), DELETE.
    struct FakeApi {
        url: String,
        server: std::sync::Arc<tiny_http::Server>,
    }

    impl FakeApi {
        fn start() -> Self {
            let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
            let url = format!("http://{}", server.server_addr().to_ip().unwrap());
            let serving = std::sync::Arc::clone(&server);
            std::thread::spawn(move || {
                let mut leases: std::collections::HashMap<String, Value> = Default::default();
                let mut pods: std::collections::HashMap<String, Value> = Default::default();
                let mut version = 0u64;
                for mut request in serving.incoming_requests() {
                    let path = request.url().to_owned();
                    let mut body = String::new();
                    let _ = request.as_reader().read_to_string(&mut body);
                    let sent: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    if let Some(pod) = path.strip_prefix("/api/v1/namespaces/ns/pods/") {
                        let p = pods
                            .entry(pod.to_owned())
                            .or_insert_with(|| json!({"metadata": {"labels": {}}}));
                        if request.method().as_str() == "PATCH"
                            && let Some(labels) = sent["metadata"]["labels"].as_object()
                        {
                            for (k, v) in labels {
                                if v.is_null() {
                                    p["metadata"]["labels"].as_object_mut().map(|l| l.remove(k));
                                } else {
                                    p["metadata"]["labels"][k] = v.clone();
                                }
                            }
                        }
                        let answer = p.to_string();
                        let _ = request.respond(tiny_http::Response::from_string(answer));
                        continue;
                    }
                    let prefix = "/apis/coordination.k8s.io/v1/namespaces/ns/leases";
                    let name = path
                        .strip_prefix(prefix)
                        .map(|n| n.trim_start_matches('/').to_owned());
                    let (status, answer) = match (request.method().as_str(), name.as_deref()) {
                        (_, None) => (404, json!({"message": "not found"})),
                        ("GET", Some(n)) => match leases.get(n) {
                            Some(l) => (200, l.clone()),
                            None => (404, json!({"message": "not found"})),
                        },
                        ("POST", Some("")) => {
                            let n = sent["metadata"]["name"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned();
                            match leases.entry(n) {
                                std::collections::hash_map::Entry::Occupied(_) => {
                                    (409, json!({"message": "already exists"}))
                                }
                                std::collections::hash_map::Entry::Vacant(e) => {
                                    version += 1;
                                    let mut l = sent.clone();
                                    l["metadata"]["resourceVersion"] = json!(version.to_string());
                                    e.insert(l.clone());
                                    (201, l)
                                }
                            }
                        }
                        ("PUT", Some(n)) => match leases.get(n) {
                            Some(l)
                                if l["metadata"]["resourceVersion"]
                                    == sent["metadata"]["resourceVersion"] =>
                            {
                                version += 1;
                                let mut l = sent.clone();
                                // As the API server does, a null field is left out.
                                if let Some(spec) = l["spec"].as_object_mut() {
                                    spec.retain(|_, v| !v.is_null());
                                }
                                l["metadata"]["resourceVersion"] = json!(version.to_string());
                                leases.insert(n.to_owned(), l.clone());
                                (200, l)
                            }
                            Some(_) => (409, json!({"message": "conflict"})),
                            None => (404, json!({"message": "not found"})),
                        },
                        ("DELETE", Some(n)) => match leases.remove(n) {
                            Some(_) => (200, json!({"status": "Success"})),
                            None => (404, json!({"message": "not found"})),
                        },
                        _ => (405, json!({"message": "method not allowed"})),
                    };
                    let _ = request.respond(
                        tiny_http::Response::from_string(answer.to_string())
                            .with_status_code(status),
                    );
                }
            });
            Self { url, server }
        }
    }

    impl Drop for FakeApi {
        fn drop(&mut self) {
            self.server.unblock();
        }
    }
}
