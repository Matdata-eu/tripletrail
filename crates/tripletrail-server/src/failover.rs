//! Fencing for automatic failover (#14, decision record 0012), first part (#778): the epoch
//! and the write gate.
//!
//! **The epoch.** Every leader of a dataset has an epoch, a number that never goes back: 0 for a
//! dataset never promoted, raised by each promotion ([`next_epoch`]). It is kept in the
//! dataset's directory (the [`EPOCH`] file), sent with every answer of `/$/replication/{name}`
//! (`X-TripleTrail-Epoch`), and a follower keeps the highest it has seen beside its position:
//! it refuses to read from a leader with a lower one. So once a follower has seen a new leader,
//! the old one cannot get a write held by it.
//!
//! **The write gate.** A leader that holds a lease of a [`LeaseBackend`] ([`Lease`]) takes a
//! write only before its deadline: the time it *sent* its last successful renew, plus the
//! lease's time to live, minus a safety margin. Past it, writes and `/$/role/{name}` answer
//! 503 at once, and a write that was taken is not acknowledged (503) when the deadline has
//! passed by the time it would answer: it is on this server's disk, but another server may
//! be the leader by then. The wait for `--sync-replicas` ends at the deadline too.
//!
//! Without a lease, nothing changes: [`crate::Handle::fence`] installs one.
//!
//! **Automatic failover** (#779): with `--failover`, every member of a cluster watches the
//! lease of each dataset it follows ([`watch`]), kept in etcd ([`etcd::EtcdLease`]) or in a
//! Kubernetes `Lease` ([`kubernetes::KubernetesLease`], #780); when it is
//! free, the most advanced member that reaches enough of the others takes it and becomes the
//! leader ([`election`]). A leader that comes back after another member was elected
//! rejoins as a follower of it (#781).

pub(crate) mod election;
pub mod etcd;
pub mod kubernetes;

use crate::Handle;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tripletrail::geo::sync::LockUnpoisoned;

/// A leader's epoch.
pub type Epoch = u64;

/// The file of a store directory that holds the epoch of its leader (a decimal number). A
/// directory without one is at epoch 0. Older builds ignore it (no store format change).
pub const EPOCH: &str = "EPOCH";

