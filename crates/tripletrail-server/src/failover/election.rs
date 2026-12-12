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
//!
//! An old leader (one that serves the dataset without the lease) that finds another member
//! holding it at a higher epoch rejoins as a follower of it (#781, decision 6):
//! [`crate::replication::rejoin`].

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
    /// How long a read of the leader's log waits, once this member follows it (`--follow-wait`).
    pub(crate) follow_wait: Duration,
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
            follow_wait: Duration::from_secs(1),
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
    /// The highest epoch the member has seen (in any answer of a leader, a 409 too): what
    /// fences old leaders, and what a new epoch must be above.
    pub(crate) epoch: Epoch,
    /// The epoch of the leader whose log or base the member last applied (a leader's own
    /// epoch): what its data is of. A member that has only *seen* a newer epoch may still hold
    /// the old leader's timeline (it is copying a new base, say).
    pub(crate) applied: Epoch,
}

impl Standing {
    /// From another member's `/$/replication/{name}`: a follower's position on the timeline
    /// it follows, a leader's on its own; `None` for a follower that has no copy yet.
    pub(crate) fn of(v: &Value) -> Option<Self> {
        let epoch = v["epoch"].as_u64().unwrap_or(0);
        let applied = v["appliedEpoch"].as_u64().unwrap_or(0);
        if v["role"] == "follower" {
            let f = &v["following"];
            let timeline = f["timeline"].as_str().filter(|t| !t.is_empty())?;
            return Some(Self {
                timeline: timeline.to_owned(),
                generation: f["generation"].as_u64()?,
                offset: f["offset"].as_u64()?,
                epoch,
                applied,
            });
        }
        Some(Self {
            timeline: v["timeline"].as_str()?.to_owned(),
            generation: v["generation"].as_u64()?,
            offset: v["length"].as_u64()?,
            epoch,
            applied,
        })
    }

    /// Whether `other` is further along than this: it holds data of a newer leader (a higher
    /// applied epoch), or of the same leader on the same timeline, further. The epochs only
    /// *seen* do not count: a member that saw the new leader's epoch in a 409 still holds the
    /// old leader's data, and a write the new leader acknowledged is held by a member that
    /// applied its log.
    pub(crate) fn behind(&self, other: &Standing) -> bool {
        if other.applied != self.applied {
            return other.applied > self.applied;
        }
        other.timeline == self.timeline
            && (other.generation, other.offset) > (self.generation, self.offset)
    }
}

