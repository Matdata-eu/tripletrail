//! The lease in etcd v3 (#779, decision record 0012), through etcd's JSON gateway with `ureq`.
//!
//! Under the prefix `/tripletrail/failover/{name}/{dataset}/`, two keys:
//!
//! - `leader`: `{"node": URL, "epoch": n}`, created in a transaction only if absent and bound
//!   to an etcd lease that the holder keeps alive. When the holder stops renewing, etcd
//!   deletes the key once the lease's time to live has passed.
//! - `epoch`: the highest epoch given, written in the same transaction (and only if no one
//!   wrote it since it was read), and never bound to a lease: the epoch never goes back, even
//!   when no one holds the lease.
//!
//! Each call tries the endpoints in order and gives up on each after `timeout`, well within the
//! lease's time to live.

use super::{Epoch, LeaseBackend, next_epoch};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::Duration;
use tripletrail::geo::sync::LockUnpoisoned;
use ureq3 as ureq;

/// A cluster's lease in etcd, as one node (`node`, its dataset's URL) sees it.
pub struct EtcdLease {
    endpoints: Vec<String>,
    prefix: String,
    node: String,
    agent: ureq::Agent,
    /// The etcd lease the `leader` key is bound to, while this node holds it.
    lease: Mutex<Option<String>>,
}

impl EtcdLease {
    /// `endpoints`: etcd's client URLs (`http://etcd:2379`); `name`: the cluster's key
    /// (`--failover-name`); `dataset`: the dataset's name; `node`: this node's URL of the
    /// dataset.
    pub fn new(
        endpoints: &[String],
        name: &str,
        dataset: &str,
        node: &str,
        timeout: Duration,
    ) -> Result<Self, String> {
        if endpoints.is_empty() {
            return Err("--failover: give etcd's URL (http://etcd:2379)".to_owned());
        }
        for e in endpoints {
            if !(e.starts_with("http://") || e.starts_with("https://")) {
                return Err(format!(
                    "--failover {e}: give etcd's URL, as http://etcd:2379"
                ));
            }
        }
        if name.is_empty() || name.contains('/') {
            return Err(format!(
                "--failover-name {name:?}: give a name without a slash"
            ));
        }
        Ok(Self {
            endpoints: endpoints
                .iter()
                .map(|e| e.trim_end_matches('/').to_owned())
                .collect(),
            prefix: format!("/tripletrail/failover/{name}/{dataset}/"),
            node: node.to_owned(),
            agent: crate::http_config()
                .timeout_global(Some(timeout))
                .build()
                .into(),
            lease: Mutex::new(None),
        })
    }

    fn key(&self, name: &str) -> String {
        encode(format!("{}{name}", self.prefix).as_bytes())
    }

    /// POSTs `body` to `path` of the first endpoint that answers.
    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let mut last = String::new();
        for e in &self.endpoints {
            match self
                .agent
                .post(&format!("{e}{path}"))
                .header("Content-Type", "application/json")
                .send(body.to_string())
                .map_err(|e| e.to_string())
                .and_then(|mut r| r.body_mut().read_to_string().map_err(|e| e.to_string()))
                .and_then(|text| serde_json::from_str::<Value>(&text).map_err(|e| e.to_string()))
            {
                Ok(v) => return Ok(v),
                Err(err) => last = format!("{e}{path}: {err}"),
            }
        }
        Err(last)
    }

    /// The value of `key` and its `mod_revision` (0 when it is absent).
    fn read(&self, key: &str) -> Result<(Option<Vec<u8>>, u64), String> {
        let v = self.post("/v3/kv/range", &json!({ "key": self.key(key) }))?;
        let Some(kv) = v["kvs"].get(0) else {
            return Ok((None, 0));
        };
        let value = kv["value"].as_str().map(decode).transpose()?;
        Ok((value, number(&kv["mod_revision"])))
    }

    fn revoke(&self, id: &str) {
        let _ = self.post("/v3/lease/revoke", &json!({ "ID": id }));
    }
}

/// etcd's JSON gives 64-bit numbers as strings.
fn number(v: &Value) -> u64 {
    v.as_str()
        .and_then(|s| s.parse().ok())
        .or_else(|| v.as_u64())
        .unwrap_or(0)
}

