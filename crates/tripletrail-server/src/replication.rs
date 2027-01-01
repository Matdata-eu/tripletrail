//! Read replicas by shipping the write-ahead log (#217).
//!
//! A leader serves, to the admin only:
//!
//! - `GET /$/replication/{name}`: where the dataset's log stands (its timeline, the
//!   generation of the log being written, and its length on disk);
//! - `GET /$/replication/{name}/log?timeline=…&generation=…&offset=…[&max=…][&wait=…]`: the
//!   bytes of that log from `offset`, as far as they are on disk. `X-TripleTrail-Log-End` is the
//!   log's length, `X-TripleTrail-Log-Retired: true` says a checkpoint retired it (the next
//!   generation follows), `X-TripleTrail-Store-Format` is the leader's store format (#221). 409 when the dataset is on another timeline now (recreated or
//!   restored), 410 when the log is gone; either way a follower starts again from a base.
//!   With `wait` (milliseconds, up to 30 s), a read with nothing new waits for a commit;
//! - `GET /$/replication/{name}/base`: a base backup of the dataset, as a tar archive;
//! - `POST /$/replication/{name}/promote`, on a follower: makes it the leader (see
//!   [`promote`]).
//!
//! Every answer of these carries the dataset's epoch (`X-TripleTrail-Epoch`, see
//! [`crate::failover`]): a follower refuses a leader of a lower epoch than it has seen. The
//! leader's also carry who may read the dataset there (`X-TripleTrail-Readers`, see
//! [`Readers`]): a follower that lets more people read says so in its log.
//!
//! A follower's read of the log names the follower (`follower=…`) and the position it has
//! applied, so the leader knows how far each follower is. While it collects a transaction
//! longer than one read, it reads on from inside that transaction: past every write it has
//! applied, and short of the end of the one it has not. With `--sync-replicas N`, a write
//! answers once N followers have read past it (see [`Acks`]).
//!
//! A follower (`tripletrail serve --follow NAME=URL`) copies a base, then reads the log and
//! applies each transaction, as the leader committed it, in a commit of its own. Its dataset
//! answers queries but no writes, and `/$/status` and `/$/datasets/{name}` report how far
//! behind it is.

use crate::admin::{Entry, Mode};
use crate::auth::Readers;
use crate::failover::{self, Epoch, Lease, LeaseBackend, Timing};
use crate::{Handle, HttpError, Params, Reply, State, json_reply};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_http::{Method, Request};
use tripletrail::Engine;
use tripletrail::geo::sync::{LockUnpoisoned, RwLockUnpoisoned};
use ureq3 as ureq;

/// A GET to the leader, not sent yet.
type Get = ureq::RequestBuilder<ureq::typestate::WithoutBody>;
use tripletrail::oxigraph::model::Quad;
use tripletrail::store::{Dataset, LogRead, LogScan, Store, StoreError, log_changes};

/// What a read of the log returns at most, unless asked for less or more. A follower always
/// asks for this much, and collects a longer transaction over several reads ([`Collected`]).
const MAX_READ: usize = 16 << 20;

/// The longest a log read waits for a commit.
const MAX_WAIT: Duration = Duration::from_secs(30);

/// How long the leader remembers a follower it has not heard from.
const FORGET_AFTER: Duration = Duration::from_secs(600);

/// A follower's timeline, generation and offset, and when it said so.
type Held = (String, u64, u64, Instant);

/// Where each follower of each dataset stands, as its last read of the log said (#217): a
/// follower asks for the log from the position it has applied (and saved, its commit synced),
/// so a read from past a write says the follower holds the write.
#[derive(Default)]
pub(crate) struct Acks {
    state: Mutex<AcksState>,
    moved: std::sync::Condvar,
    /// Counts the writes this server answered, so that a read of the log waiting for a
    /// commit wakes at once rather than at its next look.
    commits: Mutex<u64>,
    committed: std::sync::Condvar,
}

#[derive(Default)]
struct AcksState {
    /// By dataset and follower: the timeline, generation and offset it asked from, and when.
    positions: std::collections::HashMap<(String, String), Held>,
    /// By dataset, for --sync-replicas: whether writes stopped waiting (too few replicas
    /// answered in time), and where the last write that answered left the log.
    sync: std::collections::HashMap<String, SyncWrites>,
}

#[derive(Default)]
struct SyncWrites {
    degraded: bool,
    last: Option<(String, u64, u64)>,
}

impl AcksState {
    /// How many followers of `dataset` hold the log up to `generation:length` on `timeline`.
    fn holding(&self, dataset: &str, (timeline, generation, length): (&str, u64, u64)) -> usize {
        self.positions
            .iter()
            .filter(|((d, _), (t, g, o, _))| {
                d == dataset && t == timeline && (*g, *o) >= (generation, length)
            })
            .count()
    }
}

impl Acks {
    fn note(&self, dataset: &str, follower: &str, timeline: &str, generation: u64, offset: u64) {
        let now = Instant::now();
        let mut state = self.state.lock_unpoisoned();
        state
            .positions
            .retain(|_, p| now.duration_since(p.3) < FORGET_AFTER);
        state.positions.insert(
            (dataset.to_owned(), follower.to_owned()),
            (timeline.to_owned(), generation, offset, now),
        );
        drop(state);
        self.moved.notify_all();
    }

    /// Notes that a write is on disk: reads of the log waiting for one look again.
    pub(crate) fn note_commit(&self) {
        *self.commits.lock_unpoisoned() += 1;
        self.committed.notify_all();
    }

    /// The writes noted so far.
    fn commits(&self) -> u64 {
        *self.commits.lock_unpoisoned()
    }

    /// Waits until a write after the first `seen` is noted, for up to `timeout`.
    fn wait_commit(&self, seen: u64, timeout: Duration) {
        let commits = self.commits.lock_unpoisoned();
        if *commits == seen {
            let _ = self.committed.wait_timeout(commits, timeout);
        }
    }

    /// Waits until `replicas` followers of `dataset` hold the log up to `position`
    /// (timeline, generation, length), for up to `timeout`; returns how many do.
    ///
    /// When too few do in time, the dataset's writes stop waiting (#764): each answers at
    /// once with how many hold it, until enough followers hold the last write that answered
    /// so; then they wait again. Both changes are logged once.
    ///
    /// With the `lease` this server holds on the dataset (#778), the wait also ends once the
    /// lease's deadline has passed, without that counting as a timeout: the deadline is read
    /// again at each wake-up, so the renews made meanwhile extend it.
    ///
    /// `strict` (under `--failover`, #779): writes never stop waiting; a write too few hold
    /// is refused by the caller instead.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn wait(
        &self,
        dataset: &str,
        position: (&str, u64, u64),
        replicas: usize,
        timeout: Duration,
        lease: Option<&Lease>,
        strict: bool,
    ) -> usize {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock_unpoisoned();
        let owned = Some((position.0.to_owned(), position.1, position.2));
        let sync = state.sync.entry(dataset.to_owned()).or_default();
        if sync.degraded {
            let last = sync.last.clone();
            let caught_up =
                last.is_some_and(|(t, g, o)| state.holding(dataset, (&t, g, o)) >= replicas);
            if !caught_up {
                let held = state.holding(dataset, position);
                state.sync.entry(dataset.to_owned()).or_default().last = owned;
                return held;
            }
            state.sync.entry(dataset.to_owned()).or_default().degraded = false;
            eprintln!("{dataset}: {replicas} replica(s) caught up: writes wait for them again");
        }
        loop {
            let held = state.holding(dataset, position);
            let now = Instant::now();
            // Past the lease's deadline the write is not acknowledged anyway (#778): no
            // longer waited for. The deadline moves on with each renew, so it is read anew.
            let left = lease.map(Lease::remaining);
            if held < replicas && now < deadline && left == Some(Duration::ZERO) {
                return held;
            }
            if held >= replicas || now >= deadline {
                let sync = state.sync.entry(dataset.to_owned()).or_default();
                sync.last = owned;
                if held < replicas && !sync.degraded && !strict {
                    sync.degraded = true;
                    eprintln!(
                        "{dataset}: only {held} of {replicas} replica(s) held a write after {timeout:?}: writes answer without waiting until they catch up"
                    );
                }
                return held;
            }
            let step = left.map_or(deadline - now, |l| (deadline - now).min(l));
            state = self
                .moved
                .wait_timeout(state, step)
                .map_or_else(|e| e.into_inner().0, |(g, _)| g);
        }
    }

    /// For `/$/replication/{name}`: whether writes wait for replicas, and the followers.
    pub(crate) fn json(&self, dataset: &str, replicas: usize) -> Value {
        let state = self.state.lock_unpoisoned();
        let now = Instant::now();
        let followers: Vec<Value> = state
            .positions
            .iter()
            .filter(|((d, _), _)| d == dataset)
            .map(|((_, id), (t, g, o, seen))| {
                json!({
                    "follower": id,
                    "timeline": t,
                    "generation": g,
                    "offset": o,
                    "secondsAgo": now.duration_since(*seen).as_secs_f64(),
                })
            })
            .collect();
        let degraded = state.sync.get(dataset).is_some_and(|s| s.degraded);
        json!({
            "syncReplicas": replicas,
            "waiting": replicas > 0 && !degraded,
            "followers": followers,
        })
    }
}