/// The epoch kept in the store directory `dir`; 0 without an [`EPOCH`] file.
pub fn read_epoch(dir: &Path) -> Epoch {
    std::fs::read_to_string(dir.join(EPOCH))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// Writes `epoch` into `dir`'s [`EPOCH`] file: to a temporary file, synced, and renamed over the
/// old one. Never lowers it: a lower `epoch` leaves the file as it is.
pub fn write_epoch(dir: &Path, epoch: Epoch) -> std::io::Result<()> {
    use std::io::Write;
    if epoch <= read_epoch(dir) {
        return Ok(());
    }
    let tmp = dir.join("EPOCH.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(format!("{epoch}\n").as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, dir.join(EPOCH))?;
    // The rename itself is kept through a crash.
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .or(Ok(()))
}

/// The epoch a new leader takes: above every epoch it has seen (`own`), and at least the
/// backend's (`backend`). A backend that was reset (a deleted and recreated Kubernetes
/// `Lease`, an etcd restored from a snapshot) may count from lower again: the epoch still never
/// goes back.
pub fn next_epoch(own: Epoch, backend: Option<Epoch>) -> Epoch {
    backend.unwrap_or(0).max(own + 1)
}

/// Where the lease of a cluster is kept: etcd or Kubernetes in a deployment, [`TestLease`] in
/// the tests. Calls block, and each should give up well within the lease's time to live.
pub trait LeaseBackend: Send + Sync {
    /// Takes the lease for `ttl` when no one holds it, with an epoch of at least `at_least`
    /// that is also above every epoch the backend gave before ([`next_epoch`]), and keeps that
    /// epoch in the backend. `None` when it is held, or the backend cannot be reached. A
    /// backend may let this node take it again while it holds it ([`TestLease`] does); etcd
    /// does not, so a leader that restarts within the time to live waits it out.
    fn acquire(&self, ttl: Duration, at_least: Epoch) -> Option<Epoch>;
    /// Keeps the lease taken at `epoch` for another time to live; `false` when this node no
    /// longer holds it at that epoch, or the backend cannot be reached.
    fn renew(&self, epoch: Epoch) -> bool;
    /// Gives the lease taken at `epoch` up, if this node still holds it.
    fn release(&self, epoch: Epoch);
    /// Who holds the lease (its node and epoch), if anyone.
    fn holder(&self) -> Option<(String, Epoch)>;
}

/// How long a lease lasts, how often it is renewed, and how much of it is not trusted.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// The lease's time to live.
    pub ttl: Duration,
    /// How often the holder renews it.
    pub renew_every: Duration,
    /// Taken off the deadline, for clocks that run at different speeds and a renew's way to
    /// the backend.
    pub margin: Duration,
}

impl Default for Timing {
    /// A time to live of 6 s, renewed every 2 s, with a margin of 1 s (decision record 0012).
    fn default() -> Self {
        Self {
            ttl: Duration::from_secs(6),
            renew_every: Duration::from_secs(2),
            margin: Duration::from_secs(1),
        }
    }
}

/// A lease this server holds on a dataset, and its deadline: writes are taken before it only.
pub struct Lease {
    backend: Arc<dyn LeaseBackend>,
    epoch: Epoch,
    timing: Timing,
    /// The time the last successful renew (or the acquire) was sent, plus the time to live,
    /// minus the margin; `None` once released.
    deadline: Mutex<Option<Instant>>,
    released: AtomicBool,
}

impl Lease {
    /// Takes the lease with an epoch above `own` (the epoch this server has seen). `None` when
    /// it cannot be taken.
    pub fn acquire(backend: Arc<dyn LeaseBackend>, own: Epoch, timing: Timing) -> Option<Self> {
        let sent = Instant::now();
        let epoch = backend.acquire(timing.ttl, own + 1)?;
        Some(Self {
            backend,
            epoch,
            timing,
            deadline: Mutex::new(Some(Self::until(sent, timing))),
            released: AtomicBool::new(false),
        })
    }

    /// A lease not held: a leader under `--failover` that has not taken the lease yet (or
    /// lost it to another member) takes no writes.
    pub fn unheld(backend: Arc<dyn LeaseBackend>, epoch: Epoch, timing: Timing) -> Self {
        Self {
            backend,
            epoch,
            timing,
            deadline: Mutex::new(None),
            released: AtomicBool::new(false),
        }
    }

    fn until(sent: Instant, timing: Timing) -> Instant {
        sent + timing.ttl.saturating_sub(timing.margin)
    }

    /// The epoch the lease was taken at.
    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    /// Renews the lease once: the deadline moves to the time this renew was sent plus the
    /// time to live (minus the margin) when the backend took it. `false` when it did not.
    pub fn renew(&self) -> bool {
        if self.released.load(Ordering::SeqCst) {
            return false;
        }
        let sent = Instant::now();
        if !self.backend.renew(self.epoch) {
            return false;
        }
        let mut deadline = self.deadline.lock_unpoisoned();
        if let Some(d) = deadline.as_mut()
            && !self.released.load(Ordering::SeqCst)
        {
            *d = (*d).max(Self::until(sent, self.timing));
        }
        true
    }

    /// Whether the deadline has not passed: writes may be taken and acknowledged.
    pub fn valid(&self) -> bool {
        self.remaining() > Duration::ZERO
    }

    /// How long until the deadline (zero once it has passed).
    pub fn remaining(&self) -> Duration {
        self.deadline.lock_unpoisoned().map_or(Duration::ZERO, |d| {
            d.saturating_duration_since(Instant::now())
        })
    }

    /// Renews the lease every `renew_every` on a thread of its own, until it is released or
    /// dropped.
    pub fn keep_renewing(self: &Arc<Self>) {
        let lease: Weak<Self> = Arc::downgrade(self);
        let every = self.timing.renew_every;
        let _ = std::thread::Builder::new()
            .name("lease-renew".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(every);
                    let Some(lease) = lease.upgrade() else {
                        return;
                    };
                    if lease.released.load(Ordering::SeqCst) {
                        return;
                    }
                    lease.renew();
                }
            });
    }

    /// Gives the lease up: from now on no write is taken under it.
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        *self.deadline.lock_unpoisoned() = None;
        self.backend.release(self.epoch);
    }
}

/// A [`LeaseBackend`] in memory, for tests: the members of one cluster share one, each through
/// [`TestLease::member`]. Renews can be made to fail, as when a member is cut off from the
/// backend ([`TestLease::cut_off`]).
#[derive(Clone)]
pub struct TestLease {
    shared: Arc<Mutex<Shared>>,
    node: String,
    cut_off: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    /// The holder, its epoch, when its lease runs out, and the lease's time to live.
    holder: Option<(String, Epoch, Instant, Duration)>,
    /// The highest epoch given.
    epoch: Epoch,
}

