//! `tripletrail store info` and `tripletrail store upgrade` (#516): what versions a store's
//! files are in, and the steps that bring it to the formats of this build, offline.
//!
//! Two kinds of step, each from checkpoint to checkpoint, so that a crash leaves the store as
//! it was before the step and a second run starts it again:
//!
//! - **Rewrite**: when a file of the current checkpoint is of an older version than this build
//!   writes (or a `FORMAT` step follows and the log holds transactions), the store is opened,
//!   its log replayed, and a checkpoint written whose every file is new: nothing of the old
//!   one is linked or copied into it.
//! - **`FORMAT` n to n+1**: one per entry of [`FORMAT_STEPS`], on the closed store with an
//!   empty log (see [`persist::raise_format`]).
//!
//! Disk use during an upgrade is at most the store plus one checkpoint: the old checkpoint is
//! removed once the new one is current.

use crate::persist::{self, Version};
use crate::restore::{self, RestorePoint, Rollback};
use crate::{Store, StoreError};
use std::fs;
use std::path::Path;
use tripletrail_geo::sync::LockUnpoisoned;

/// One `FORMAT` step: from `from` to `from + 1`, what it changes, and the conversion of a
/// checkpoint (the current one's directory, then the new one's). The conversion only writes
/// the files: [`persist::raise_format`] syncs them before it makes the new checkpoint current.
pub struct FormatStep {
    pub from: u64,
    pub what: &'static str,
    pub convert: &'static (dyn Fn(&Path, &Path) -> Result<(), StoreError> + Sync),
}

/// The `FORMAT` steps of this build, by the format they start from. None yet: every store is
/// of format 1 ([`persist::STORE_FORMAT`]). A raise of `STORE_FORMAT` adds the step that
/// brings a store of the format before to it.
pub const FORMAT_STEPS: &[FormatStep] = &[];

/// A file of a store's current checkpoint.
#[derive(Clone, Debug)]
pub struct FileVersion {
    /// Its name in the checkpoint.
    pub name: String,
    /// The eight bytes it starts with, when they are a tag (as `OXGSDIC7`).
    pub tag: Option<String>,
    pub bytes: u64,
    pub version: Version,
}

/// What kind of step a [`PlannedStep`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// A checkpoint whose every file is written anew; a server can run it on an open store.
    Rewrite,
    /// `FORMAT` `from` to `from + 1`, on the closed store.
    Format { from: u64 },
}

/// A step `store upgrade` would run.
#[derive(Clone, Debug)]
pub struct PlannedStep {
    pub kind: StepKind,
    /// What it does, in a line.
    pub what: String,
    /// About how many bytes it writes.
    pub bytes: u64,
}

/// What `store info` says of a store.
#[derive(Clone, Debug)]
pub struct StoreInfo {
    /// The store's `FORMAT`.
    pub format: u64,
    /// The `FORMAT` this build writes.
    pub build_format: u64,
    /// The current checkpoint's number: 0 for a store without one.
    pub generation: u64,
    /// The files of the current checkpoint, by name.
    pub files: Vec<FileVersion>,
    /// The bytes of the log: transactions since the checkpoint.
    pub log_bytes: u64,
    /// The steps that bring the store to the formats of this build: none when it is up to date.
    pub steps: Vec<PlannedStep>,
    /// The restore point the last upgrade kept, for [`Store::rollback`] (#517).
    pub restore_point: Option<RestorePoint>,
}

impl StoreInfo {
    /// Whether every file is in a version this build writes and the store is of its `FORMAT`.
    pub fn up_to_date(&self) -> bool {
        self.steps.is_empty()
    }
}