/// Answers `/$/replication/…` (`rest` is the path after `replication/{name}`).
pub(crate) fn route(
    state: &Arc<State>,
    request: &Request,
    name: &str,
    rest: &[&str],
    params: &Params,
    caller: Option<&crate::auth::Caller>,
) -> Result<Reply, HttpError> {
    // The log and the base are the whole dataset: for the server's admins, and for one limited
    // to datasets that include it, who only reads them (see `admin::scope`).
    let admin = match caller {
        Some(caller) => caller.in_group(crate::auth::ADMIN) && caller.may_use(&[name]),
        None => crate::admin::authorized(state, request),
    };
    if !admin {
        return Err(match caller {
            Some(caller) => {
                crate::auth::refuse(caller, "Replication needs the group tripletrail:admin")
            }
            None => HttpError(
                401,
                "Replication needs the admin token: Authorization: Bearer <token>".to_owned(),
            ),
        });
    }
    if rest == ["promote"] {
        if *request.method() != Method::Post {
            return Err(HttpError(405, "Promote with a POST".to_owned()));
        }
        // A cluster with --failover elects its leader: a promotion by hand would take writes
        // without the lease (#779).
        if state.failover.lock_unpoisoned().contains_key(name) {
            return Err(HttpError(
                409,
                format!(
                    "{name} is in a cluster with --failover: its members elect the leader, so it is not promoted by hand"
                ),
            ));
        }
        return promote(state, name, None);
    }
    if !matches!(request.method(), Method::Get | Method::Head) {
        return Err(HttpError(405, "Replication answers GET only".to_owned()));
    }
    // A server shutting down (its lease given up already) is no member to count on (#779).
    if state.stopping.load(Ordering::Relaxed) {
        return Err(HttpError(503, "The server is shutting down".to_owned()));
    }
    // Read after the role (#1125): an election sets its state to `leader` before it takes over,
    // so an answer that says `leader` never says `following` beside it.
    let failover_json = || {
        let failover = state.failover.lock_unpoisoned().get(name).cloned();
        failover.as_ref().map(|m| m.json())
    };
    let Some(entry) = state.registry.read_unpoisoned().resolve(name) else {
        // A follower still copying its first base answers where it stands (nowhere yet), so
        // that an election counts it as reachable (#779).
        let status = state.replicas.lock_unpoisoned().get(name).cloned();
        return match (rest, status) {
            ([], Some(status)) => {
                let failover = failover_json();
                let s = status.inner.lock_unpoisoned();
                let mut reply = json_reply(
                    200,
                    &json!({
                        "dataset": name,
                        "role": "follower",
                        "state": s.state,
                        "following": { "timeline": s.timeline, "generation": s.generation, "offset": s.offset },
                        "epoch": s.epoch,
                        "appliedEpoch": s.applied_epoch,
                        "failover": failover,
                    }),
                );
                reply.headers.push((EPOCH_HEADER, s.epoch.to_string()));
                Ok(reply)
            }
            _ => Err(HttpError(404, format!("No dataset {name}"))),
        };
    };
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        return Err(HttpError(
            409,
            format!("{name} is not on the tripletrail store: it has no write-ahead log to follow"),
        ));
    };
    let Some(position) = store.log_position() else {
        return Err(HttpError(
            409,
            format!(
                "{name} is not a writable dataset on disk: it has no write-ahead log to follow"
            ),
        ));
    };
    let epoch = epoch_of(state, &entry);
    let status = state.replicas.lock_unpoisoned().get(&entry.name).cloned();
    // A leader past its lease's deadline (or that has not taken it yet) is no leader to follow:
    // its followers look for the one that holds the lease (#778, #779).
    let fenced = status.is_none() && check_lease(state, &entry.name).is_err();
    if fenced && matches!(rest, ["log"] | ["base"]) {
        let mut reply = Reply::bytes(
            503,
            "text/plain; charset=utf-8",
            format!("{name}: this server does not hold the lease: it is no leader to follow\n")
                .into_bytes(),
        );
        reply.headers.push((EPOCH_HEADER, epoch.to_string()));
        return Ok(reply);
    }
    let reply = match rest {
        [] => Ok(json_reply(
            200,
            &json!({
                "dataset": entry.name,
                "timeline": position.timeline,
                "generation": position.generation,
                "length": position.length,
                "role": match (&status, fenced) {
                    (Some(_), _) => "follower",
                    (None, true) => "lease-expired",
                    (None, false) => "leader",
                },
                "following": status.as_ref().map(|s| {
                    let s = s.inner.lock_unpoisoned();
                    json!({ "timeline": s.timeline, "generation": s.generation, "offset": s.offset })
                }),
                "history": entry.location.as_deref().map(history).unwrap_or_default(),
                "sync": state.acks.json(&entry.name, state.options.sync_replicas),
                "epoch": epoch,
                // What the data is of: a follower's last applied leader, a leader's own (#779).
                "appliedEpoch": status.as_ref().map_or(epoch, |s| s.inner.lock_unpoisoned().applied_epoch),
                "failover": failover_json(),
            }),
        )),
        ["log"] => {
            // Noted as the read comes in, before it waits for a commit: the position asked
            // from is what the follower holds.
            if params.get("timeline") == Some(&position.timeline)
                && let (Some(follower), Some(g), offset) = (
                    params.get("follower"),
                    number(params, "generation")?,
                    number(params, "offset")?.unwrap_or(0),
                )
            {
                state
                    .acks
                    .note(&entry.name, follower, &position.timeline, g, offset);
            }
            log(state, store, &position.timeline, params)
        }
        ["base"] => base(state, &entry),
        _ => Err(HttpError(404, "Not found".to_owned())),
    };
    // Every answer says the epoch of this server's dataset: a follower refuses a leader with a
    // lower one than it has seen (#778). So do the 409 and 410 that send a follower to copy a
    // new base.
    let mut reply = match reply {
        Err(HttpError(status @ (409 | 410), message)) => Reply::bytes(
            status,
            "text/plain; charset=utf-8",
            format!("{message}\n").into_bytes(),
        ),
        other => other?,
    };
    reply.headers.push((EPOCH_HEADER, epoch.to_string()));
    let readers = readers(state, &[name, &entry.name]);
    reply
        .headers
        .push((READERS_HEADER, readers.name().to_owned()));
    Ok(reply)
}

/// Who may read a dataset on this server.
fn readers(state: &State, names: &[&str]) -> Readers {
    state
        .auth
        .as_ref()
        .map_or(Readers::Anyone, |auth| auth.readers(names))
}

/// The file of a store directory that lists the timelines it was promoted from (#217): a
/// JSON array, each entry the `parent` timeline and the position on it (`generation`,
/// `offset`) the replica had applied when it was promoted, and the position on its own
/// `timeline` (`fromGeneration`, `fromLength`) where its log goes on from there. A copy of a
/// base (taken by a follower) carries it on.
const HISTORY: &str = "HISTORY";

/// The promotions in the history of the store directory `dir`, oldest first.
fn history(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join(HISTORY))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
        .unwrap_or_default()
}

