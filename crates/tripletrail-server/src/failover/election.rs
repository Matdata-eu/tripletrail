//! Electing a leader (#779, decision record 0012, decisions 2, 4 and 5).
//!
//! Every member of a cluster runs, for each dataset, a loop that looks at the lease every
//! `renew_every`. While the lease is held (by this member or another), nothing happens. When it
//! is free, a member runs for leader only when:
//!
//! - it reaches at least `members - N` members, itself included (N = `--sync-replicas`): every
//!   acknowledged write is held by the leader and N replicas, so any `members - N` members
//!   include one that holds it;
//! - of those, none is further along on its timeline, and none has seen a higher epoch.
//!
//! It then takes the lease with an epoch above every one it has seen, and a follower is
//! promoted (the existing promotion, at that epoch); a leader that had lost its lease takes it
//! again. A member that finds another member with another member list stops running for
//! leader, and says why in `/$/replication/{name}` (`failover.error`).

use super::{Epoch, Lease, LeaseBackend, Timing};
use crate::State;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tripletrail::geo::sync::LockUnpoisoned;
use ureq3 as ureq;

/// A dataset's cluster, as this member takes part in it.
pub(crate) struct Member {
    /// The dataset's URL on this member (`--node-url` and the dataset's name).
    pub(crate) node: String,
    /// Every member's URL of the dataset, sorted, this one's included.
    pub(crate) members: Vec<String>,
    /// A hash of `members`: the same on every member.
    pub(crate) hash: String,
    pub(crate) backend: Arc<dyn LeaseBackend>,
    pub(crate) timing: Timing,
    /// The admin token of the other members.
    token: Option<String>,
    agent: ureq::Agent,
    /// What this member is doing about the lease, for the status.
    pub(crate) doing: Mutex<&'static str>,
    /// Why it stopped running for leader, if it did.
    pub(crate) error: Mutex<Option<String>>,
}

/// The hash of a member list: the first 16 hex digits of the SHA-256 of the sorted URLs, one
/// a line.
pub(crate) fn members_hash(members: &[String]) -> String {
    let digest = Sha256::digest(members.join("\n").as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

impl Member {
    pub(crate) fn new(
        node: String,
        others: &[String],
        backend: Arc<dyn LeaseBackend>,
        timing: Timing,
        token: Option<String>,
    ) -> Self {
        let mut members: Vec<String> = others
            .iter()
            .map(|u| u.trim_end_matches('/').to_owned())
            .chain([node.clone()])
            .collect();
        members.sort();
        members.dedup();
        let hash = members_hash(&members);
        Self {
            node,
            members,
            hash,
            backend,
            timing,
            token,
            agent: crate::http_config()
                .timeout_global(Some(timing.renew_every.max(Duration::from_millis(500))))
                .build()
                .into(),
            doing: Mutex::new("starting"),
            error: Mutex::new(None),
        }
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "node": self.node,
            "members": self.members,
            "membersHash": self.hash,
            "state": *self.doing.lock_unpoisoned(),
            "holder": self.backend.holder().map(|(node, epoch)| json!({ "node": node, "epoch": epoch })),
            "error": *self.error.lock_unpoisoned(),
        })
    }

    /// `/$/replication/{dataset}` of each other member: `None` for one that does not answer.
    fn poll(&self) -> Vec<(String, Option<Value>)> {
        self.members
            .iter()
            .filter(|m| **m != self.node)
            .map(|m| {
                let answer = m.rsplit_once('/').and_then(|(base, dataset)| {
                    let mut request = self.agent.get(&format!("{base}/$/replication/{dataset}"));
                    if let Some(t) = &self.token {
                        request = request.header("Authorization", &format!("Bearer {t}"));
                    }
                    let mut r = request.call().ok()?;
                    serde_json::from_str::<Value>(&r.body_mut().read_to_string().ok()?).ok()
                });
                (m.clone(), answer)
            })
            .collect()
    }

    /// A member list that differs from this one's, among the members that answer.
    pub(crate) fn check_members(&self) -> Result<(), String> {
        for (m, answer) in self.poll() {
            if let Some(v) = answer
                && let Some(theirs) = v["failover"]["membersHash"].as_str()
                && theirs != self.hash
            {
                return Err(format!(
                    "{m} has another member list ({}) than this member ({}): give every member the same --node-url and --follow URLs",
                    v["failover"]["members"],
                    json!(self.members)
                ));
            }
        }
        Ok(())
    }
}

/// Where a member stands, as its `/$/replication/{name}` (or this member's own state) says.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Standing {
    pub(crate) timeline: String,
    pub(crate) generation: u64,
    pub(crate) offset: u64,
    pub(crate) epoch: Epoch,
}

impl Standing {
    /// From another member's `/$/replication/{name}`: a follower's position on the timeline
    /// it follows, a leader's on its own; `None` for a follower that has no copy yet.
    pub(crate) fn of(v: &Value) -> Option<Self> {
        let epoch = v["epoch"].as_u64().unwrap_or(0);
        if v["role"] == "follower" {
            let f = &v["following"];
            let timeline = f["timeline"].as_str().filter(|t| !t.is_empty())?;
            return Some(Self {
                timeline: timeline.to_owned(),
                generation: f["generation"].as_u64()?,
                offset: f["offset"].as_u64()?,
                epoch,
            });
        }
        Some(Self {
            timeline: v["timeline"].as_str()?.to_owned(),
            generation: v["generation"].as_u64()?,
            offset: v["length"].as_u64()?,
            epoch,
        })
    }