/// Whether a member at `me` may run for leader when the lease is free (decision 5), given the
/// standings of the other members that answered (`None` for one that has no copy yet), of
/// `members` in all, with `sync_replicas` replicas holding each acknowledged write. The epoch
/// to take the lease above (the highest any of them has seen), or why it does not run.
pub(crate) fn may_run(
    me: &Standing,
    answered: &[Option<Standing>],
    members: usize,
    sync_replicas: usize,
) -> Result<Epoch, &'static str> {
    let mut highest = me.epoch;
    for other in answered.iter().flatten() {
        highest = highest.max(other.epoch);
        if me.behind(other) {
            return Err("behind another member");
        }
    }
    if 1 + answered.len() < members.saturating_sub(sync_replicas) {
        return Err("waiting for a quorum");
    }
    Ok(highest)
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
    if let Some((holder, epoch)) = member.backend.holder() {
        if crate::replication::is_follower(state, name) {
            set("following");
            return;
        }
        // An old leader: another member was elected while this one was away or cut off
        // (#781, decision 6). It follows the new one.
        let own = crate::replication::standing(state, name).map_or(0, |s| s.epoch);
        if holder != member.node && epoch > own {
            let mut urls = vec![holder.clone()];
            urls.extend(
                member
                    .members
                    .iter()
                    .filter(|m| **m != member.node && **m != holder)
                    .cloned(),
            );
            match crate::replication::rejoin(
                state,
                name,
                &urls,
                member.token.clone(),
                member.follow_wait,
                epoch,
            ) {
                Ok(()) => set("following"),
                Err(e) => {
                    // Said once, not at every look at the lease.
                    if *member.doing.lock_unpoisoned() != "fenced" {
                        eprintln!("{name}: rejoining as a follower of {holder} failed: {e}");
                    }
                    set("fenced");
                }
            }
            return;
        }
        set("fenced");
        return;
    }
    // The lease is free.
    let Some(me) = crate::replication::standing(state, name) else {
        set("no copy yet");
        return;
    };
    let answers = member.poll();
    let mut answered = Vec::new();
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
        answered.push(Standing::of(v));
    }
    let reachable = 1 + answered.len();
    let highest = match may_run(&me, &answered, member.members.len(), sync_replicas) {
        Ok(highest) => highest,
        Err(why) => {
            set(why);
            return;
        }
    };
    let Some(lease) = Lease::acquire(Arc::clone(&member.backend), highest, member.timing) else {
        set("lost the election");
        return;
    };
    let lease = Arc::new(lease);
    // Set before the take-over makes this server the leader (#1125): a status read after the
    // role says `leader` then says so too, never `following`.
    set("leader");
    match crate::replication::take_over(state, name, &lease) {
        Ok(()) => {
            lease.keep_renewing();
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

    /// A standing on `timeline` at `generation:offset`, having seen epoch `seen` and applied
    /// the data of epoch `applied`.
    fn at(timeline: &str, generation: u64, offset: u64, seen: Epoch, applied: Epoch) -> Standing {
        Standing {
            timeline: timeline.to_owned(),
            generation,
            offset,
            epoch: seen,
            applied,
        }
    }

    #[test]
    fn the_most_advanced_member_runs() {
        let me = at("t1", 1, 100, 2, 2);
        assert!(me.behind(&at("t1", 1, 101, 2, 2)));
        assert!(me.behind(&at("t1", 2, 0, 2, 2)));
        assert!(!me.behind(&at("t1", 1, 100, 2, 2)));
        assert!(!me.behind(&at("t1", 0, 900, 2, 2)));
        // Another timeline of the same leader says nothing of how far.
        assert!(!me.behind(&at("t0", 9, 900, 2, 2)));
        // Data of a newer leader is ahead, whatever the position; of an older one, behind.
        assert!(me.behind(&at("t2", 0, 0, 3, 3)));
        assert!(!me.behind(&at("t0", 9, 900, 2, 1)));
        // An epoch only seen is not data of it.
        assert!(!me.behind(&at("t1", 0, 0, 3, 2)));
    }

    /// The scenario of the review of #797: five members, `--sync-replicas 1`. A led at epoch
    /// 1; B was elected at epoch 2 on its own timeline `tB`, D follows it and holds a write W
    /// that B acknowledged; C has seen epoch 2 (a 409 from B) but still holds A's timeline
    /// `tA`, further along on it than anyone. B dies, A is back (fenced).
    #[test]
    fn a_member_that_only_saw_the_new_epoch_does_not_run_against_one_that_applied_it() {
        let a = at("tA", 0, 500, 1, 1);
        let c = at("tA", 0, 520, 2, 1);
        let d = at("tB", 0, 40, 2, 2);
        let e = at("tA", 0, 500, 1, 1);
        // C reaches four of five (a quorum) and is the furthest on tA, but D applied epoch 2.
        assert_eq!(
            may_run(
                &c,
                &[Some(a.clone()), Some(d.clone()), Some(e.clone())],
                5,
                1
            ),
            Err("behind another member")
        );
        // D runs, above every epoch seen: W is kept.
        assert_eq!(
            may_run(
                &d,
                &[Some(a.clone()), Some(c.clone()), Some(e.clone())],
                5,
                1
            ),
            Ok(2)
        );
        // Without D, C reaches three of five: no quorum, so it does not run either.
        assert_eq!(
            may_run(&c, &[Some(a.clone()), Some(e.clone())], 5, 1),
            Err("waiting for a quorum")
        );
    }

    /// Of the review's related case: A back and further on tA than C, which has seen epoch 2
    /// but applied A's data. B, the leader of epoch 2, is gone (and with three members and
    /// `--sync-replicas 1`, a write of B's is held by C or by no one acknowledged it).
    #[test]
    fn the_old_leader_further_along_runs() {
        let a = at("tA", 0, 600, 1, 1);
        let c = at("tA", 0, 500, 2, 1);
        assert_eq!(may_run(&a, &[Some(c.clone())], 3, 1), Ok(2));
        assert_eq!(may_run(&c, &[Some(a)], 3, 1), Err("behind another member"));
    }

    #[test]
    fn a_member_without_a_copy_counts_for_the_quorum_only() {
        let me = at("t1", 0, 10, 1, 1);
        assert_eq!(may_run(&me, &[None], 3, 1), Ok(1));
        assert_eq!(may_run(&me, &[], 3, 1), Err("waiting for a quorum"));
    }

    #[test]
    fn standings_from_the_replication_status() {
        let follower = json!({
            "role": "follower", "timeline": "own", "generation": 0, "length": 5, "epoch": 2,
            "appliedEpoch": 1,
            "following": { "timeline": "t1", "generation": 2, "offset": 30 },
        });
        assert_eq!(Standing::of(&follower), Some(at("t1", 2, 30, 2, 1)));
        let copying = json!({ "role": "follower", "following": { "timeline": "" } });
        assert_eq!(Standing::of(&copying), None);
        let leader = json!({
            "role": "leader", "timeline": "t1", "generation": 2, "length": 40, "epoch": 1,
            "appliedEpoch": 1,
        });
        assert_eq!(Standing::of(&leader), Some(at("t1", 2, 40, 1, 1)));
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