/// Written to a temporary file, synced, and renamed over the old one.
fn write_history(dir: &Path, history: &[Value]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.join("HISTORY.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(serde_json::to_string_pretty(history)?.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, dir.join(HISTORY))
}

/// Where a follower at `p` goes on reading on `target`, by the promotions of `history`: a
/// promotion from its timeline at its very position, then (for a chain) one from that
/// timeline at the position that one started from, and so on. `None` when no chain of them
/// starts where the follower is: it was behind or ahead of the replica promoted.
fn continued(history: &[Value], p: &Position, target: &str) -> Option<(String, u64, u64)> {
    if p.skip > 0 {
        return None;
    }
    let mut at = (p.timeline.clone(), p.generation, p.offset);
    for _ in 0..history.len() {
        let next = history.iter().find(|h| {
            h["parent"] == at.0.as_str()
                && h["generation"].as_u64() == Some(at.1)
                && h["offset"].as_u64() == Some(at.2)
        })?;
        at = (
            next["timeline"].as_str()?.to_owned(),
            next["fromGeneration"].as_u64()?,
            next["fromLength"].as_u64()?,
        );
        if at.0 == target {
            return Some(at);
        }
    }
    None
}

/// `POST /$/replication/{name}/promote` on a follower (#217): makes its copy the leader. The
/// follower stops reading its leader's log, its copy (which has a timeline of its own) takes
/// writes, and the copy's history notes the promotion: the leader's timeline and the
/// position on it that the copy holds, and where the copy's own log stands. Followers of the
/// old leader that hold exactly that position go on from there (see [`Follower::find_leader`]);
/// the others copy a new base. The copy's epoch is raised above every epoch it has seen
/// (#778), so a follower that has read from it no longer reads from the old leader. The old
/// leader must not take writes again all the same (its clients and the followers that have
/// not seen the new one still reach it): stop it first.
///
/// `at`: the epoch of the lease an election took (#779); the epoch is at least that.
fn promote(state: &Arc<State>, name: &str, at: Option<Epoch>) -> Result<Reply, HttpError> {
    let not_replica = || {
        HttpError(
            409,
            format!("{name} is not a read replica: there is nothing to promote"),
        )
    };
    let status = state
        .replicas
        .lock_unpoisoned()
        .get(name)
        .cloned()
        .ok_or_else(not_replica)?;
    if !status.serving() {
        return Err(HttpError(
            409,
            format!("{name} is still copying its first base: there is nothing to promote yet"),
        ));
    }
    // The follower waits for this lock to apply a read; it stops once it sees `stop`, set
    // when the promotion is written down. A promotion that fails leaves it following.
    let _applying = status.applying.lock_unpoisoned();
    // Another promotion may have been first.
    if !state
        .replicas
        .lock_unpoisoned()
        .get(name)
        .is_some_and(|s| Arc::ptr_eq(s, &status))
    {
        return Err(not_replica());
    }
    let mut position = Position::read(&status.location, name)
        .ok_or_else(|| HttpError(500, format!("{name} has no replica position on disk")))?;
    let dir = status.location.join(&position.dir);
    let entry = state
        .registry
        .read_unpoisoned()
        .datasets
        .get(name)
        .cloned()
        .filter(|e| e.location.as_deref() == Some(dir.as_path()))
        .ok_or_else(not_replica)?;
    let own = match entry.engine.store() {
        Dataset::TripleTrail(store) => store.log_position(),
        _ => None,
    }
    .ok_or_else(|| HttpError(500, format!("{name}'s copy has no write-ahead log")))?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    // Above every epoch this copy has seen (#778): followers that see the promoted leader
    // refuse the old one from then on. Raised first: an epoch raised by a promotion that then
    // fails fences nothing that was a leader.
    let epoch = failover::next_epoch(failover::read_epoch(&dir).max(position.epoch), at);
    let failed = |e: std::io::Error| HttpError(500, format!("promoting {name}: {e}"));
    failover::write_epoch(&dir, epoch).map_err(failed)?;
    let mut promotions = history(&dir);
    let promotion = json!({
        "parent": position.timeline,
        "generation": position.generation,
        // A follower still skipping transactions its base held matches no other's position.
        "offset": (position.skip == 0).then_some(position.offset),
        "timeline": own.timeline,
        "fromGeneration": own.generation,
        "fromLength": own.length,
        "promoted": millis,
        "epoch": epoch,
    });
    promotions.push(promotion.clone());
    write_history(&dir, &promotions).map_err(failed)?;
    position.promoted = true;
    position.epoch = epoch;
    if let Err(e) = position.write(&status.location, name) {
        promotions.pop();
        let _ = write_history(&dir, &promotions);
        return Err(failed(e));
    }
    status.stop.store(true, Ordering::SeqCst);
    state.replicas.lock_unpoisoned().remove(name);
    // A leader that rejoined as a follower (#781) refused writes of its own.
    if let Dataset::TripleTrail(store) = entry.engine.store() {
        let _ = store.refuse_own_writes(false);
    }
    state.registry.write_unpoisoned().datasets.insert(
        name.to_owned(),
        Arc::new(Entry::new(
            name.to_owned(),
            entry.engine.clone(),
            Some(dir),
            Mode::ReadWrite,
        )),
    );
    eprintln!(
        "{name}: promoted to a leader on timeline {}, from {}:{} on timeline {}",
        own.timeline, position.generation, position.offset, position.timeline
    );
    if !crate::shapes::has_shapes(state, &entry) {
        let there = status.inner.lock_unpoisoned().leader_shapes.clone();
        eprintln!("{name}: {}", shapes_missing(name, there.as_deref()));
    }
    Ok(json_reply(
        200,
        &json!({
            "dataset": name,
            "timeline": own.timeline,
            "generation": own.generation,
            "length": own.length,
            "epoch": epoch,
            "promotion": promotion,
        }),
    ))
}

/// The lease this server holds on the dataset `name` ([`crate::Handle::fence`]), if any.
pub(crate) fn lease(state: &State, name: &str) -> Option<Arc<Lease>> {
    state.leases.lock_unpoisoned().get(name).cloned()
}

/// Refuses a write (503) to the dataset `name` when this server holds a lease on it whose
/// deadline has passed (#778).
pub(crate) fn check_lease(state: &State, name: &str) -> Result<(), HttpError> {
    // Not in its failover cluster yet (#781). Looked at before the lease, which is there by the
    // time the dataset is no longer pending: the other way round, a write in between sees neither
    // (#1145).
    if state.failover_pending.lock_unpoisoned().contains(name) {
        return Err(lease_lost(name));
    }
    match lease(state, name) {
        Some(l) if !l.valid() => Err(lease_lost(name)),
        _ => Ok(()),
    }
}

fn lease_lost(name: &str) -> HttpError {
    HttpError(
        503,
        format!(
            "This server's lease on {name} has run out: it takes no writes until it holds the lease again (another server may be the leader now)"
        ),
    )
}

/// `reply`, the answer to a write that is on this server's disk, unless the lease's deadline
/// has passed by now: then a 503, for the write is not acknowledged (#778).
pub(crate) fn unless_lease_lost(lease: Option<&Lease>, name: &str, reply: Reply) -> Reply {
    match lease {
        Some(l) if !l.valid() => {
            let message = format!(
                "The write is on this server's disk, but this server's lease on {name} ran out before it was acknowledged: it is not acknowledged (another server may be the leader now)\n"
            );
            Reply::bytes(503, "text/plain; charset=utf-8", message.into_bytes())
        }
        _ => reply,
    }
}

/// [`crate::Handle::fence`]: takes the lease for the dataset `name`, served writable from a
/// directory, with an epoch above the one in its `EPOCH` file, and writes the epoch there.
pub(crate) fn fence(
    state: &Arc<State>,
    name: &str,
    backend: Arc<dyn LeaseBackend>,
    timing: Timing,
) -> Result<Epoch, String> {
    let entry = state
        .registry
        .read_unpoisoned()
        .datasets
        .get(name)
        .cloned()
        .ok_or_else(|| format!("no dataset {name}"))?;
    if entry.mode != Mode::ReadWrite || state.replicas.lock_unpoisoned().contains_key(name) {
        return Err(format!(
            "{name} is not served writable: there are no writes to fence"
        ));
    }
    let dir = entry
        .location
        .clone()
        .ok_or_else(|| format!("{name} is not on disk: it has no epoch to keep"))?;
    let own = failover::read_epoch(&dir);
    let lease = Lease::acquire(backend, own, timing).ok_or_else(|| {
        format!("the lease for {name} is held by another server, or out of reach")
    })?;
    let epoch = lease.epoch();
    if let Err(e) = failover::write_epoch(&dir, epoch) {
        lease.release();
        return Err(format!("writing the epoch of {name}: {e}"));
    }
    let lease = Arc::new(lease);
    lease.keep_renewing();
    if let Some(old) = state
        .leases
        .lock_unpoisoned()
        .insert(name.to_owned(), Arc::clone(&lease))
    {
        old.release();
    }
    Ok(epoch)
}

/// The epoch of the dataset `entry` on this server (#778): a follower's is the highest it has
/// seen; a leader's is in its directory (0 without one).
fn epoch_of(state: &State, entry: &Entry) -> Epoch {
    let status = state.replicas.lock_unpoisoned().get(&entry.name).cloned();
    if let Some(status) = status {
        return status.inner.lock_unpoisoned().epoch;
    }
    entry.location.as_deref().map_or(0, failover::read_epoch)
}

/// The header that carries a leader's epoch.
const EPOCH_HEADER: &str = "X-TripleTrail-Epoch";

/// The header that says who may read the dataset on the leader ([`Readers::name`]).
const READERS_HEADER: &str = "X-TripleTrail-Readers";

/// The answer to a write under `--failover` that fewer than `--sync-replicas` replicas hold
/// in time (#779): not acknowledged, though it is on the leader's disk.
pub(crate) fn too_few_replicas(name: &str, held: usize, replicas: usize) -> Reply {
    let message = format!(
        "The write is on this server's disk, but only {held} of {replicas} replica(s) of {name} held it in time: it is not acknowledged (--failover never answers a write its replicas do not hold)\n"
    );
    Reply::bytes(503, "text/plain; charset=utf-8", message.into_bytes())
}

/// Whether this server follows the dataset `name` (a replica, copied or still copying).
pub(crate) fn is_follower(state: &State, name: &str) -> bool {
    state.replicas.lock_unpoisoned().contains_key(name)
}

/// Where this server stands on the dataset `name`, for an election (#779): a follower's
/// position on the timeline it follows (`None` before its first copy), a leader's on its own.
pub(crate) fn standing(state: &State, name: &str) -> Option<failover::election::Standing> {
    let status = state.replicas.lock_unpoisoned().get(name).cloned();
    if let Some(status) = status {
        let s = status.inner.lock_unpoisoned();
        return s.serving.then(|| failover::election::Standing {
            timeline: s.timeline.clone(),
            generation: s.generation,
            offset: s.offset,
            epoch: s.epoch,
            applied: s.applied_epoch,
        });
    }
    let entry = state
        .registry
        .read_unpoisoned()
        .datasets
        .get(name)
        .cloned()?;
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        return None;
    };
    let p = store.log_position()?;
    // A leader's data is of its own epoch.
    let epoch = epoch_of(state, &entry);
    Some(failover::election::Standing {
        timeline: p.timeline,
        generation: p.generation,
        offset: p.length,
        epoch,
        applied: epoch,
    })
}

/// Under `--failover`, a leader serving the dataset `name` takes no writes until it holds the
/// lease (#779).
pub(crate) fn fence_until_elected(
    state: &State,
    name: &str,
    backend: Arc<dyn LeaseBackend>,
    timing: Timing,
) {
    if is_follower(state, name) {
        return;
    }
    let Some(entry) = state.registry.read_unpoisoned().datasets.get(name).cloned() else {
        return;
    };
    let epoch = epoch_of(state, &entry);
    state
        .leases
        .lock_unpoisoned()
        .entry(name.to_owned())
        .or_insert_with(|| Arc::new(Lease::unheld(backend, epoch, timing)));
}

/// This server, elected (#779), becomes the leader of the dataset `name` under `lease`: a
/// follower is promoted at the lease's epoch; a leader writes the epoch and takes writes again.
/// The lease is in place before the dataset takes a write.
pub(crate) fn take_over(state: &Arc<State>, name: &str, lease: &Arc<Lease>) -> Result<(), String> {
    let previous = state
        .leases
        .lock_unpoisoned()
        .insert(name.to_owned(), Arc::clone(lease));
    let done = if is_follower(state, name) {
        promote(state, name, Some(lease.epoch()))
            .map(|_| ())
            .map_err(|HttpError(_, m)| m)
    } else {
        state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .and_then(|e| e.location.clone())
            .ok_or_else(|| format!("{name} is not on disk"))
            .and_then(|dir| {
                failover::write_epoch(&dir, lease.epoch())
                    .map_err(|e| format!("writing the epoch of {name}: {e}"))
            })
    };
    if done.is_err() {
        let mut leases = state.leases.lock_unpoisoned();
        match previous {
            Some(p) => leases.insert(name.to_owned(), p),
            None => leases.remove(name),
        };
    }
    done
}

/// An old leader rejoins as a follower (#781, decision record 0012, decision 6): this server
/// serves the dataset `name` as a leader without its lease (it takes no writes), and another
/// member, `holder`, holds the lease at a higher epoch, `epoch`. It follows the members of the
/// cluster (`urls`, the holder's first) from where its own data stands: on its own timeline, at
/// the end of its log. The follower's rules decide the rest: when the holder was promoted from
/// this timeline at exactly that position (its history says so), it reads the holder's log from
/// there; otherwise (this server holds writes past the promotion, which were never
/// acknowledged) it copies a new base, and nothing of its own timeline past the promotion is
/// kept. Its copy then stays a follower through restarts ([`rejoined_replicas`]).
pub(crate) fn rejoin(
    state: &Arc<State>,
    name: &str,
    urls: &[String],
    token: Option<String>,
    wait: Duration,
    epoch: Epoch,
) -> Result<(), String> {
    if is_follower(state, name) {
        return Ok(());
    }
    let location = state
        .options
        .location
        .clone()
        .ok_or("following needs --location")?;
    let entry = state
        .registry
        .read_unpoisoned()
        .datasets
        .get(name)
        .cloned()
        .ok_or_else(|| format!("no dataset {name}"))?;
    let dir = entry
        .location
        .clone()
        .ok_or_else(|| format!("{name} is not on disk"))?;
    let dir_name = dir
        .strip_prefix(&location)
        .ok()
        .and_then(|d| d.to_str())
        .filter(|d| !d.is_empty() && !d.contains(std::path::MAIN_SEPARATOR))
        .ok_or_else(|| {
            format!(
                "{name} is served from {}, not from a directory of --location: it cannot follow from its own data",
                dir.display()
            )
        })?
        .to_owned();
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        return Err(format!("{name} is not a TripleTrail store"));
    };
    let mut follow = Follow::parse(&format!("{name}={}", urls[0]), token, wait)?;
    for url in &urls[1..] {
        follow.add_url(url)?;
    }
    // No write is taken from here on, and none still running commits after the position is
    // read: the dataset is served read-only, then its store refuses writes but its leader's
    // log, once a running write has committed and is on disk. The lease (not held) stays until it
    // follows.
    let handle = Handle {
        state: Arc::clone(state),
    };
    handle.attach_as(
        name,
        entry.engine.clone(),
        Some(dir.clone()),
        Mode::ReadOnly,
    );
    let refused = store.refuse_own_writes(true);
    let undo = |e: String| {
        let _ = store.refuse_own_writes(false);
        handle.attach_as(name, entry.engine.clone(), Some(dir.clone()), entry.mode);
        e
    };
    refused.map_err(|e| undo(format!("the last writes of {name} are not on disk: {e}")))?;
    let own = store
        .log_position()
        .ok_or_else(|| undo(format!("{name} has no write-ahead log")))?;
    // A log just started (a checkpoint, at the shutdown say) holds what the end of the one
    // before held: that is where a promotion from this server's data noted it.
    let (generation, offset) = match own.generation.checked_sub(1) {
        Some(before) if own.length == 0 => match store.read_log(before, 0, 1) {
            Ok(LogRead::Bytes { end, .. }) => (before, end),
            _ => (own.generation, 0),
        },
        _ => (own.generation, own.length),
    };
    let applied = failover::read_epoch(&dir);
    let position = Position {
        dir: dir_name,
        timeline: own.timeline,
        generation,
        offset,
        skip: 0,
        promoted: false,
        epoch: epoch.max(applied),
        applied,
    };
    position
        .write(&location, name)
        .map_err(|e| undo(format!("writing the position of {name}: {e}")))?;
    eprintln!(
        "{name}: another member holds the lease at epoch {epoch}, above this server's {applied}: rejoining as a follower of {}, from {}:{} on timeline {}",
        follow.url(),
        position.generation,
        position.offset,
        position.timeline
    );
    start_following(
        &handle,
        &location,
        follow,
        Some((position, entry.engine.clone())),
    )
    .map_err(|e| {
        let _ = std::fs::remove_file(Position::file(&location, name));
        undo(e.to_string())
    })?;
    if let Some(lease) = state.leases.lock_unpoisoned().remove(name) {
        lease.release();
    }
    Ok(())
}