impl LeaseBackend for EtcdLease {
    fn acquire(&self, ttl: Duration, at_least: Epoch) -> Option<Epoch> {
        let granted = self
            .post(
                "/v3/lease/grant",
                &json!({ "TTL": ttl.as_secs_f64().ceil().max(1.0) as u64 }),
            )
            .ok()?;
        let id = granted["ID"].as_str()?.to_owned();
        let taken = (|| -> Option<Epoch> {
            let (value, revision) = self.read("epoch").ok()?;
            let seen = value
                .and_then(|v| String::from_utf8(v).ok())
                .and_then(|v| v.trim().parse::<Epoch>().ok())
                .unwrap_or(0);
            let epoch = next_epoch(seen, Some(at_least));
            let leader = json!({ "node": self.node, "epoch": epoch }).to_string();
            // The epoch key unchanged since it was read: no one took an epoch meanwhile.
            let epoch_unchanged = if revision == 0 {
                json!({ "key": self.key("epoch"), "target": "CREATE", "create_revision": "0" })
            } else {
                json!({ "key": self.key("epoch"), "target": "MOD", "mod_revision": revision.to_string() })
            };
            let v = self
                .post(
                    "/v3/kv/txn",
                    &json!({
                        "compare": [
                            { "key": self.key("leader"), "target": "CREATE", "create_revision": "0" },
                            epoch_unchanged,
                        ],
                        "success": [
                            { "requestPut": { "key": self.key("leader"), "value": encode(leader.as_bytes()), "lease": id } },
                            { "requestPut": { "key": self.key("epoch"), "value": encode(epoch.to_string().as_bytes()) } },
                        ],
                    }),
                )
                .ok()?;
            (v["succeeded"] == true).then_some(epoch)
        })();
        match taken {
            Some(epoch) => {
                *self.lease.lock_unpoisoned() = Some(id);
                Some(epoch)
            }
            None => {
                self.revoke(&id);
                None
            }
        }
    }

    fn renew(&self, _epoch: Epoch) -> bool {
        let Some(id) = self.lease.lock_unpoisoned().clone() else {
            return false;
        };
        // A lease that ran out (or was revoked) answers without a time to live.
        self.post("/v3/lease/keepalive", &json!({ "ID": id }))
            .is_ok_and(|v| number(&v["result"]["TTL"]) > 0)
    }

    fn release(&self, _epoch: Epoch) {
        if let Some(id) = self.lease.lock_unpoisoned().take() {
            self.revoke(&id);
        }
    }

    fn holder(&self) -> Option<(String, Epoch)> {
        let (value, _) = self.read("leader").ok()?;
        let v: Value = serde_json::from_slice(&value?).ok()?;
        Some((v["node"].as_str()?.to_owned(), v["epoch"].as_u64()?))
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 (RFC 4648, with padding), as etcd's JSON gives keys and values.
fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = ALPHABET
            .iter()
            .position(|a| *a == c)
            .ok_or_else(|| format!("etcd answered a value that is not base64: {text:?}"))?;
        n = (n << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against etcd, when `TRIPLETRAIL_TEST_ETCD` gives its URL.
    #[test]
    fn a_lease_in_etcd() {
        let Ok(url) = std::env::var("TRIPLETRAIL_TEST_ETCD") else {
            return;
        };
        let name = format!("unit-{}", std::process::id());
        let node = |n: &str| {
            EtcdLease::new(
                std::slice::from_ref(&url),
                &name,
                "rail",
                n,
                Duration::from_millis(500),
            )
            .unwrap()
        };
        let (a, b) = (node("http://a/rail"), node("http://b/rail"));
        let ttl = Duration::from_secs(2);
        assert_eq!(a.acquire(ttl, 3), Some(3));
        assert_eq!(a.holder(), Some(("http://a/rail".to_owned(), 3)));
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
        // Not renewed, the lease runs out and etcd deletes the key.
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(b.holder(), None);
        assert!(!b.renew(4));
    }

    #[test]
    fn base64_as_etcd_gives_it() {
        assert_eq!(encode(b"/tt/x/leader"), "L3R0L3gvbGVhZGVy");
        assert_eq!(
            encode(b"{\"node\":\"a\",\"epoch\":1}"),
            "eyJub2RlIjoiYSIsImVwb2NoIjoxfQ=="
        );
        assert_eq!(encode(b"ab"), "YWI=");
        for s in ["", "a", "ab", "abc", "abcd", "{\"node\":\"a\",\"epoch\":1}"] {
            assert_eq!(decode(&encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert!(decode("not base64!").is_err());
    }
}