impl TestLease {
    /// A new cluster's backend, as the node `node` sees it.
    pub fn new(node: &str) -> Self {
        Self {
            shared: Arc::default(),
            node: node.to_owned(),
            cut_off: Arc::default(),
        }
    }

    /// The same backend as another node, `node`, sees it.
    pub fn member(&self, node: &str) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            node: node.to_owned(),
            cut_off: Arc::default(),
        }
    }

    /// Cuts this node off from the backend (`true`) or brings it back: while cut off, every
    /// call fails.
    pub fn cut_off(&self, cut: bool) {
        self.cut_off.store(cut, Ordering::SeqCst);
    }

    fn reachable(&self) -> bool {
        !self.cut_off.load(Ordering::SeqCst)
    }
}

impl LeaseBackend for TestLease {
    fn acquire(&self, ttl: Duration, at_least: Epoch) -> Option<Epoch> {
        if !self.reachable() {
            return None;
        }
        let mut s = self.shared.lock_unpoisoned();
        let now = Instant::now();
        if let Some((node, _, until, _)) = &s.holder
            && *node != self.node
            && *until > now
        {
            return None;
        }
        let epoch = next_epoch(s.epoch, None).max(at_least);
        s.epoch = epoch;
        s.holder = Some((self.node.clone(), epoch, now + ttl, ttl));
        Some(epoch)
    }

    fn renew(&self, epoch: Epoch) -> bool {
        if !self.reachable() {
            return false;
        }
        let mut s = self.shared.lock_unpoisoned();
        match &mut s.holder {
            Some((node, e, until, ttl))
                if *node == self.node && *e == epoch && *until > Instant::now() =>
            {
                *until = Instant::now() + *ttl;
                true
            }
            _ => false,
        }
    }

    fn release(&self, epoch: Epoch) {
        if !self.reachable() {
            return;
        }
        let mut s = self.shared.lock_unpoisoned();
        if matches!(&s.holder, Some((node, e, _, _)) if *node == self.node && *e == epoch) {
            s.holder = None;
        }
    }