/// The datasets of `location` that an old leader rejoined as a follower ([`rejoin`]), or that
/// follow a leader anyway: each `NAME.replica` there that is not promoted. Under `--failover`,
/// a start follows them, though the command line still names one a `--dataset` (the first
/// leader's).
pub fn rejoined_replicas(location: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(location) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let name = file.strip_suffix(".replica")?;
            Position::read(location, name)
                .is_some_and(|p| !p.promoted)
                .then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names
}

fn number(params: &Params, name: &str) -> Result<Option<u64>, HttpError> {
    params
        .get(name)
        .map(|v| {
            v.parse()
                .map_err(|_| HttpError::bad_request(format!("{name} takes a number, not {v:?}")))
        })
        .transpose()
}

fn log(state: &State, store: &Store, timeline: &str, params: &Params) -> Result<Reply, HttpError> {
    let asked = params
        .get("timeline")
        .ok_or_else(|| HttpError::bad_request("give the timeline"))?;
    if asked != timeline {
        return Err(HttpError(
            409,
            format!("the dataset is on timeline {timeline} now, not {asked}: copy a new base"),
        ));
    }
    let generation = number(params, "generation")?
        .ok_or_else(|| HttpError::bad_request("give the generation"))?;
    let offset = number(params, "offset")?.unwrap_or(0);
    let max = number(params, "max")?.map_or(MAX_READ, |m| m.clamp(1, 1 << 30) as usize);
    let wait = number(params, "wait")?
        .map_or(Duration::ZERO, |ms| Duration::from_millis(ms).min(MAX_WAIT));
    let deadline = Instant::now() + wait;
    loop {
        let seen = state.acks.commits();
        let read = store
            .read_log(generation, offset, max)
            .map_err(|e| HttpError(500, e.to_string()))?;
        match read {
            LogRead::Gone => {
                return Err(HttpError(
                    410,
                    format!(
                        "the log of generation {generation} is gone (or shorter than {offset} bytes): copy a new base"
                    ),
                ));
            }
            LogRead::Bytes {
                bytes,
                end,
                retired,
            } => {
                if bytes.is_empty()
                    && !retired
                    && Instant::now() < deadline
                    && !state.stopping.load(Ordering::Relaxed)
                {
                    // Woken by the next write this server answers; and looks again every
                    // 20 ms anyway, for writes that come another way.
                    state.acks.wait_commit(seen, Duration::from_millis(20));
                    continue;
                }
                let mut reply = Reply::bytes(200, "application/octet-stream", bytes);
                reply
                    .headers
                    .push(("X-TripleTrail-Log-End", end.to_string()));
                // A follower of an older format stops rather than misread the entries (#221).
                reply.headers.push((
                    "X-TripleTrail-Store-Format",
                    tripletrail::store::STORE_FORMAT.to_string(),
                ));
                reply
                    .headers
                    .push(("X-TripleTrail-Log-Retired", retired.to_string()));
                return Ok(reply);
            }
        }
    }
}

/// A base backup of the dataset, as a tar archive written while it is sent: saved into a
/// directory of its own first (next to the backups, or the datasets), deleted once sent.
fn base(state: &State, entry: &Entry) -> Result<Reply, HttpError> {
    let Dataset::TripleTrail(store) = entry.engine.store() else {
        unreachable!("checked");
    };
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = state
        .options
        .backup_dir
        .clone()
        .or_else(|| state.options.location.clone())
        .unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&parent).map_err(|e| HttpError(500, e.to_string()))?;
    let dir = parent.join(format!(
        ".replica-base-{}-{}-{}",
        entry.name,
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = store.save_base(&dir) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(HttpError(
            500,
            format!("saving a base of {}: {e}", entry.name),
        ));
    }
    let (reader, writer) = std::io::pipe().map_err(|e| HttpError(500, e.to_string()))?;
    std::thread::spawn(move || {
        let mut tar = tar::Builder::new(writer);
        tar.follow_symlinks(false);
        // A follower that hangs up ends the copy.
        let _ = tar.append_dir_all(".", &dir).and_then(|()| tar.finish());
        drop(tar);
        let _ = std::fs::remove_dir_all(&dir);
    });
    Ok(Reply {
        status: 200,
        content_type: Some("application/x-tar".to_owned()),
        body: Box::new(reader),
        length: None,
        headers: Vec::new(),
    })
}