/// [`Store::store_info`] with the `FORMAT` steps `steps` up to `target`.
pub(crate) fn info_with(
    dir: &Path,
    steps: &[FormatStep],
    target: u64,
) -> Result<StoreInfo, StoreError> {
    persist::check_not_rocksdb(dir)?;
    if !dir.join("FORMAT").is_file() && !dir.join("CURRENT").is_file() {
        return Err(StoreError::Unsupported(format!(
            "{} is not a TripleTrail store (no FORMAT or CURRENT file)",
            dir.display()
        )));
    }
    let format = persist::store_format(dir)?;
    let generation = persist::current_generation(dir)?;
    let mut files = Vec::new();
    let (checkpoint, log) = persist::generation_paths(dir, generation);
    if generation > 0 {
        for entry in fs::read_dir(&checkpoint)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // The saved spatial index's key and files being written are no part of the
            // checkpoint, and can go while it is listed (#748).
            if persist::derived(&name) || !entry.file_type()?.is_file() {
                continue;
            }
            let mut head = [0u8; 8];
            let read = {
                use std::io::Read;
                let mut f = fs::File::open(entry.path())?;
                let mut n = 0;
                while n < 8 {
                    match f.read(&mut head[n..])? {
                        0 => break,
                        k => n += k,
                    }
                }
                n
            };
            let version = persist::version_of(&name, &head[..read]);
            let tag = (version != Version::None)
                .then(|| String::from_utf8_lossy(&head[..read]).into_owned());
            files.push(FileVersion {
                name,
                tag,
                bytes: entry.metadata()?.len(),
                version,
            });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let log_bytes = fs::metadata(&log).map_or(0, |m| m.len());
    if format > target {
        return Err(StoreError::Unsupported(format!(
            "{} is in format {format}, written by a newer TripleTrail: this one ({}) writes format {target}",
            dir.display(),
            env!("CARGO_PKG_VERSION"),
        )));
    }
    if let Some(f) = files.iter().find(|f| f.version == Version::Newer) {
        return Err(StoreError::Unsupported(format!(
            "{} is {}, written by a newer TripleTrail ({}): open the store with a newer tripletrail",
            checkpoint.join(&f.name).display(),
            f.tag.as_deref().unwrap_or("?"),
            env!("CARGO_PKG_VERSION"),
        )));
    }
    let checkpoint_bytes: u64 = files.iter().map(|f| f.bytes).sum();
    let older: Vec<&FileVersion> = files
        .iter()
        .filter(|f| f.version == Version::Older)
        .collect();
    let raises: Vec<&FormatStep> = (format..target)
        .map(|from| {
            steps.iter().find(|s| s.from == from).ok_or_else(|| {
                StoreError::Unsupported(format!(
                    "this TripleTrail has no step from store format {from} to {}",
                    from + 1
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    let mut planned = Vec::new();
    if !older.is_empty() || (!raises.is_empty() && log_bytes > 0) {
        let why = if older.is_empty() {
            "to fold the log in before the format changes".to_owned()
        } else {
            older
                .iter()
                .map(|f| format!("{} is {}", f.name, f.tag.as_deref().unwrap_or("?")))
                .collect::<Vec<_>>()
                .join(", ")
        };
        planned.push(PlannedStep {
            kind: StepKind::Rewrite,
            what: format!(
                "rewrite checkpoint-{generation} as checkpoint-{} in this build's file versions ({why})",
                generation + 1
            ),
            bytes: checkpoint_bytes + log_bytes,
        });
    }
    for step in raises {
        planned.push(PlannedStep {
            kind: StepKind::Format { from: step.from },
            what: format!(
                "store format {} to {}: {}",
                step.from,
                step.from + 1,
                step.what
            ),
            bytes: checkpoint_bytes + log_bytes,
        });
    }
    Ok(StoreInfo {
        format,
        build_format: target,
        generation,
        files,
        log_bytes,
        steps: planned,
        restore_point: restore::restore_point(dir)?,
    })
}

/// [`Store::upgrade`] with the `FORMAT` steps `steps` up to `target`.
pub(crate) fn upgrade_with(
    dir: &Path,
    steps: &[FormatStep],
    target: u64,
    progress: &mut dyn FnMut(&str),
) -> Result<StoreInfo, StoreError> {
    // Refused while another process has the store open; each step locks it again.
    let lock = persist::lock(dir, true)?;
    restore::check_no_rollback(dir)?;
    let plan = info_with(dir, steps, target)?;
    if plan.up_to_date() {
        drop(lock);
        restore::mark_done_late(dir, plan.generation)?;
        return Ok(plan);
    }
    // Before anything changes: the store as it is, for `store rollback` (#517).
    restore::take(dir, plan.generation)?;
    drop(lock);
    let format = plan.format;
    let rewrite = plan
        .steps
        .first()
        .is_some_and(|s| s.kind == StepKind::Rewrite);
    if rewrite {
        let step = &plan.steps[0];
        progress(&format!("{} ({})", step.what, bytes_text(step.bytes)));
        let started = std::time::Instant::now();
        {
            let store = Store::open_as_is(dir)?;
            store.rewrite_checkpoint()?;
        }
        persist::remove_stale_now(dir, persist::current_generation(dir)?);
        progress(&format!(
            "  done in {:.1} s",
            started.elapsed().as_secs_f64()
        ));
    }
    for from in format..target {
        let Some(step) = steps.iter().find(|s| s.from == from) else {
            return Err(StoreError::Unsupported(format!(
                "no upgrade from store format {from}"
            )));
        };
        progress(&format!(
            "store format {from} to {}: {}",
            from + 1,
            step.what
        ));
        let started = std::time::Instant::now();
        let lock = persist::lock(dir, true)?;
        persist::raise_format(dir, from + 1, step.convert)?;
        drop(lock);
        progress(&format!(
            "  done in {:.1} s",
            started.elapsed().as_secs_f64()
        ));
    }
    let after = info_with(dir, steps, target)?;
    restore::mark_done(dir, after.generation)?;
    Ok(after)
}

/// What a read-write [`Store::open`] does with a store this build would upgrade (#517).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpgradePolicy {
    /// Opens it as it is: older files are read, and rewritten as later checkpoints replace
    /// them. The default.
    AsIs,
    /// Upgrades it first ([`Store::upgrade`], with a restore point), as `serve --upgrade
    /// auto` does.
    Auto,
    /// Refuses it, changing nothing, as `serve --upgrade refuse` does.
    Refuse,
}

static POLICY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Sets what every read-write [`Store::open`] of this process does with a store this build
/// would upgrade.
pub fn set_upgrade_policy(policy: UpgradePolicy) {
    POLICY.store(policy as u8, std::sync::atomic::Ordering::Relaxed);
}

/// The policy [`set_upgrade_policy`] set.
pub fn upgrade_policy() -> UpgradePolicy {
    match POLICY.load(std::sync::atomic::Ordering::Relaxed) {
        1 => UpgradePolicy::Auto,
        2 => UpgradePolicy::Refuse,
        _ => UpgradePolicy::AsIs,
    }
}

/// Before a read-write open of `dir`: a rollback that did not finish refuses the store; then
/// [`upgrade_policy`] says whether a store that is not up to date is upgraded or refused.
pub(crate) fn before_open(dir: &Path) -> Result<(), StoreError> {
    before_open_with(dir, upgrade_policy())
}

/// [`before_open`] with `policy`.
pub(crate) fn before_open_with(dir: &Path, policy: UpgradePolicy) -> Result<(), StoreError> {
    persist::check_not_rocksdb(dir)?;
    restore::check_no_rollback(dir)?;
    if policy == UpgradePolicy::AsIs
        || !(dir.join("CURRENT").is_file() || dir.join("FORMAT").is_file())
    {
        return Ok(());
    }
    let info = Store::store_info(dir)?;
    if info.up_to_date() {
        // An upgrade a crash stopped right after its last step.
        if restore::restore_point(dir)?.is_some_and(|p| p.upgraded.is_none()) {
            let _lock = persist::lock(dir, true)?;
            restore::mark_done_late(dir, info.generation)?;
        }
        return Ok(());
    }
    let steps = info
        .steps
        .iter()
        .map(|s| s.what.as_str())
        .collect::<Vec<_>>()
        .join("; then ");
    match policy {
        UpgradePolicy::Refuse => Err(StoreError::Unsupported(format!(
            "{} is not up to date with this TripleTrail ({}), and --upgrade refuse leaves it unchanged: run tripletrail store upgrade first (it would {steps})",
            dir.display(),
            env!("CARGO_PKG_VERSION"),
        ))),
        _ => {
            let shown = dir.display().to_string();
            tripletrail_geo::messages::info(format_args!(
                "upgrade: {shown} is not up to date with this TripleTrail ({}): upgrading it, with a restore point for store rollback",
                env!("CARGO_PKG_VERSION")
            ));
            let after = Store::upgrade(dir, &mut |line| {
                tripletrail_geo::messages::info(format_args!("upgrade: {shown}: {line}"))
            })?;
            if !after.up_to_date() {
                return Err(StoreError::Unsupported(format!(
                    "{shown} is still not up to date after its upgrade: run tripletrail store info"
                )));
            }
            Ok(())
        }
    }
}

/// `n` bytes in KB, MB or GB, for the progress lines.
pub fn bytes_text(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

impl Store {
    /// Refuses `dir` as a directory of datasets when it is itself a store of Oxigraph, and holds
    /// no dataset yet (#2607). It reads the directory, and changes nothing.
    pub fn check_location(dir: impl AsRef<Path>) -> Result<(), StoreError> {
        persist::check_datasets_not_in_rocksdb(dir.as_ref())
    }

    /// What versions the files of the store in `dir` are in, against those this build writes,
    /// and the steps [`Store::upgrade`] would run (#516). Reads only the start of each file
    /// and changes nothing; a store a newer TripleTrail wrote is an error.
    pub fn store_info(dir: impl AsRef<Path>) -> Result<StoreInfo, StoreError> {
        let dir = dir.as_ref();
        let _lock = persist::lock(dir, false)?;
        info_with(dir, FORMAT_STEPS, u64::from(persist::STORE_FORMAT))
    }

    /// Brings the closed store in `dir` to the formats of this build (#516): the steps of
    /// [`Store::store_info`], each from checkpoint to checkpoint, with a line to `progress` as
    /// each starts and ends. A crash leaves the store readable, and running it again finishes
    /// the work. Returns what [`Store::store_info`] says after it.
    pub fn upgrade(
        dir: impl AsRef<Path>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<StoreInfo, StoreError> {
        upgrade_with(
            dir.as_ref(),
            FORMAT_STEPS,
            u64::from(persist::STORE_FORMAT),
            progress,
        )
    }
}

impl Store {
    /// [`Store::store_info`] of this open, writable store; `None` for an in-memory or
    /// read-only one.
    pub fn upgrade_info(&self) -> Result<Option<StoreInfo>, StoreError> {
        let writer = self.inner.writer.lock_unpoisoned();
        let Some(disk) = writer.as_ref() else {
            return Ok(None);
        };
        info_with(disk.dir(), FORMAT_STEPS, u64::from(persist::STORE_FORMAT)).map(Some)
    }

    /// [`Store::upgrade`] of this open, writable store, as `POST /$/datasets/{name}/upgrade`
    /// runs it: the rewrite step, while reads and writes go on (a write waits for the new
    /// checkpoint, as for any other). A `FORMAT` step needs the store closed, so a plan with
    /// one is refused before anything is written. The old checkpoint goes as after any
    /// checkpoint, once no reader holds it.
    pub fn upgrade_open(&self, progress: &mut dyn FnMut(&str)) -> Result<StoreInfo, StoreError> {
        let not_open = || {
            StoreError::Unsupported(
                "only a writable store on disk can be upgraded while it is open".into(),
            )
        };
        let plan = self.upgrade_info()?.ok_or_else(not_open)?;
        if let Some(step) = plan
            .steps
            .iter()
            .find(|s| matches!(s.kind, StepKind::Format { .. }))
        {
            return Err(StoreError::Unsupported(format!(
                "{} needs the store closed: stop the server and run tripletrail store upgrade",
                step.what
            )));
        }
        if let Some(step) = plan.steps.first() {
            progress(&format!("{} ({})", step.what, bytes_text(step.bytes)));
            let started = std::time::Instant::now();
            // The restore point is taken under the writer lock the rewrite holds: no write
            // lands between the two (#517).
            self.rewrite_checkpoint_after(restore::take)?;
            progress(&format!(
                "  done in {:.1} s",
                started.elapsed().as_secs_f64()
            ));
        }
        let after = self.upgrade_info()?.ok_or_else(not_open)?;
        let dir = self
            .inner
            .writer
            .lock_unpoisoned()
            .as_ref()
            .map(|d| d.dir().to_owned());
        if let Some(dir) = dir {
            restore::mark_done(&dir, after.generation)?;
        }
        Ok(after)
    }

    /// The restore point of the closed store in `dir` (#517): the checkpoint and log an
    /// upgrade left for [`Store::rollback`]. `None` when it has none.
    pub fn restore_point(dir: impl AsRef<Path>) -> Result<Option<RestorePoint>, StoreError> {
        restore::restore_point(dir.as_ref())
    }

    /// What [`Store::rollback`] of the closed store in `dir` would drop.
    pub fn rollback_plan(dir: impl AsRef<Path>) -> Result<(RestorePoint, Rollback), StoreError> {
        let dir = dir.as_ref();
        let _lock = persist::lock(dir, false)?;
        restore::plan(dir)
    }

    /// Makes the restore point of the closed store in `dir` current again (#517), so that the
    /// release that wrote it opens the store: the checkpoint and log of before the upgrade
    /// come back, every later one goes, and the store starts a new timeline. Refuses, changing
    /// nothing, when that drops transactions or checkpoints written since the upgrade, unless
    /// `force`. A crash leaves a store that is refused at open until this runs again.
    pub fn rollback(dir: impl AsRef<Path>, force: bool) -> Result<Rollback, StoreError> {
        let dir = dir.as_ref();
        let _lock = persist::lock(dir, true)?;
        restore::rollback(dir, force)
    }

    /// Removes the restore point of the store in `dir` (#517), freeing what only it holds;
    /// whether there was one. The store may be open meanwhile.
    pub fn finish_upgrade(dir: impl AsRef<Path>) -> Result<bool, StoreError> {
        restore::finish(dir.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::{GraphNameRef, NamedNodeRef, QuadRef};
    use std::path::PathBuf;

    fn quad(i: usize) -> oxigraph::model::Quad {
        let s = format!("http://example.com/s{i}");
        QuadRef::new(
            NamedNodeRef::new(&s).unwrap(),
            NamedNodeRef::new("http://example.com/p").unwrap(),
            NamedNodeRef::new("http://example.com/o").unwrap(),
            GraphNameRef::DefaultGraph,
        )
        .into_owned()
    }

    /// A store of `n` quads with a checkpoint, and one more quad in its log.
    fn store(dir: &Path, n: usize) {
        let store = Store::open(dir).unwrap();
        store.bulk_load_quads((0..n).map(quad)).unwrap();
        store.checkpoint().unwrap();
        store.insert(quad(n).as_ref()).unwrap();
    }

    fn count(dir: &Path) -> usize {
        Store::open_read_only(dir).unwrap().len()
    }

    /// The files of the current checkpoint as `store_info` sees them: none older.
    #[test]
    fn a_store_this_build_wrote_is_up_to_date() {
        let dir = tripletrail_testdir::tempdir("upgrade-current");
        store(&dir, 10);
        let info = Store::store_info(&dir).unwrap();
        assert!(info.up_to_date(), "{info:?}");
        assert_eq!(info.format, 1);
        assert!(info.log_bytes > 0);
        let dict = info.files.iter().find(|f| f.name == "dict.bin").unwrap();
        assert_eq!(
            (dict.tag.as_deref(), dict.version),
            (Some("OXGSDIC6"), Version::Current)
        );
        let checksums = info.files.iter().find(|f| f.name == "checksums").unwrap();
        assert_eq!(
            (checksums.tag.as_deref(), checksums.version),
            (None, Version::None)
        );
        let mut lines = Vec::new();
        let after = Store::upgrade(&dir, &mut |l| lines.push(l.to_owned())).unwrap();
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(after.generation, info.generation);
    }

    #[test]
    fn versions_against_this_build() {
        assert_eq!(
            persist::version_of("dict.bin", b"OXGSDIC9"),
            Version::Current
        );
        assert_eq!(
            persist::version_of("dict-3.bin", b"OXGSDIC2"),
            Version::Older
        );
        assert_eq!(persist::version_of("dict.bin", b"OXGSDIC4"), Version::Older);
        assert_eq!(persist::version_of("dict.bin", b"OXGSDIC7"), Version::Older);
        assert_eq!(
            persist::version_of("geoms.bin", b"OXGSGEO3"),
            Version::Older
        );
        assert_eq!(
            persist::version_of("geoms.bin", b"OXGSGEO5"),
            Version::Newer
        );
        assert_eq!(
            persist::version_of("geoms-1.bin", b"OXGSGEO2"),
            Version::Older
        );
        assert_eq!(
            persist::version_of("gspo.seg", b"OXGSSEG5"),
            Version::Current
        );
        assert_eq!(
            persist::version_of("spog.0a.seg", b"OXGSSEG3"),
            Version::Older
        );
        assert_eq!(
            persist::version_of("stats.bin", b"OXGSSTA1"),
            Version::Older
        );
        assert_eq!(
            persist::version_of("dict-1.idx", b"OXGSDIX1"),
            Version::Current
        );
        assert_eq!(persist::version_of("compact-keys", b""), Version::None);
        assert_eq!(persist::version_of("dict.bin", b"garbage!"), Version::None);
    }

    /// A file of an older version is rewritten: a checkpoint whose files are all new.
    #[test]
    fn an_older_file_is_rewritten() {
        let dir = tripletrail_testdir::tempdir("upgrade-rewrite");
        store(&dir, 20);
        // The stats file of version 1: counted again when read, and rewritten by an upgrade.
        let cp = persist::generation_paths(&dir, persist::current_generation(&dir).unwrap()).0;
        let stats = cp.join("stats.bin");
        let mut bytes = fs::read(&stats).unwrap();
        bytes[..8].copy_from_slice(b"OXGSSTA1");
        fs::write(&stats, bytes).unwrap();
        let info = Store::store_info(&dir).unwrap();
        assert_eq!(info.steps.len(), 1, "{info:?}");
        assert!(
            info.steps[0].what.contains("stats.bin is OXGSSTA1"),
            "{info:?}"
        );
        let mut lines = Vec::new();
        let after = Store::upgrade(&dir, &mut |l| lines.push(l.to_owned())).unwrap();
        assert!(after.up_to_date(), "{after:?}");
        assert_eq!(after.generation, info.generation + 1);
        assert_eq!(after.log_bytes, 0);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(count(&dir), 21);
        // The old checkpoint is gone: at most the store and one checkpoint on disk.
        let checkpoints = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("checkpoint-"))
            .count();
        assert_eq!(checkpoints, 1);
        // No file of the new checkpoint shares its blocks with one of the old.
        Store::open(&dir)
            .unwrap()
            .insert(quad(99).as_ref())
            .unwrap();
        assert_eq!(count(&dir), 22);
    }

    /// The rewrite on an open store, as the server runs it: reads and writes go on.
    #[test]
    fn an_open_store_is_rewritten_in_place() {
        let dir = tripletrail_testdir::tempdir("upgrade-open");
        store(&dir, 20);
        let cp = persist::generation_paths(&dir, persist::current_generation(&dir).unwrap()).0;
        let stats = cp.join("stats.bin");
        let mut bytes = fs::read(&stats).unwrap();
        bytes[..8].copy_from_slice(b"OXGSSTA1");
        fs::write(&stats, bytes).unwrap();
        let open = Store::open(&dir).unwrap();
        let info = open.upgrade_info().unwrap().unwrap();
        assert_eq!(info.steps.len(), 1, "{info:?}");
        assert_eq!(info.steps[0].kind, StepKind::Rewrite);
        let mut lines = Vec::new();
        let after = open
            .upgrade_open(&mut |l| lines.push(l.to_owned()))
            .unwrap();
        assert!(after.up_to_date(), "{after:?}");
        assert_eq!(after.generation, info.generation + 1);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert_eq!(open.len(), 21);
        open.insert(quad(50).as_ref()).unwrap();
        assert_eq!(open.len(), 22);
        // Up to date: nothing more to run.
        let mut more = Vec::new();
        open.upgrade_open(&mut |l| more.push(l.to_owned())).unwrap();
        assert!(more.is_empty(), "{more:?}");
        drop(open);
        assert_eq!(count(&dir), 22);
        // An in-memory store has nothing to upgrade.
        assert!(Store::new().upgrade_info().unwrap().is_none());
        assert!(Store::new().upgrade_open(&mut |_| {}).is_err());
    }

    /// The upgrade of an open store while the spatial index is saved beside its checkpoints
    /// (#748): the save writes `spatial.key` in the checkpoint's directory through a `.tmp`
    /// file it renames, on a thread of its own, while the restore point is taken. Every
    /// upgrade succeeds, and the restore point holds no index file: the index is a cache a
    /// rolled-back store builds again.
    #[test]
    fn an_open_store_is_upgraded_while_its_index_is_saved() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tripletrail_testdir::tempdir("upgrade-while-saved");
        store(&dir, 20);
        let open = Store::open(&dir).unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // As the spatial index save writes its key: a temporary file, renamed into place.
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let Ok(g) = persist::current_generation(&dir) else {
                        continue;
                    };
                    let cp = persist::generation_paths(&dir, g).0;
                    let tmp = cp.join(format!("{}.tmp", persist::SPATIAL_KEY));
                    if fs::write(&tmp, [0u8; 48]).is_ok() {
                        let _ = fs::rename(&tmp, cp.join(persist::SPATIAL_KEY));
                    }
                }
            });
            // The saver stops however the rounds end, a failed one included.
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _stop = Stop(&stop);
            for round in 0..60 {
                // Each round has a rewrite to run (nothing else writes to the store).
                age_stats(&dir);
                let info = open.upgrade_info().unwrap().unwrap();
                assert_eq!(info.steps.len(), 1, "round {round}: {info:?}");
                let after = open
                    .upgrade_open(&mut |_| {})
                    .unwrap_or_else(|e| panic!("round {round}: {e}"));
                assert!(after.up_to_date(), "round {round}: {after:?}");
                let point = Store::restore_point(&dir).unwrap().unwrap();
                let held = snapshot(&point.path);
                assert!(
                    !held.iter().any(|(p, _)| p
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with(persist::SPATIAL_KEY))),
                    "round {round}: an index file in the restore point"
                );
            }
        });
        assert_eq!(open.len(), 21);
    }

    /// Marks the stats file of the current checkpoint of `dir` as of version 1, which an
    /// upgrade rewrites; returns the checkpoint's generation.
    fn age_stats(dir: &Path) -> u64 {
        let generation = persist::current_generation(dir).unwrap();
        let stats = persist::generation_paths(dir, generation)
            .0
            .join("stats.bin");
        let mut bytes = fs::read(&stats).unwrap();
        bytes[..8].copy_from_slice(b"OXGSSTA1");
        fs::write(&stats, bytes).unwrap();
        generation
    }

    fn stats_tag(dir: &Path) -> Vec<u8> {
        let generation = persist::current_generation(dir).unwrap();
        let stats = persist::generation_paths(dir, generation)
            .0
            .join("stats.bin");
        fs::read(stats).unwrap()[..8].to_vec()
    }

    /// A closed store leaves its directory still (#755): the old checkpoints a checkpoint
    /// retired are deleted before the store lets go of it, so a listing right after the close
    /// meets no `stale-…` directory on its way out.
    #[test]
    fn a_closed_store_leaves_no_checkpoint_being_deleted() {
        let dir = tripletrail_testdir::tempdir("upgrade-closed-still");
        for round in 0..20 {
            let store = Store::open(&dir).unwrap();
            store
                .bulk_load_quads((round * 200..round * 200 + 200).map(quad))
                .unwrap();
            store.checkpoint().unwrap();
            store.insert(quad(100_000 + round).as_ref()).unwrap();
            store.checkpoint().unwrap();
            drop(store);
            let stale: Vec<String> = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with(crate::persist::STALE))
                .collect();
            assert!(stale.is_empty(), "round {round}: {stale:?}");
        }
    }

    /// Every file under `dir` with its bytes, for "changed nothing".
    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_owned()];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).unwrap().flatten() {
                if e.file_type().unwrap().is_dir() {
                    stack.push(e.path());
                } else {
                    out.push((e.path(), fs::read(e.path()).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    /// `--upgrade auto` (#517): the store upgraded at open with a restore point, and a
    /// rollback that brings back the files of before.
    #[test]
    fn an_automatic_upgrade_keeps_a_restore_point_to_roll_back_to() {
        let dir = tripletrail_testdir::tempdir("upgrade-auto");
        store(&dir, 20);
        let before = age_stats(&dir);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        let info = Store::store_info(&dir).unwrap();
        assert!(info.up_to_date(), "{info:?}");
        let point = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(point.generation, before);
        assert_eq!(point.upgraded, Some(info.generation));
        assert_eq!(
            point.path.file_name().unwrap().to_string_lossy(),
            format!("pre-upgrade-{}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(count(&dir), 21);
        // Up to date now: opening again changes nothing.
        let again = snapshot(&dir);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        assert_eq!(snapshot(&dir), again);
        // Nothing written since: the rollback needs no --force.
        let (_, drops) = Store::rollback_plan(&dir).unwrap();
        assert!(!drops.drops_writes(), "{drops:?}");
        let done = Store::rollback(&dir, false).unwrap();
        assert_eq!(done.generation, before);
        assert_eq!(persist::current_generation(&dir).unwrap(), before);
        assert_eq!(stats_tag(&dir), b"OXGSSTA1");
        assert!(Store::restore_point(&dir).unwrap().is_none());
        assert!(!persist::generation_paths(&dir, before + 1).0.exists());
        assert_eq!(count(&dir), 21);
        let open = Store::open_as_is(&dir).unwrap();
        open.insert(quad(70).as_ref()).unwrap();
        drop(open);
        assert_eq!(count(&dir), 22);
    }

    /// Writes after the upgrade: the rollback says what it drops and needs `force`.
    #[test]
    fn a_rollback_that_drops_writes_needs_force() {
        let dir = tripletrail_testdir::tempdir("upgrade-rollback-force");
        store(&dir, 10);
        let before = age_stats(&dir);
        let open = Store::open_as_is(&dir).unwrap();
        open.upgrade_open(&mut |_| {}).unwrap();
        open.insert(quad(40).as_ref()).unwrap();
        open.insert(quad(41).as_ref()).unwrap();
        drop(open);
        let point = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(
            (point.generation, point.upgraded),
            (before, Some(before + 1))
        );
        let unchanged = snapshot(&dir);
        let refused = Store::rollback(&dir, false).unwrap_err().to_string();
        assert!(refused.contains("2 transactions logged"), "{refused}");
        assert!(refused.contains("--force"), "{refused}");
        assert_eq!(snapshot(&dir), unchanged);
        // A checkpoint since the upgrade counts too.
        let open = Store::open_as_is(&dir).unwrap();
        open.checkpoint().unwrap();
        open.insert(quad(42).as_ref()).unwrap();
        drop(open);
        let (_, drops) = Store::rollback_plan(&dir).unwrap();
        assert!(
            drops.transactions >= 1 && drops.checkpoints >= 1,
            "{drops:?}"
        );
        // Every later checkpoint is counted, whatever its log says.
        let open = Store::open_as_is(&dir).unwrap();
        open.checkpoint().unwrap();
        drop(open);
        let (_, later) = Store::rollback_plan(&dir).unwrap();
        assert_eq!(
            later.checkpoints,
            drops.checkpoints + 1,
            "{later:?} {drops:?}"
        );
        let drops = later;
        let done = Store::rollback(&dir, true).unwrap();
        assert_eq!(done, drops);
        assert_eq!(count(&dir), 11);
        assert_eq!(stats_tag(&dir), b"OXGSSTA1");
        // A new timeline: the dropped writes' logs never mix with the store's from here on.
        let timeline = persist::timeline_of(&dir);
        assert!(timeline.is_none(), "{timeline:?}");
    }

    /// `--upgrade refuse`: an error naming `store upgrade`, and not a byte changed.
    #[test]
    fn refuse_changes_nothing() {
        let dir = tripletrail_testdir::tempdir("upgrade-refuse");
        store(&dir, 10);
        age_stats(&dir);
        let unchanged = snapshot(&dir);
        let refused = before_open_with(&dir, UpgradePolicy::Refuse)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("tripletrail store upgrade"), "{refused}");
        assert_eq!(snapshot(&dir), unchanged);
    }

    /// A crash during an automatic upgrade: after the restore point, and after the rewrite
    /// but before the restore point says it is done. The next open finishes either, and the
    /// restore point is the store of before the upgrade.
    #[test]
    fn an_automatic_upgrade_a_crash_stopped_is_finished_at_the_next_open() {
        let dir = tripletrail_testdir::tempdir("upgrade-auto-crash");
        store(&dir, 10);
        let before = age_stats(&dir);
        // Crashed right after the restore point was taken.
        {
            let _lock = persist::lock(&dir, true).unwrap();
            restore::take(&dir, before).unwrap();
        }
        assert_eq!(Store::restore_point(&dir).unwrap().unwrap().upgraded, None);
        assert_eq!(count(&dir), 11);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        let point = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(
            (point.generation, point.upgraded),
            (before, Some(before + 1))
        );
        assert!(Store::store_info(&dir).unwrap().up_to_date());

        // Crashed after the rewrite, before the restore point was marked done.
        let dir = tripletrail_testdir::tempdir("upgrade-auto-crash-2");
        store(&dir, 10);
        let before = age_stats(&dir);
        {
            let _lock = persist::lock(&dir, true).unwrap();
            restore::take(&dir, before).unwrap();
        }
        Store::open_as_is(&dir)
            .unwrap()
            .rewrite_checkpoint()
            .unwrap();
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        let point = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(
            (point.generation, point.upgraded),
            (before, Some(before + 1))
        );
        Store::rollback(&dir, false).unwrap();
        assert_eq!(stats_tag(&dir), b"OXGSSTA1");
        assert_eq!(count(&dir), 11);
    }

    /// A rollback a crash stopped: the store is refused until the rollback runs again.
    #[test]
    fn a_rollback_a_crash_stopped_is_finished_by_the_next() {
        let dir = tripletrail_testdir::tempdir("upgrade-rollback-crash");
        store(&dir, 10);
        let before = age_stats(&dir);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        // As if the rollback had stopped after its first step.
        fs::write(dir.join("ROLLBACK"), format!("{before}\n")).unwrap();
        let refused = Store::open(&dir).err().unwrap().to_string();
        assert!(refused.contains("store rollback again"), "{refused}");
        assert!(Store::open_read_only(&dir).is_err());
        Store::rollback(&dir, false).unwrap();
        assert!(!dir.join("ROLLBACK").exists());
        assert_eq!(count(&dir), 11);
        assert_eq!(stats_tag(&dir), b"OXGSSTA1");
    }

    /// A rollback a crash stopped after it removed the restore point, before the marker: the
    /// next one finishes the clean-up.
    #[test]
    fn a_rollback_stopped_after_its_restore_point_went_is_finished() {
        let dir = tripletrail_testdir::tempdir("upgrade-rollback-crash-late");
        store(&dir, 10);
        let before = age_stats(&dir);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        Store::rollback(&dir, false).unwrap();
        // As if it had stopped before removing the marker, with a later log still there.
        fs::write(dir.join("ROLLBACK"), format!("{before}\n")).unwrap();
        fs::write(persist::generation_paths(&dir, before + 1).1, "").unwrap();
        assert!(Store::open(&dir).is_err());
        let done = Store::rollback(&dir, false).unwrap();
        assert_eq!(done.generation, before);
        assert!(!dir.join("ROLLBACK").exists());
        assert!(!persist::generation_paths(&dir, before + 1).1.exists());
        assert_eq!(count(&dir), 11);
        Store::open(&dir).unwrap();
    }

    /// An upgrade a crash stopped, then writes and checkpoints with the store opened as it is,
    /// then an automatic open that marks the upgrade done: the rollback counts those writes.
    #[test]
    fn writes_after_a_stopped_upgrade_count_for_the_rollback() {
        let dir = tripletrail_testdir::tempdir("upgrade-stopped-writes");
        store(&dir, 10);
        let before = age_stats(&dir);
        {
            let _lock = persist::lock(&dir, true).unwrap();
            restore::take(&dir, before).unwrap();
        }
        let open = Store::open_as_is(&dir).unwrap();
        open.insert(quad(80).as_ref()).unwrap();
        open.checkpoint().unwrap();
        open.insert(quad(81).as_ref()).unwrap();
        open.insert(quad(82).as_ref()).unwrap();
        open.checkpoint().unwrap();
        drop(open);
        assert_eq!(count(&dir), 14);
        before_open_with(&dir, UpgradePolicy::Auto).unwrap();
        let point = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(point.upgraded, Some(before + 1));
        let (_, drops) = Store::rollback_plan(&dir).unwrap();
        assert!(drops.drops_writes(), "{drops:?}");
        let refused = Store::rollback(&dir, false).unwrap_err().to_string();
        assert!(refused.contains("--force"), "{refused}");
        assert_eq!(count(&dir), 14);
    }

    /// The next upgrade replaces the restore point; `finish_upgrade` removes it.
    #[test]
    fn the_restore_point_goes_with_the_next_upgrade_or_finish() {
        let dir = tripletrail_testdir::tempdir("upgrade-finish");
        store(&dir, 10);
        age_stats(&dir);
        Store::upgrade(&dir, &mut |_| {}).unwrap();
        let first = Store::restore_point(&dir).unwrap().unwrap();
        let later = age_stats(&dir);
        Store::upgrade(&dir, &mut |_| {}).unwrap();
        let second = Store::restore_point(&dir).unwrap().unwrap();
        assert_eq!(second.generation, later);
        assert!(second.generation > first.generation);
        let points = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("pre-upgrade-"))
            .count();
        assert_eq!(points, 1);
        assert!(Store::finish_upgrade(&dir).unwrap());
        assert!(Store::restore_point(&dir).unwrap().is_none());
        assert!(!Store::finish_upgrade(&dir).unwrap());
        assert!(Store::rollback(&dir, true).is_err());
        assert_eq!(count(&dir), 11);
    }

    /// Copies the files of a checkpoint: the conversion of the test step.
    fn copy_checkpoint(from: &Path, to: &Path) -> Result<(), StoreError> {
        for e in fs::read_dir(from)? {
            let e = e?;
            fs::copy(e.path(), to.join(e.file_name()))?;
        }
        Ok(())
    }

    static KILL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// A test-only `FORMAT` 1 to 2: the files copied, or, while [`KILL`] is set, half of them
    /// before the process "dies".
    fn test_step(from: &Path, to: &Path) -> Result<(), StoreError> {
        if KILL.load(std::sync::atomic::Ordering::SeqCst) {
            let names: Vec<_> = fs::read_dir(from)?.flatten().collect();
            for e in &names[..names.len() / 2] {
                fs::copy(e.path(), to.join(e.file_name()))?;
            }
            return Err(StoreError::Unsupported("killed".to_owned()));
        }
        copy_checkpoint(from, to)
    }

    const TEST_STEPS: &[FormatStep] = &[FormatStep {
        from: 1,
        what: "a test-only format",
        convert: &test_step,
    }];

    /// The `FORMAT` n to n+1 path, with a kill in the middle and a second run that finishes.
    #[test]
    fn a_format_step_survives_a_kill_and_runs_again() {
        let dir = tripletrail_testdir::tempdir("upgrade-format");
        store(&dir, 30);
        let before = persist::current_generation(&dir).unwrap();
        let plan = info_with(&dir, TEST_STEPS, 2).unwrap();
        // The log is folded in first, then the format raised.
        assert_eq!(plan.steps.len(), 2, "{plan:?}");
        assert_eq!(plan.steps[0].kind, StepKind::Rewrite, "{plan:?}");
        assert_eq!(plan.steps[1].kind, StepKind::Format { from: 1 }, "{plan:?}");

        KILL.store(true, std::sync::atomic::Ordering::SeqCst);
        let killed = upgrade_with(&dir, TEST_STEPS, 2, &mut |_| {});
        assert!(killed.is_err());
        // The rewrite is done, the format step is not: the store is of format 1 still, its
        // half-written checkpoint not current, and it opens with this build.
        assert_eq!(persist::store_format(&dir).unwrap(), 1);
        assert_eq!(persist::current_generation(&dir).unwrap(), before + 1);
        assert!(persist::generation_paths(&dir, before + 2).0.exists());
        assert_eq!(count(&dir), 31);
        let plan = info_with(&dir, TEST_STEPS, 2).unwrap();
        assert_eq!(plan.steps.len(), 1, "{plan:?}");

        KILL.store(false, std::sync::atomic::Ordering::SeqCst);
        let after = upgrade_with(&dir, TEST_STEPS, 2, &mut |_| {}).unwrap();
        assert!(after.up_to_date(), "{after:?}");
        assert_eq!(after.format, 2);
        assert_eq!(after.generation, before + 2);
        assert_eq!(fs::read_to_string(dir.join("FORMAT")).unwrap().trim(), "2");
        // This build writes format 1: it refuses the store now, as a newer one's.
        let refused = Store::open_read_only(&dir).err().unwrap();
        assert!(refused.to_string().contains("format 2"), "{refused}");
        // The checkpoint holds the data.
        fs::write(dir.join("FORMAT"), "1\n").unwrap();
        fs::remove_file(persist::generation_paths(&dir, before + 2).0.join("FORMAT")).unwrap();
        assert_eq!(count(&dir), 31);
    }

    /// A crash after the switch, before the store's `FORMAT` is written: the checkpoint's own
    /// `FORMAT` says what the store is.
    #[test]
    fn the_checkpoint_says_its_format_after_the_switch() {
        let dir = tripletrail_testdir::tempdir("upgrade-switch");
        store(&dir, 5);
        Store::open(&dir).unwrap().checkpoint().unwrap();
        let lock = persist::lock(&dir, true).unwrap();
        persist::raise_format(&dir, 2, &copy_checkpoint).unwrap();
        drop(lock);
        // As if the last write had not happened.
        fs::write(dir.join("FORMAT"), "1\n").unwrap();
        assert_eq!(persist::store_format(&dir).unwrap(), 2);
        assert!(Store::open(&dir).is_err());
        assert!(info_with(&dir, TEST_STEPS, 2).unwrap().up_to_date());
    }
}