    fn holder(&self) -> Option<(String, Epoch)> {
        if !self.reachable() {
            return None;
        }
        let s = self.shared.lock_unpoisoned();
        s.holder
            .as_ref()
            .filter(|(_, _, until, _)| *until > Instant::now())
            .map(|(node, epoch, _, _)| (node.clone(), *epoch))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(ttl_ms: u64, margin_ms: u64) -> Timing {
        Timing {
            ttl: Duration::from_millis(ttl_ms),
            renew_every: Duration::from_secs(3600),
            margin: Duration::from_millis(margin_ms),
        }
    }

    #[test]
    fn the_epoch_never_goes_back() {
        assert_eq!(next_epoch(0, None), 1);
        // A backend that was reset counts from lower again.
        assert_eq!(next_epoch(7, Some(2)), 8);
        assert_eq!(next_epoch(7, Some(12)), 12);
        let dir = tripletrail_testdir::tempdir("failover-epoch");
        assert_eq!(read_epoch(&dir), 0);
        write_epoch(&dir, 3).unwrap();
        write_epoch(&dir, 2).unwrap();
        assert_eq!(read_epoch(&dir), 3);
        assert_eq!(std::fs::read_to_string(dir.join(EPOCH)).unwrap(), "3\n");
    }

    #[test]
    fn a_lease_is_held_by_one_node_and_taken_over_with_a_higher_epoch() {
        let a = TestLease::new("a");
        let b = a.member("b");
        let lease = Lease::acquire(Arc::new(a.clone()), 4, timing(300, 50)).unwrap();
        assert_eq!(lease.epoch(), 5);
        assert_eq!(a.holder(), Some(("a".to_owned(), 5)));
        assert!(Lease::acquire(Arc::new(b.clone()), 0, timing(300, 50)).is_none());
        // Cut off, a cannot renew; once the lease ran out, b takes it.
        a.cut_off(true);
        assert!(!lease.renew());
        std::thread::sleep(Duration::from_millis(320));
        assert!(!lease.valid());
        let taken = Lease::acquire(Arc::new(b.clone()), 0, timing(300, 50)).unwrap();
        assert_eq!(taken.epoch(), 6);
        // Back, a's renew is refused: b holds the lease at a higher epoch.
        a.cut_off(false);
        assert!(!lease.renew());
        assert!(!lease.valid());
        assert_eq!(b.holder(), Some(("b".to_owned(), 6)));
    }

    /// A backend whose renews take a while to reach it.
    struct Slow(TestLease, Duration);

    impl LeaseBackend for Slow {
        fn acquire(&self, ttl: Duration, at_least: Epoch) -> Option<Epoch> {
            self.0.acquire(ttl, at_least)
        }
        fn renew(&self, epoch: Epoch) -> bool {
            std::thread::sleep(self.1);
            self.0.renew(epoch)
        }
        fn release(&self, epoch: Epoch) {
            self.0.release(epoch)
        }
        fn holder(&self) -> Option<(String, Epoch)> {
            self.0.holder()
        }
    }

    #[test]
    fn the_deadline_counts_from_when_the_renew_was_sent() {
        let slow = Slow(TestLease::new("a"), Duration::from_millis(200));
        let lease = Lease::acquire(Arc::new(slow), 0, timing(1000, 100)).unwrap();
        assert!(lease.remaining() <= Duration::from_millis(900));
        assert!(lease.renew());
        // Sent 200 ms ago: 900 ms from then, not from the answer.
        let left = lease.remaining();
        assert!(left <= Duration::from_millis(700), "{left:?}");
        assert!(left > Duration::from_millis(500), "{left:?}");
        // Released, it takes nothing.
        lease.release();
        assert!(!lease.valid());
        assert!(!lease.renew());
    }

    #[test]
    fn a_kept_lease_stays_valid_while_the_backend_answers() {
        let backend = TestLease::new("a");
        let lease = Arc::new(
            Lease::acquire(
                Arc::new(backend.clone()),
                0,
                Timing {
                    ttl: Duration::from_millis(300),
                    renew_every: Duration::from_millis(50),
                    margin: Duration::from_millis(50),
                },
            )
            .unwrap(),
        );
        lease.keep_renewing();
        std::thread::sleep(Duration::from_millis(600));
        assert!(lease.valid());
        backend.cut_off(true);
        std::thread::sleep(Duration::from_millis(400));
        assert!(!lease.valid());
    }
}

/// Makes the lease of a dataset (by its name) in the backend, as a member sees it.
pub type Backends = Arc<dyn Fn(&str) -> Result<Arc<dyn LeaseBackend>, String> + Send + Sync>;

/// A cluster with automatic failover (`--failover`, #779): how this member takes part.
#[derive(Clone)]
pub struct Cluster {
    /// The lease of a dataset (by its name) in the backend, as this member sees it.
    pub backend: Backends,
    /// This member's own URL (`--node-url`, `http://a:7878`): its dataset `NAME` is
    /// `{node_url}/NAME`.
    pub node_url: String,
    pub timing: Timing,
    /// The other members' admin token (`--follow-token`).
    pub token: Option<String>,
    /// How long a read of the leader's log waits for a commit (`--follow-wait`), for an old
    /// leader that rejoins as a follower (#781).
    pub follow_wait: Duration,
}

/// Takes part in the cluster of the dataset `name`, which this server follows (or serves as
/// its leader): `others` are the other members' URLs of it (`--follow` URLs). Refuses when a
/// member that answers has another member list (decision 2). A leader serving the dataset
/// takes no writes until it holds the lease. From then on, a thread looks at the lease every
/// `renew_every` and runs for leader when it is free ([`election::round`]).
pub fn watch(
    handle: &Handle,
    name: &str,
    others: &[String],
    cluster: &Cluster,
) -> Result<(), String> {
    let state = Arc::clone(&handle.state);
    if state.options.sync_replicas == 0 {
        return Err("--failover needs --sync-replicas 1 or more: a write no replica holds would be lost with the leader".to_owned());
    }
    let node = format!("{}/{name}", cluster.node_url.trim_end_matches('/'));
    let backend = (cluster.backend)(name)?;
    let mut member = election::Member::new(
        node,
        others,
        Arc::clone(&backend),
        cluster.timing,
        cluster.token.clone(),
    );
    member.follow_wait = cluster.follow_wait;
    let member = Arc::new(member);
    member.check_members()?;
    state
        .failover
        .lock_unpoisoned()
        .insert(name.to_owned(), Arc::clone(&member));
    crate::replication::fence_until_elected(&state, name, backend, cluster.timing);
    state.failover_pending.lock_unpoisoned().remove(name);
    let name = name.to_owned();
    std::thread::Builder::new()
        .name(format!("failover-{name}"))
        .spawn(move || {
            while !state.stopping.load(Ordering::Relaxed) {
                election::round(&state, &name, &member, state.options.sync_replicas);
                std::thread::sleep(member.timing.renew_every);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}