/// Waits until the read replica `name` has applied its leader's log up to `version` (a
/// `TripleTrail-Min-Version` header: `timeline:generation:length`, as the leader's
/// `TripleTrail-Version` gave it after a write), for up to 10 s (503 then). Datasets that are
/// not replicas answer at once: they hold every write made to them.
pub(crate) fn await_version(state: &State, name: &str, version: &str) -> Result<(), HttpError> {
    let Some(status) = state.replicas.lock_unpoisoned().get(name).cloned() else {
        return Ok(());
    };
    let parsed = version.split(':').collect::<Vec<_>>();
    let (timeline, generation, length) = match parsed.as_slice() {
        [t, g, l] => match (g.parse::<u64>(), l.parse::<u64>()) {
            (Ok(g), Ok(l)) if !t.is_empty() => (*t, g, l),
            _ => return Err(bad_version(version)),
        },
        _ => return Err(bad_version(version)),
    };
    // What the replica knows now: done, or a version it cannot reach by waiting.
    let check = || -> Option<Result<(), HttpError>> {
        let s = status.inner.lock_unpoisoned();
        if !s.serving {
            return None;
        }
        if s.timeline != timeline {
            return Some(Err(HttpError(
                503,
                format!(
                    "{name} follows timeline {} of its leader, not {timeline}: the leader's dataset was replaced",
                    s.timeline
                ),
            )));
        }
        if (s.generation, s.offset) >= (generation, length) {
            return Some(Ok(()));
        }
        None
    };
    if let Some(done) = check() {
        return done;
    }
    // Each wait holds a worker thread: at most half of the server's wait, on all its replicas
    // together; the others answer at once.
    let cap = (state.options.threads / 2).max(1);
    struct Waiting<'a>(&'a std::sync::atomic::AtomicUsize);
    impl Drop for Waiting<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    if state.replica_waits.fetch_add(1, Ordering::SeqCst) >= cap {
        state.replica_waits.fetch_sub(1, Ordering::SeqCst);
        return Err(HttpError(
            503,
            format!(
                "{name} has not applied the leader's log up to {version} yet, and enough requests wait for it already"
            ),
        ));
    }
    let _waiting = Waiting(&state.replica_waits);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(done) = check() {
            return done;
        }
        if Instant::now() >= deadline || state.stopping.load(Ordering::Relaxed) {
            return Err(HttpError(
                503,
                format!("{name} has not applied the leader's log up to {version} yet"),
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn bad_version(version: &str) -> HttpError {
    HttpError::bad_request(format!(
        "TripleTrail-Min-Version takes timeline:generation:length (the TripleTrail-Version of a write), not {version:?}"
    ))
}

/// A dataset to follow: served as `name`, copied from the leader's dataset at one of `urls`
/// (`http://leader:7878/ds`). With more than one, the follower reads from the first that
/// answers, and moves to another when that one is down or on another timeline, as long as
/// the other is the leader of its timeline or of one promoted from it (see [`promote`]).
#[derive(Clone, Debug)]
pub struct Follow {
    pub name: String,
    pub urls: Vec<String>,
    /// The URL read from now.
    current: usize,
    /// The leader's admin token (or an API key of its admin group).
    pub token: Option<String>,
    /// How long a read of the leader's log waits for a commit before the follower asks again.
    pub wait: Duration,
    /// How much of the leader's log one read asks for; lowered in tests.
    #[doc(hidden)]
    pub max_read: usize,
}

impl Follow {
    /// `NAME=URL`.
    pub fn parse(arg: &str, token: Option<String>, wait: Duration) -> Result<Self, String> {
        let (name, url) = arg
            .split_once('=')
            .filter(|(n, u)| !n.is_empty() && !u.is_empty())
            .ok_or_else(|| format!("--follow {arg:?}: give NAME=URL (http://leader:7878/ds)"))?;
        let mut follow = Self {
            name: name.to_owned(),
            urls: Vec::new(),
            current: 0,
            token,
            wait,
            max_read: MAX_READ,
        };
        follow.add_url(url)?;
        Ok(follow)
    }

    /// Adds another URL of the leader's dataset (a server that is, or may be promoted to,
    /// the leader): `--follow kg=URL1,URL2`.
    pub fn add_url(&mut self, url: &str) -> Result<(), String> {
        let url = url.trim_end_matches('/');
        if !url.rsplit_once('/').is_some_and(|(base, d)| {
            !d.is_empty() && (base.starts_with("http://") || base.starts_with("https://"))
        }) {
            return Err(format!(
                "--follow {}={url}: the URL is the leader's dataset, as http://leader:7878/ds",
                self.name
            ));
        }
        if !self.urls.iter().any(|u| u == url) {
            self.urls.push(url.to_owned());
        }
        Ok(())
    }

    /// The URL read from now.
    pub fn url(&self) -> &str {
        &self.urls[self.current]
    }

    fn get(&self, agent: &ureq::Agent, path: &str) -> Get {
        self.get_at(agent, self.current, path)
    }

    /// A GET of `/$/replication/{dataset}{path}` on the server of the `i`th URL.
    fn get_at(&self, agent: &ureq::Agent, i: usize, path: &str) -> Get {
        #[allow(clippy::expect_used, reason = "add_url keeps only URLs with a slash")]
        let (base, dataset) = self.urls[i].rsplit_once('/').expect("checked by add_url");
        self.authorized(agent.get(&format!("{base}/$/replication/{dataset}{path}")))
    }

    /// The shapes of the leader's dataset that a replica does not copy (#2179), for a line of
    /// the log: its shape pack, its own shapes, or both. Empty when it has neither.
    fn leader_shapes(&self, agent: &ureq::Agent) -> Result<Option<String>, BoxError> {
        let (base, dataset) = self.url().rsplit_once('/').ok_or("no dataset URL")?;
        let get = |path: &str| -> Result<Value, BoxError> {
            let url = format!("{base}/$/datasets/{dataset}/shapes/{path}");
            let mut answer = self
                .authorized(agent.get(&url))
                .config()
                .timeout_global(Some(Duration::from_secs(5)))
                .build()
                .call()?;
            Ok(serde_json::from_str(&answer.body_mut().read_to_string()?)?)
        };
        let pack = get("pack")?;
        let pack = pack["name"]
            .as_str()
            .filter(|_| pack["installed"] == true)
            .map(|name| {
                let version = pack["version"].as_str().unwrap_or_default();
                format!("the shape pack {name}@{version}")
            });
        let own = get("files")?["files"]
            .as_array()
            .is_some_and(|files| !files.is_empty())
            .then(|| "shapes of its own".to_owned());
        let both: Vec<String> = pack.into_iter().chain(own).collect();
        Ok((!both.is_empty()).then(|| both.join(" and ")))
    }

    fn authorized(&self, request: Get) -> Get {
        match &self.token {
            Some(t) => request.header("Authorization", &format!("Bearer {t}")),
            None => request,
        }
    }
}

/// How a follower is doing, for `/$/status` and `/$/datasets/{name}`.
#[derive(Debug)]
pub(crate) struct Status {
    inner: Mutex<StatusInner>,
    /// Where the follower keeps its copy and position.
    location: PathBuf,
    /// Set by a promotion: the follower stops.
    stop: std::sync::atomic::AtomicBool,
    /// Held while the follower applies a read and writes its position down, so that a
    /// promotion sees neither half done.
    applying: Mutex<()>,
}

#[derive(Debug, Default)]
struct StatusInner {
    /// The URL of the leader read from.
    leader: String,
    state: &'static str,
    timeline: String,
    generation: u64,
    offset: u64,
    /// The length of the log being read, as the leader last said; none until it has (at a
    /// start, and after a new base or a move to the next log).
    end: Option<u64>,
    retired: bool,
    /// Transactions applied since the server started, and bases copied.
    applied: u64,
    bases: u64,
    /// The commit time (by the leader's clock) of the last transaction applied.
    last_commit: Option<u64>,
    last_contact: Option<SystemTime>,
    /// When the follower last had everything the leader had on disk.
    caught_up: Option<SystemTime>,
    error: Option<String>,
    /// How much of a transaction longer than one read is collected so far (#1594).
    collected: u64,
    /// Whether a copy is served (none until the first base is in place).
    serving: bool,
    /// The highest epoch of a leader seen (#778).
    epoch: Epoch,
    /// The epoch of the leader whose log or base was last applied (#779).
    applied_epoch: Epoch,
    /// The shapes the leader has that a replica does not copy, as the leader said when this
    /// server began to follow it ([`Follow::leader_shapes`]); none when it had none, or was
    /// not asked.
    leader_shapes: Option<String>,
}

impl Status {
    fn set(&self, f: impl FnOnce(&mut StatusInner)) {
        f(&mut self.inner.lock_unpoisoned());
    }

    /// Whether a copy is served yet.
    pub(crate) fn serving(&self) -> bool {
        self.inner.lock_unpoisoned().serving
    }

    pub(crate) fn json(&self) -> Value {
        let s = self.inner.lock_unpoisoned();
        // Not known: not caught up (#1610).
        let left = s
            .end
            .filter(|_| !s.retired)
            .map(|end| end.saturating_sub(s.offset));
        let seconds = |t: Option<SystemTime>| {
            t.and_then(|t| SystemTime::now().duration_since(t).ok())
                .map(|d| d.as_secs_f64())
        };
        let millis = |t: Option<SystemTime>| {
            t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
        };
        json!({
            "leader": s.leader,
            "state": s.state,
            "timeline": s.timeline,
            "generation": s.generation,
            "offset": s.offset,
            "leaderLength": s.end,
            "behindBytes": left,
            "lagSeconds": if left == Some(0) { Some(0.0) } else { seconds(s.caught_up) },
            "collectedBytes": s.collected,
            "applied": s.applied,
            "bases": s.bases,
            "lastCommit": s.last_commit,
            "lastContact": millis(s.last_contact),
            "epoch": s.epoch,
            "error": s.error,
        })
    }
}

/// Where a follower is, kept in `<location>/<name>.replica` so that a restart goes on from
/// there: the store directory holding the copy, and the position in the leader's logs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Position {
    /// The directory's name in the location.
    dir: String,
    timeline: String,
    generation: u64,
    offset: u64,
    /// Transactions at the start of the log that the base holds already.
    skip: u64,
    /// Promoted to a leader ([`promote`]): served writable, no longer following.
    promoted: bool,
    /// The highest epoch of a leader seen (#778): a leader with a lower one is not read from.
    epoch: Epoch,
    /// The epoch of the leader whose log or base was last applied (#779): what the copy's
    /// data is of, for an election. Lower than `epoch` while a newer leader's base is still
    /// to be copied.
    applied: Epoch,
}

impl Position {
    fn file(location: &Path, name: &str) -> PathBuf {
        location.join(format!("{name}.replica"))
    }

    fn read(location: &Path, name: &str) -> Option<Self> {
        let text = std::fs::read_to_string(Self::file(location, name)).ok()?;
        let v: Value = serde_json::from_str(&text).ok()?;
        Some(Self {
            dir: v["dir"].as_str()?.to_owned(),
            timeline: v["timeline"].as_str()?.to_owned(),
            generation: v["generation"].as_u64()?,
            offset: v["offset"].as_u64()?,
            skip: v["skip"].as_u64()?,
            promoted: v["promoted"].as_bool().unwrap_or(false),
            epoch: v["epoch"].as_u64().unwrap_or(0),
            applied: v["applied"].as_u64().unwrap_or(0),
        })
    }

    /// Written to a temporary file, synced, and renamed over the old one. Applying again what
    /// a crash kept from being written down changes nothing (see [`Engine::apply_logged`]).
    fn write(&self, location: &Path, name: &str) -> std::io::Result<()> {
        use std::io::Write;
        let path = Self::file(location, name);
        let tmp = path.with_extension("replica.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(
            json!({
                "dir": self.dir,
                "timeline": self.timeline,
                "generation": self.generation,
                "offset": self.offset,
                "skip": self.skip,
                "promoted": self.promoted,
                "epoch": self.epoch,
                "applied": self.applied,
            })
            .to_string()
            .as_bytes(),
        )?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// The start of a transaction longer than one read of the log (#1594), kept in
/// `<location>/<name>.replica-log` until its end is there: then it is applied from the file,
/// in one commit. The follower's position stays at its start until that commit, so after a
/// crash the transaction is read again. The file is deleted when this is dropped.
struct Collected {
    path: PathBuf,
    file: std::fs::File,
    /// How much of the file is the log's: a failed write may leave more.
    len: u64,
    scan: LogScan,
}

impl Collected {
    fn file(location: &Path, name: &str) -> PathBuf {
        location.join(format!("{name}.replica-log"))
    }

    fn new(location: &Path, name: &str) -> std::io::Result<Self> {
        let path = Self::file(location, name);
        Ok(Self {
            file: std::fs::File::create(&path)?,
            path,
            len: 0,
            scan: LogScan::default(),
        })
    }

    fn add(&mut self, bytes: &[u8]) -> Result<(), BoxError> {
        use std::io::{Seek, Write};
        self.file
            .seek(std::io::SeekFrom::Start(self.len))
            .and_then(|_| self.file.write_all(bytes))
            .map_err(|e| {
                format!(
                    "collecting a long transaction in {}: {e}",
                    self.path.display()
                )
            })?;
        // Only as a whole: bytes that are no log leave what is collected as it was.
        let mut scan = self.scan.clone();
        scan.feed(bytes)?;
        self.scan = scan;
        self.len += bytes.len() as u64;
        Ok(())
    }

    /// Reads the complete entries.
    fn read(&self) -> std::io::Result<impl std::io::BufRead + use<>> {
        use std::io::Read;
        let file = std::fs::File::open(&self.path)?;
        Ok(std::io::BufReader::with_capacity(
            1 << 20,
            file.take(self.scan.complete()),
        ))
    }
}

impl Drop for Collected {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The epoch a leader's answer gives (`X-TripleTrail-Epoch`); 0 from a leader that gives none
/// (an older build, or a dataset never promoted).
fn leader_epoch<B>(response: &ureq::http::Response<B>) -> Epoch {
    response
        .headers()
        .get(EPOCH_HEADER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// The line a replica logs when it lets more people read its copy (`here`) than the leader at
/// `url` lets read the dataset (`there`): a replica takes over the data, not the access rules.
fn wider_than_leader(url: &str, there: Readers, here: Readers) -> Option<String> {
    let there = match there {
        _ if here >= there => return None,
        Readers::Policies => "policies decide who reads what",
        _ => "only callers with credentials may read",
    };
    let here = if here == Readers::Anyone {
        "anyone who reaches it"
    } else {
        "every caller with credentials"
    };
    Some(format!(
        "warning: on {url} {there}, but this replica lets {here} read the whole copy. A replica enforces only its own --auth-config: start it with the leader's configuration and policy files"
    ))
}

/// The line a replica logs as it starts to follow the leader at `url`, which has the shapes
/// `there` ([`Follow::leader_shapes`]; an error when it did not say): they are not copied
/// (#2179).
fn shapes_not_copied(url: &str, there: Result<Option<String>, BoxError>) -> Option<String> {
    let what = match there {
        Ok(None) => return None,
        Ok(Some(shapes)) => format!("{url} has {shapes}, which a replica does not copy"),
        Err(e) => format!(
            "a replica does not copy its leader's shape pack or own shapes, and {url} did not say whether it has any ({e})"
        ),
    };
    Some(format!(
        "warning: {what}: the Map, Search, Records and the REST API use the generated shapes here. After a promotion, put them on this server"
    ))
}

/// The line a promotion logs on a server without a shape pack or own shapes (#2179); `there`
/// is what its leader had, when it said.
fn shapes_missing(name: &str, there: Option<&str>) -> String {
    let what = match there {
        Some(shapes) => format!("its old leader had {shapes}, and this server has none"),
        None => "this server has no shape pack and no own shapes for it, and a replica does not copy its leader's".to_owned(),
    };
    format!(
        "warning: {what}: if they are missed, put them here with PUT /$/datasets/{name}/shapes/pack and PUT /$/datasets/{name}/shapes/files"
    )
}

/// Refuses the leader at `url`, of epoch `leader`, when this follower has seen a higher
/// epoch (`seen`): it is an old leader, which a newer one has replaced (#778).
fn refuse_lower(url: &str, leader: Epoch, seen: Epoch) -> Result<(), BoxError> {
    if leader < seen {
        return Err(format!(
            "{url} is a leader of epoch {leader}, lower than epoch {seen} that this follower has seen: an old leader, not read from"
        )
        .into());
    }
    Ok(())
}

/// A follower: opened or copied, then kept up to date on a thread of its own.
struct Follower {
    follow: Follow,
    location: PathBuf,
    handle: Handle,
    agent: ureq::Agent,
    status: Arc<Status>,
    position: Position,
    engine: Engine,
    /// The transaction being collected, from the position on.
    collected: Option<Collected>,
    /// Names this follower to the leader, which counts it for `--sync-replicas`.
    id: String,
    /// The failures logged so far (#842).
    log: RetryLog,
    /// Whether the leader has answered a read of the log since this server started.
    answered: bool,
    /// Who may read the dataset on the leader, as far as it said.
    leader_readers: Option<Readers>,
}

/// How often a follower that cannot read from the leader logs it (#842): it retries every
/// second in a failover cluster, so each failure logged would flood the log while the leader
/// is down. A failure is logged when its error differs from the last one logged, or 30 s after
/// that one, with the number of failures left out between; once it reads again, that is
/// logged once.
#[derive(Debug, Default)]
struct RetryLog {
    /// The error last logged, and when.
    last: Option<(String, Instant)>,
    /// Failures since then not logged.
    skipped: u64,
    /// Failures since the follower last read from the leader.
    failures: u64,
}

impl RetryLog {
    /// How long the same error goes unlogged.
    const QUIET: Duration = Duration::from_secs(30);

    /// The line to log for a failure with `error` at `now`, if any: `None` while the same
    /// error was logged less than [`RetryLog::QUIET`] ago.
    fn failed(&mut self, error: &str, now: Instant) -> Option<String> {
        self.failures += 1;
        if let Some((last, at)) = &self.last
            && last == error
            && now.saturating_duration_since(*at) < Self::QUIET
        {
            self.skipped += 1;
            return None;
        }
        let line = match self.skipped {
            0 => error.to_owned(),
            n => format!(
                "{error} ({n} more failure{} since the last one logged)",
                if n == 1 { "" } else { "s" }
            ),
        };
        self.last = Some((error.to_owned(), now));
        self.skipped = 0;
        Some(line)
    }

    /// The line to log once the follower reads again after failures, if it failed.
    fn recovered(&mut self) -> Option<String> {
        let failures = std::mem::take(self);
        (failures.failures > 0).then(|| {
            format!(
                "reading again after {} failure{}",
                failures.failures,
                if failures.failures == 1 { "" } else { "s" }
            )
        })
    }
}

/// Stops the server's followers between two reads, for a shutdown: waits for one that is
/// applying a read to finish it, and none applies another or copies a new base, so their
/// copies are not written while the datasets are checkpointed or after the server stopped.
pub(crate) fn stop_followers(state: &State) {
    let replicas: Vec<Arc<Status>> = state.replicas.lock_unpoisoned().values().cloned().collect();
    for status in replicas {
        let _applying = status.applying.lock_unpoisoned();
        status.stop.store(true, Ordering::SeqCst);
    }
}

/// Starts following `follow` into `location`: opens the copy a previous run left, or copies a
/// base from the leader (which can take long; the dataset is served once it is in place),
/// then reads the leader's log on a thread of its own.
pub fn follow(handle: &Handle, location: &Path, follow: Follow) -> Result<(), BoxError> {
    std::fs::create_dir_all(location)?;
    // Promoted by an earlier run: a leader now, whatever the command line says.
    if serve_promoted(handle, location, &follow.name, Mode::ReadWrite)? {
        eprintln!(
            "{}: promoted to a leader earlier, so not following {}",
            follow.name,
            follow.url()
        );
        return Ok(());
    }
    start_following(handle, location, follow, None)
}

/// [`follow`], from `opened` (a copy already open and its position) when given, else from the
/// copy a previous run left or a new base.
fn start_following(
    handle: &Handle,
    location: &Path,
    follow: Follow,
    opened: Option<(Position, Engine)>,
) -> Result<(), BoxError> {
    let status = Arc::new(Status {
        inner: Mutex::new(StatusInner {
            leader: follow.url().to_owned(),
            state: "starting",
            ..Default::default()
        }),
        location: location.to_owned(),
        stop: Default::default(),
        applying: Mutex::new(()),
    });
    handle
        .state
        .replicas
        .lock_unpoisoned()
        .insert(follow.name.clone(), Arc::clone(&status));
    let agent: ureq::Agent = crate::http_config()
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .into();
    // What a crash left of a transaction being collected: it is read again.
    let _ = std::fs::remove_file(Collected::file(location, &follow.name));
    let handle = handle.clone();
    let location = location.to_owned();
    // On a thread of its own: the leader may be down, or still opening its datasets, when
    // the follower starts (both started together, say), and the other datasets are served
    // meanwhile. `/$/ready` answers 503 until the copy is in place.
    std::thread::Builder::new()
        .name(format!("follow-{}", follow.name))
        .spawn(move || {
            let mut follow = follow;
            let mut backoff = Duration::from_millis(500);
            let mut log = RetryLog::default();
            let mut opened = opened;
            let (position, engine) = loop {
                if let Some(opened) = opened.take() {
                    break opened;
                }
                if handle.state.stopping.load(Ordering::Relaxed) {
                    return;
                }
                match open_or_copy(&follow, &location, &agent, &status) {
                    Ok(opened) => break opened,
                    Err(e) => {
                        fail(
                            &follow,
                            &status,
                            &format!("copying a base: {e}"),
                            &mut backoff,
                            &mut log,
                        );
                        // Then from the next of the leader's URLs.
                        follow.current = (follow.current + 1) % follow.urls.len();
                        let url = follow.url().to_owned();
                        status.set(|s| s.leader = url);
                    }
                }
            };
            remove_other_copies(&location, &follow.name, &position.dir);
            // The spatial index is built in the background from here on, as for any dataset
            // opened at start-up (see /$/ready).
            engine.warm_up();
            handle.attach_as(
                &follow.name,
                engine.clone(),
                Some(location.join(&position.dir)),
                Mode::ReadOnly,
            );
            status.set(|s| {
                s.state = "following";
                s.error = None;
                s.serving = true;
                s.epoch = position.epoch;
                s.applied_epoch = position.applied;
                s.timeline = position.timeline.clone();
                s.generation = position.generation;
                s.offset = position.offset;
            });
            eprintln!("{}: following {}", follow.name, follow.url());
            Follower {
                follow,
                location,
                handle,
                agent,
                status,
                position,
                engine,
                collected: None,
                id: follower_id(),
                log: RetryLog::default(),
                answered: false,
                leader_readers: None,
            }
            .run();
        })?;
    Ok(())
}

/// The datasets of `location` that were read replicas promoted to leaders (#217): each
/// `NAME.replica` there that says so. A start serves them ([`serve_promoted`]) with or without
/// their `--follow`.
pub fn promoted_replicas(location: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(location) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let name = file.strip_suffix(".replica")?;
            Position::read(location, name)
                .is_some_and(|p| p.promoted)
                .then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names
}

/// Serves the copy of the replica `name` in `location` as a leader (`mode` read-write, unless
/// the server is read-only) if it was promoted ([`promote`]); `false` if it was not.
pub fn serve_promoted(
    handle: &Handle,
    location: &Path,
    name: &str,
    mode: Mode,
) -> Result<bool, BoxError> {
    let Some(p) = Position::read(location, name).filter(|p| p.promoted) else {
        return Ok(false);
    };
    let _ = std::fs::remove_file(Collected::file(location, name));
    let dir = location.join(&p.dir);
    let engine = crate::admin::open_dataset(&dir, mode)?;
    engine.warm_up();
    handle.attach_as(name, engine, Some(dir.clone()), mode);
    eprintln!(
        "{name}: serving the replica promoted to a leader ({}, {})",
        dir.display(),
        if mode == Mode::ReadOnly {
            "read-only"
        } else {
            "read-write"
        }
    );
    Ok(true)
}

/// A name for a follower, different for every follower the leader may see at once.
fn follower_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    format!("{:016x}{:08x}", nanos, std::process::id())
}

/// Opens the copy a previous run left, or copies a base from the leader.
fn open_or_copy(
    follow: &Follow,
    location: &Path,
    agent: &ureq::Agent,
    status: &Status,
) -> Result<(Position, Engine), BoxError> {
    let opened = Position::read(location, &follow.name).and_then(|p| {
        let dir = location.join(&p.dir);
        if !dir.join("CURRENT").is_file() {
            return None;
        }
        match crate::admin::open_dataset(&dir, Mode::ReadWrite) {
            Ok(engine) => Some((p, engine)),
            Err(e) => {
                eprintln!(
                    "{}: opening the copy in {}: {e}; copying a new base",
                    follow.name,
                    dir.display()
                );
                None
            }
        }
    });
    match opened {
        Some(opened) => Ok(opened),
        None => {
            // The epoch seen is kept through a new base.
            let seen = Position::read(location, &follow.name).map_or(0, |p| p.epoch);
            copy_base(follow, location, agent, status, None, seen)
        }
    }
}

/// Notes a failure in the status (and in the log, as [`RetryLog`] says) and waits, longer each
/// time: up to 30 s for a follower of one
/// leader, 1 s for one given several URLs (a standby, or a member of a failover cluster), which
/// looks for the next leader as soon as it can (#782: after a kill -9 of the leader, a replica
/// that had backed off to 8 s held the new leader's first writes up for as long).
fn fail(follow: &Follow, status: &Status, error: &str, backoff: &mut Duration, log: &mut RetryLog) {
    if let Some(line) = log.failed(error, Instant::now()) {
        eprintln!("{}: following {}: {line}", follow.name, follow.url());
    }
    status.set(|s| {
        s.state = "error";
        s.error = Some(error.to_owned());
    });
    std::thread::sleep(*backoff);
    let most = if follow.urls.len() > 1 {
        Duration::from_secs(1)
    } else {
        Duration::from_secs(30)
    };
    *backoff = (*backoff * 2).min(most);
}

/// Copies a base of the leader's dataset into a new directory of the location and opens it.
fn copy_base(
    follow: &Follow,
    location: &Path,
    agent: &ureq::Agent,
    status: &Status,
    previous: Option<&str>,
    seen: Epoch,
) -> Result<(Position, Engine), BoxError> {
    status.set(|s| s.state = "copying");
    let started = Instant::now();
    // A directory name not in use: `<name>.r<n>`.
    let mut n = previous
        .and_then(|p| p.rsplit_once(".r")?.1.parse::<u64>().ok())
        .map_or(1, |n| n + 1);
    let dir_name = loop {
        let candidate = format!("{}.r{n}", follow.name);
        if !location.join(&candidate).exists() {
            break candidate;
        }
        n += 1;
    };
    let dir = location.join(&dir_name);
    let copied = (|| -> Result<(Position, Engine), BoxError> {
        // Of several URLs, only the leader's: a replica's copy lags behind.
        if follow.urls.len() > 1 {
            let v: Value = serde_json::from_str(
                &follow
                    .get(agent, "")
                    .config()
                    .timeout_global(Some(Duration::from_secs(5)))
                    .build()
                    .call()?
                    .body_mut()
                    .read_to_string()?,
            )?;
            if v["role"] != "leader" {
                return Err(format!("{} is not the leader", follow.url()).into());
            }
        }
        let response = follow.get(agent, "/base").call()?;
        let epoch = leader_epoch(&response);
        refuse_lower(follow.url(), epoch, seen)?;
        tar::Archive::new(response.into_body().into_reader()).unpack(&dir)?;
        let (timeline, generation, skip) =
            Store::base_position(&dir)?.ok_or("the leader sent a base without a BASE file")?;
        let engine = crate::admin::open_dataset(&dir, Mode::ReadWrite)?;
        Ok((
            Position {
                dir: dir_name.clone(),
                timeline,
                generation,
                offset: 0,
                skip,
                promoted: false,
                epoch: epoch.max(seen),
                applied: epoch,
            },
            engine,
        ))
    })();
    let (position, engine) = match copied {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    };
    position.write(location, &follow.name)?;
    status.set(|s| s.bases += 1);
    eprintln!(
        "{}: copied a base of {} in {:.1} s",
        follow.name,
        follow.url(),
        started.elapsed().as_secs_f64()
    );
    Ok((position, engine))
}

/// Deletes the copies of earlier bases (`<name>.r<n>` other than `keep`, and their networks).
fn remove_other_copies(location: &Path, name: &str, keep: &str) {
    let Ok(entries) = std::fs::read_dir(location) else {
        return;
    };
    let prefix = format!("{name}.r");
    for entry in entries.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        let Some(rest) = file.strip_prefix(&prefix) else {
            continue;
        };
        let n = rest.strip_suffix(".networks").unwrap_or(rest);
        if n.parse::<u64>().is_err() || file == keep || file == format!("{keep}.networks") {
            continue;
        }
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

/// Applies `changes` to the copy in one commit; none makes no commit.
fn apply(
    engine: &Engine,
    changes: impl Iterator<Item = Result<(bool, Quad), StoreError>>,
) -> Result<(), tripletrail::Error> {
    let mut changes = changes.peekable();
    if changes.peek().is_none() {
        return Ok(());
    }
    engine.apply_logged(changes)
}

/// What the follower must do after a read.
enum Next {
    /// Read again at once: there is more.
    More,
    /// Read again (the read waited for a commit already).
    Wait,
    /// Copy a new base: the leader's dataset is another now, or its log is gone.
    Rebase(String),
    /// Stop: promoted.
    Stopped,
}

impl Follower {
    fn run(&mut self) {
        let mut backoff = Duration::from_millis(500);
        loop {
            if self.handle.state.stopping.load(Ordering::Relaxed)
                || self.status.stop.load(Ordering::SeqCst)
            {
                return;
            }
            if !self.still_served() {
                // Said, and shown in /$/replication, rather than stopping silently (#1145): the
                // copy stops taking the leader's writes.
                eprintln!(
                    "{}: no longer following {}: the dataset served under that name is not this copy any more",
                    self.follow.name,
                    self.follow.url()
                );
                self.status.set(|s| {
                    s.state = "stopped";
                    s.error = Some(
                        "the dataset served under this name is not this copy any more".to_owned(),
                    );
                });
                return;
            }
            let next = match self.step() {
                // Another of the leader's URLs may be the leader now.
                Err(e) if self.follow.urls.len() > 1 => match self.find_leader(false) {
                    Ok(Some(next)) => Ok(next),
                    Ok(None) => Err(e),
                    Err(other) => {
                        Err(format!("{e} (and looking for another leader: {other})").into())
                    }
                },
                next => next,
            };
            match next {
                Ok(Next::More) | Ok(Next::Wait) => {
                    backoff = Duration::from_millis(500);
                    if let Some(line) = self.log.recovered() {
                        eprintln!(
                            "{}: following {}: {line}",
                            self.follow.name,
                            self.follow.url()
                        );
                    }
                }
                Ok(Next::Stopped) => return,
                Ok(Next::Rebase(why)) => {
                    eprintln!("{}: {why}; copying a new base", self.follow.name);
                    let status = Arc::clone(&self.status);
                    let applying = status.applying.lock_unpoisoned();
                    if self.status.stop.load(Ordering::SeqCst) {
                        return;
                    }
                    let rebased = self.rebase();
                    drop(applying);
                    if let Err(e) = rebased {
                        self.failed(&format!("copying a new base: {e}"), &mut backoff);
                    }
                }
                Err(e) => self.failed(&e.to_string(), &mut backoff),
            }
        }
    }

    /// Asks each of the leader's URLs (the one read from first) where its dataset stands,
    /// for a leader to go on with: one on this follower's timeline, or one promoted from it
    /// at this follower's position (its history says where), whose log the follower then
    /// reads from where the promotion started it. `Next::Rebase` names a leader promoted from
    /// this timeline at another position (the follower was behind, or ahead, of the replica
    /// promoted): it copies a new base from that one. `None` when no URL is such a leader.
    fn find_leader(&mut self, conflict: bool) -> Result<Option<Next>, BoxError> {
        let n = self.follow.urls.len();
        let mut successor = None;
        // After a failed read, only another URL: the one read from may answer its status
        // while its log fails. On a 409 it answered: it is on another timeline, and may
        // have been promoted.
        let skip = usize::from(!conflict);
        for i in (skip..n).map(|k| (self.follow.current + k) % n) {
            let call = self
                .follow
                .get_at(&self.agent, i, "")
                .config()
                .timeout_global(Some(Duration::from_secs(5)))
                .build()
                .call();
            let Ok(v) = call.map_err(BoxError::from).and_then(|mut r| {
                Ok(serde_json::from_str::<Value>(
                    &r.body_mut().read_to_string()?,
                )?)
            }) else {
                continue;
            };
            if v["role"] != "leader" {
                continue;
            }
            // An old leader, replaced by a newer one this follower has seen.
            if v["epoch"].as_u64().unwrap_or(0) < self.position.epoch {
                continue;
            }
            let Some(timeline) = v["timeline"].as_str() else {
                continue;
            };
            let history = v["history"].as_array().map_or(&[][..], Vec::as_slice);
            let p = &self.position;
            if timeline == p.timeline {
                if i == self.follow.current {
                    continue;
                }
                self.switch_to(i, None)?;
                return Ok(Some(Next::More));
            }
            if let Some(at) = continued(history, p, timeline) {
                self.switch_to(i, Some(at))?;
                return Ok(Some(Next::More));
            }
            if successor.is_none() && history.iter().any(|h| h["parent"] == p.timeline.as_str()) {
                successor = Some(i);
            }
        }
        Ok(match successor {
            Some(i) => {
                self.follow.current = i;
                let url = self.follow.url().to_owned();
                self.status.set(|s| s.leader = url.clone());
                Some(Next::Rebase(format!(
                    "{url} was promoted from this follower's timeline, but at another position than this follower's"
                )))
            }
            None => None,
        })
    }

    /// Reads from the `i`th URL from now on, from `at` (timeline, generation, offset) when
    /// it is on another timeline.
    fn switch_to(&mut self, i: usize, at: Option<(String, u64, u64)>) -> Result<(), BoxError> {
        let status = Arc::clone(&self.status);
        let _applying = status.applying.lock_unpoisoned();
        self.follow.current = i;
        self.drop_collected();
        if let Some((timeline, generation, offset)) = at {
            self.position.timeline = timeline;
            self.position.generation = generation;
            self.position.offset = offset;
            self.position.skip = 0;
            self.position.write(&self.location, &self.follow.name)?;
        }
        let (url, p) = (self.follow.url().to_owned(), self.position.clone());
        eprintln!(
            "{}: following {url}, on timeline {} from {}:{}",
            self.follow.name, p.timeline, p.generation, p.offset
        );
        self.status.set(|s| {
            s.leader = url;
            s.timeline = p.timeline;
            s.generation = p.generation;
            s.offset = p.offset;
            s.end = None;
            s.retired = false;
        });
        Ok(())
    }

    /// Forgets the transaction being collected: it is read again from its start.
    fn drop_collected(&mut self) {
        if self.collected.take().is_some() {
            self.status.set(|s| s.collected = 0);
        }
    }

    fn failed(&mut self, error: &str, backoff: &mut Duration) {
        fail(&self.follow, &self.status, error, backoff, &mut self.log);
    }

    /// Whether the dataset served under the name is still this copy (not detached, or replaced
    /// through the admin API).
    fn still_served(&self) -> bool {
        let dir = self.location.join(&self.position.dir);
        self.handle
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(&self.follow.name)
            .is_some_and(|e| e.location.as_deref() == Some(dir.as_path()))
    }

    /// Says so when this server lets more people read the copy than the leader does: at the
    /// leader's first answer, and when what it says changes.
    fn compare_readers<B>(&mut self, response: &ureq::http::Response<B>) {
        let there = response
            .headers()
            .get(READERS_HEADER)
            .and_then(|v| Readers::parse(v.to_str().ok()?));
        if there == self.leader_readers {
            return;
        }
        self.leader_readers = there;
        let name = &self.follow.name;
        if let Some(line) = there.and_then(|there| {
            let here = readers(&self.handle.state, &[name]);
            wider_than_leader(self.follow.url(), there, here)
        }) {
            eprintln!("{name}: {line}");
        }
    }

    /// Says so when the leader has shapes that this copy lacks (#2179), at its first answer.
    fn compare_shapes(&self) {
        let name = &self.follow.name;
        let entry = self
            .handle
            .state
            .registry
            .read_unpoisoned()
            .datasets
            .get(name)
            .cloned();
        // A leader that rejoined as a follower still has its own.
        if entry.is_none_or(|e| crate::shapes::has_shapes(&self.handle.state, &e)) {
            return;
        }
        let there = self.follow.leader_shapes(&self.agent);
        if let Ok(shapes) = &there {
            self.status.set(|s| s.leader_shapes.clone_from(shapes));
        }
        if let Some(line) = shapes_not_copied(self.follow.url(), there) {
            eprintln!("{name}: {line}");
        }
    }

    fn step(&mut self) -> Result<Next, BoxError> {
        let p = &self.position;
        let from = p.offset + self.collected.as_ref().map_or(0, |c| c.len);
        // The first read does not wait for a commit: its answer says who may read on the leader.
        let wait = if self.answered {
            self.follow.wait.as_millis().to_string()
        } else {
            "0".to_owned()
        };
        // A leader that went away without closing the connection (its machine down) is given
        // up on soon after its wait, so that another of its URLs can be tried. That holds for
        // the time without a byte from it, not for the whole read: over a slow link a read
        // takes as long as it takes (#1594).
        let silence = self.follow.wait + Duration::from_secs(5);
        let request = self
            .follow
            .get(&self.agent, "/log")
            .query("timeline", &p.timeline)
            .query("generation", p.generation.to_string())
            .query("offset", from.to_string())
            .query("max", self.follow.max_read.to_string())
            .query("wait", &wait)
            .query("follower", &self.id)
            .config()
            .timeout_connect(Some(silence.min(Duration::from_secs(10))))
            .timeout_recv_response(Some(silence))
            .timeout_per_read(Some(silence))
            // 409 and 410 are answered below, with the leader's reason.
            .http_status_as_error(false)
            .build();
        let mut response = request.call()?;
        // An old leader is not read from at all; a newer one's epoch is kept. An answer
        // without an epoch is from an older build when it is a success, and says nothing
        // otherwise.
        let epoch = leader_epoch(&response);
        if response.status().is_success() || response.headers().contains_key(EPOCH_HEADER) {
            refuse_lower(self.follow.url(), epoch, self.position.epoch)?;
        }
        if epoch > self.position.epoch {
            let _applying = self.status.applying.lock_unpoisoned();
            self.position.epoch = epoch;
            self.position.write(&self.location, &self.follow.name)?;
            self.status.set(|s| s.epoch = epoch);
        }
        match response.status().as_u16() {
            code @ (409 | 410) => {
                let why = response.body_mut().read_to_string().unwrap_or_default();
                // On another timeline: the leader (or another of its URLs) may have been
                // promoted from this follower's timeline, at this follower's position.
                if code == 409
                    && let Some(next) = self.find_leader(true)?
                {
                    return Ok(next);
                }
                return Ok(Next::Rebase(format!(
                    "the leader answered {code}: {}",
                    why.trim()
                )));
            }
            code if code >= 400 => return Err(ureq::Error::StatusCode(code).into()),
            _ => {}
        }
        self.compare_readers(&response);
        if !self.answered {
            self.compare_shapes();
        }
        self.answered = true;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
        };
        let end =
            header("X-TripleTrail-Log-End").ok_or("no X-TripleTrail-Log-End from the leader")?;
        // A leader upgraded to a newer store format writes log entries this build may not
        // read: nothing is applied, and the read is tried again (#221).
        if let Some(format) = header("X-TripleTrail-Store-Format")
            && format > u64::from(tripletrail::store::STORE_FORMAT)
        {
            return Err(format!(
                "the leader's log is in store format {format}, written by a newer TripleTrail: this one ({}) reads up to format {}. Upgrade this replica",
                env!("CARGO_PKG_VERSION"),
                tripletrail::store::STORE_FORMAT
            )
            .into());
        }
        let retired = response
            .headers()
            .get("X-TripleTrail-Log-Retired")
            .is_some_and(|v| v == "true");
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut response.into_body().into_reader(), &mut bytes)?;
        let applying = Arc::clone(&self.status);
        let _applying = applying.applying.lock_unpoisoned();
        if self.status.stop.load(Ordering::SeqCst) {
            return Ok(Next::Stopped);
        }
        let mut scan = LogScan::default();
        let scanned = match &mut self.collected {
            Some(collected) => {
                collected.add(&bytes)?;
                scan = collected.scan.clone();
                collected.len
            }
            None => {
                scan.feed(&bytes)?;
                bytes.len() as u64
            }
        };
        let entries = scan.complete() > 0 || scan.load();
        if !entries && scanned > 0 {
            if from + bytes.len() as u64 >= end || bytes.is_empty() {
                // A log ends with a complete entry: asking again at once would not help.
                self.drop_collected();
                return Err(format!(
                    "the leader's log of generation {} ends inside a transaction: none is complete between {} and {end}",
                    self.position.generation, self.position.offset
                )
                .into());
            }
            // A transaction longer than this read: its next part follows.
            if self.collected.is_none() {
                let mut collected = Collected::new(&self.location, &self.follow.name)?;
                collected.add(&bytes)?;
                self.collected = Some(collected);
            }
            self.status.set(|s| {
                s.state = "following";
                s.error = None;
                s.collected = scanned;
                s.end = Some(end);
                s.retired = retired;
                s.last_contact = Some(SystemTime::now());
            });
            return Ok(Next::More);
        }
        // Applies every complete transaction of the read, in order, in one commit (#217): one
        // commit per transaction kept the follower far behind a leader taking a few thousand
        // small writes a second. The commit holds what the transactions one after the other
        // do, and nothing of it is applied if it fails, so the position stays where it was.
        let skip = self.position.skip;
        let applied = match &self.collected {
            Some(collected) => collected
                .read()
                .map_err(BoxError::from)
                .and_then(|log| Ok(apply(&self.engine, log_changes(log, skip))?)),
            None => {
                let complete = &bytes[..scan.complete() as usize];
                apply(&self.engine, log_changes(complete, skip)).map_err(BoxError::from)
            }
        };
        // Dropped also when applying it failed: a read from past its end would tell the leader
        // that this replica holds it (see [`Acks`]).
        self.drop_collected();
        applied.map_err(|e| format!("applying transactions of the leader: {e}"))?;
        // Short of a bulk load: if copying the new base fails, the next read finds it again.
        self.position.offset += scan.complete();
        self.position.skip = skip.saturating_sub(scan.transactions());
        if scan.load() {
            return Ok(Next::Rebase(
                "the leader bulk loaded data, which its log does not hold".to_owned(),
            ));
        }
        let moved = scan.complete() > 0;
        let at_end = self.position.offset >= end;
        let next_log = retired && at_end;
        if next_log {
            self.position.generation += 1;
            self.position.offset = 0;
            self.position.skip = 0;
        }
        // The copy is of this leader's data now (a prefix of its log), for an election (#779).
        let applied_changed = self.position.applied != epoch;
        self.position.applied = epoch;
        if moved || next_log || applied_changed {
            self.position.write(&self.location, &self.follow.name)?;
        }
        let now = SystemTime::now();
        let position = self.position.clone();
        self.status.set(|s| {
            s.state = "following";
            s.error = None;
            s.timeline = position.timeline.clone();
            s.generation = position.generation;
            s.offset = position.offset;
            s.applied_epoch = position.applied;
            s.end = (!next_log).then_some(end);
            s.retired = retired && !next_log;
            s.applied += scan.transactions();
            s.last_commit = scan.last_commit().or(s.last_commit);
            s.last_contact = Some(now);
            if at_end && !retired {
                s.caught_up = Some(now);
            }
        });
        Ok(if moved || next_log {
            Next::More
        } else {
            Next::Wait
        })
    }

    /// Copies a new base, serves it in place of the copy, and deletes the old copy.
    fn rebase(&mut self) -> Result<(), BoxError> {
        let (position, engine) = copy_base(
            &self.follow,
            &self.location,
            &self.agent,
            &self.status,
            Some(&self.position.dir),
            self.position.epoch,
        )?;
        let old = std::mem::replace(&mut self.position, position);
        self.engine = engine.clone();
        self.drop_collected();
        engine.warm_up();
        self.handle.attach_as(
            &self.follow.name,
            engine,
            Some(self.location.join(&self.position.dir)),
            Mode::ReadOnly,
        );
        let position = self.position.clone();
        self.status.set(|s| {
            s.state = "following";
            s.error = None;
            s.timeline = position.timeline.clone();
            s.generation = position.generation;
            s.offset = 0;
            s.end = None;
            s.retired = false;
            s.epoch = position.epoch;
            s.applied_epoch = position.applied;
        });
        // Requests still reading the old copy keep it open until they end, and a merge may
        // still run in it: deleted a minute later (or, if that fails, at the next start).
        let location = self.location.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(60));
            let _ = std::fs::remove_dir_all(location.join(&old.dir));
            let _ = std::fs::remove_dir_all(location.join(format!("{}.networks", old.dir)));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replica_is_not_caught_up_before_the_leader_said_how_long_its_log_is() {
        let status = Status {
            inner: Mutex::default(),
            location: PathBuf::new(),
            stop: Default::default(),
            applying: Mutex::new(()),
        };
        status.set(|s| s.caught_up = Some(SystemTime::now() - Duration::from_secs(5)));
        let v = status.json();
        assert_eq!(v["behindBytes"], Value::Null, "{v}");
        assert!(v["lagSeconds"].as_f64().unwrap() >= 5.0, "{v}");
        status.set(|s| (s.offset, s.end) = (10, Some(10)));
        let v = status.json();
        assert_eq!(
            (&v["behindBytes"], &v["lagSeconds"]),
            (&json!(0), &json!(0.0))
        );
    }

    #[test]
    fn a_follower_logs_the_same_failure_at_most_every_30_s() {
        // #842: the leader unreachable for 60 s, a failure a second.
        let mut log = RetryLog::default();
        let start = Instant::now();
        let logged: Vec<String> = (0..60)
            .filter_map(|s| log.failed("connection refused", start + Duration::from_secs(s)))
            .collect();
        assert_eq!(
            logged,
            [
                "connection refused",
                "connection refused (29 more failures since the last one logged)",
            ]
        );
        // Another error is logged at once.
        let changed = log.failed("timed out", start + Duration::from_secs(61));
        assert_eq!(
            changed.as_deref(),
            Some("timed out (29 more failures since the last one logged)")
        );
        assert_eq!(
            log.recovered().as_deref(),
            Some("reading again after 61 failures")
        );
        // Then nothing until the next failure, which is logged at once.
        assert_eq!(log.recovered(), None);
        assert_eq!(
            log.failed("connection refused", start + Duration::from_secs(62))
                .as_deref(),
            Some("connection refused")
        );
    }
}