    /// Whether `other` is further along than this: it has seen a higher epoch, or it is on
    /// the same timeline, further.
    pub(crate) fn behind(&self, other: &Standing) -> bool {
        other.epoch > self.epoch
            || (other.timeline == self.timeline
                && (other.generation, other.offset) > (self.generation, self.offset))
    }
}

/// One look at the lease of the dataset `name` (see the module's comment).
pub(crate) fn round(state: &Arc<State>, name: &str, member: &Member, sync_replicas: usize) {
    let set = |doing: &'static str| *member.doing.lock_unpoisoned() = doing;
    if crate::replication::lease(state, name).is_some_and(|l| l.valid()) {
        set("leader");
        return;
    }
    if *member.doing.lock_unpoisoned() == "leader" {
        eprintln!(
            "{name}: {} lost the lease (no renew reached the backend in time): it takes no writes",
            member.node
        );
    }
    if member.error.lock_unpoisoned().is_some() {
        set("stopped");
        return;
    }
    if member.backend.holder().is_some() {
        set(if crate::replication::is_follower(state, name) {
            "following"
        } else {
            "fenced"
        });
        return;
    }
    // The lease is free.
    let Some(me) = crate::replication::standing(state, name) else {
        set("no copy yet");
        return;
    };
    let answers = member.poll();
    let mut reachable = 1;
    let mut highest = me.epoch;
    for (m, answer) in &answers {
        let Some(v) = answer else { continue };
        if let Some(theirs) = v["failover"]["membersHash"].as_str()
            && theirs != member.hash
        {
            let why = format!(
                "{m} has another member list than this member: not running for leader (give every member the same --node-url and --follow URLs)"
            );
            eprintln!("{name}: {why}");
            *member.error.lock_unpoisoned() = Some(why);
            set("stopped");
            return;
        }
        reachable += 1;
        if let Some(other) = Standing::of(v) {
            highest = highest.max(other.epoch);
            if me.behind(&other) {
                set("behind another member");
                return;
            }
        }
    }
    if reachable < member.members.len().saturating_sub(sync_replicas) {
        set("waiting for a quorum");
        return;
    }
    let Some(lease) = Lease::acquire(Arc::clone(&member.backend), highest, member.timing) else {
        set("lost the election");
        return;
    };
    let lease = Arc::new(lease);
    match crate::replication::take_over(state, name, &lease) {
        Ok(()) => {
            lease.keep_renewing();
            set("leader");
            eprintln!(
                "{name}: {} elected the leader at epoch {} ({reachable} of {} members reached)",
                member.node,
                lease.epoch(),
                member.members.len()
            );
        }
        Err(e) => {
            lease.release();
            eprintln!("{name}: taking over as the leader failed: {e}");
            set("taking over failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(timeline: &str, generation: u64, offset: u64, epoch: Epoch) -> Standing {
        Standing {
            timeline: timeline.to_owned(),
            generation,
            offset,
            epoch,
        }
    }

    #[test]
    fn the_most_advanced_member_runs() {
        let me = at("t1", 1, 100, 2);
        assert!(me.behind(&at("t1", 1, 101, 2)));
        assert!(me.behind(&at("t1", 2, 0, 2)));
        assert!(!me.behind(&at("t1", 1, 100, 2)));
        assert!(!me.behind(&at("t1", 0, 900, 2)));
        // Another timeline says nothing of how far, but a higher epoch does.
        assert!(!me.behind(&at("t0", 9, 900, 2)));
        assert!(me.behind(&at("t0", 0, 0, 3)));
    }

    #[test]
    fn standings_from_the_replication_status() {
        let follower = json!({
            "role": "follower", "timeline": "own", "generation": 0, "length": 5, "epoch": 1,
            "following": { "timeline": "t1", "generation": 2, "offset": 30 },
        });
        assert_eq!(Standing::of(&follower), Some(at("t1", 2, 30, 1)));
        let copying = json!({ "role": "follower", "following": { "timeline": "" } });
        assert_eq!(Standing::of(&copying), None);
        let leader = json!({ "role": "leader", "timeline": "t1", "generation": 2, "length": 40, "epoch": 1 });
        assert_eq!(Standing::of(&leader), Some(at("t1", 2, 40, 1)));
    }

    #[test]
    fn every_member_has_the_same_hash() {
        let backend: Arc<dyn LeaseBackend> = Arc::new(crate::failover::TestLease::new("a"));
        let a = Member::new(
            "http://a:7878/rail".to_owned(),
            &[
                "http://b:7878/rail".to_owned(),
                "http://c:7878/rail/".to_owned(),
            ],
            Arc::clone(&backend),
            Timing::default(),
            None,
        );
        let c = Member::new(
            "http://c:7878/rail".to_owned(),
            &[
                "http://b:7878/rail".to_owned(),
                "http://a:7878/rail".to_owned(),
            ],
            Arc::clone(&backend),
            Timing::default(),
            None,
        );
        assert_eq!(a.members, c.members);
        assert_eq!(a.hash, c.hash);
        let other = Member::new(
            "http://c:7878/rail".to_owned(),
            &["http://a:7878/rail".to_owned()],
            backend,
            Timing::default(),
            None,
        );
        assert_ne!(a.hash, other.hash);
    }
}
