//! Restore points (#517): before an upgrade changes a store, the current checkpoint and its
//! log are hard-linked into `pre-upgrade-<version>/` in the store's directory, so that
//! `tripletrail store rollback` can make them current again and the release that wrote them
//! opens the store. Links cost almost no disk until a later checkpoint replaces the files.
//!
//! ```text
//! dir/pre-upgrade-0.4.0/UPGRADE          what the restore point holds (see below)
//! dir/pre-upgrade-0.4.0/checkpoint-n/    the checkpoint before the upgrade (links)
//! dir/pre-upgrade-0.4.0/wal-n.log        its log (a link)
//! dir/pre-upgrade-0.4.0/CURRENT          `n`
//! dir/pre-upgrade-0.4.0/FORMAT           the store's format then, if it had the file
//! ```
//!
//! `UPGRADE` holds `upgraded-by <version>`, `generation <n>` and `time <ms>`, and, once the
//! upgrade is done, `upgraded <generation after it>`. A restore point without that line is
//! of an upgrade a crash stopped: the next one keeps it and finishes the work. One restore
//! point at most: the next upgrade replaces it, and `store upgrade --finish` removes it.
//!
//! A rollback writes `ROLLBACK` (the generation it goes back to) before it changes anything,
//! and removes it last: a store with the file is refused at open until `store rollback` runs
//! again and finishes.

use crate::StoreError;
use crate::persist::{self, STALE};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};

const PREFIX: &str = "pre-upgrade-";
const INFO: &str = "UPGRADE";
const ROLLBACK: &str = "ROLLBACK";

/// A store's restore point: the checkpoint and log as they were before an upgrade.
#[derive(Clone, Debug)]
pub struct RestorePoint {
    /// Its directory, `pre-upgrade-<version>` in the store's.
    pub path: PathBuf,
    /// The TripleTrail that upgraded the store.
    pub upgraded_by: String,
    /// The generation of the checkpoint it holds: the store's before the upgrade.
    pub generation: u64,
    /// The store's generation right after the upgrade; `None` while the upgrade is not done.
    pub upgraded: Option<u64>,
    /// When it was taken, in milliseconds since 1970.
    pub time: u64,
    /// The bytes of its files that no file of the store shares any more: what removing it
    /// frees. `None` where the platform does not say how many links a file has.
    pub bytes_alone: Option<u64>,
}

/// What [`crate::Store::rollback`] drops, or dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rollback {
    /// The generation the store goes back to.
    pub generation: u64,
    /// The transactions logged since the upgrade, in the logs still on disk.
    pub transactions: u64,
    /// The checkpoints written since the upgrade's own: what they folded in goes too, bulk
    /// loads and transactions whose logs are gone among it, which `transactions` cannot
    /// count.
    pub checkpoints: u64,
}

impl Rollback {
    /// Whether going back drops anything written after the upgrade.
    pub fn drops_writes(&self) -> bool {
        self.transactions > 0 || self.checkpoints > 0
    }

    /// What going back drops, in a sentence.
    pub fn text(&self) -> String {
        if !self.drops_writes() {
            return "nothing was written since the upgrade".to_owned();
        }
        let mut parts = Vec::new();
        if self.transactions > 0 {
            parts.push(format!(
                "{} logged",
                plural(self.transactions, "transaction")
            ));
        }
        if self.checkpoints > 0 {
            parts.push(format!(
                "{} with all {} folded in (bulk loads too)",
                plural(self.checkpoints, "checkpoint"),
                if self.checkpoints == 1 { "it" } else { "they" }
            ));
        }
        format!("{} written since the upgrade", parts.join(" and "))
    }
}

fn plural(n: u64, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The restore points in `dir` (made, or being made), by path.
fn restore_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(PREFIX) || name.starts_with(&format!(".{PREFIX}"))
        })
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs
}

/// The restore point of the store in `dir`, if it has one.
pub fn restore_point(dir: &Path) -> Result<Option<RestorePoint>, StoreError> {
    for path in restore_dirs(dir) {
        let info = path.join(INFO);
        // Being made: no restore point yet.
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        {
            continue;
        }
        let text = match fs::read_to_string(&info) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let field = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
                .map(str::trim)
        };
        let number = |key: &str| -> Result<u64, StoreError> {
            field(key)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| StoreError::Corrupt(info.display().to_string()))
        };
        return Ok(Some(RestorePoint {
            upgraded_by: field("upgraded-by").unwrap_or("?").to_owned(),
            generation: number("generation")?,
            upgraded: field("upgraded").and_then(|v| v.parse().ok()),
            time: number("time")?,
            bytes_alone: bytes_alone(&path),
            path,
        }));
    }
    Ok(None)
}

#[cfg(unix)]
fn bytes_alone(dir: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let mut sum = 0;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let meta = entry.metadata().ok()?;
        if meta.is_dir() {
            sum += bytes_alone(&entry.path())?;
        } else if meta.nlink() == 1 {
            sum += meta.len();
        }
    }
    Some(sum)
}

#[cfg(not(unix))]
fn bytes_alone(_: &Path) -> Option<u64> {
    None
}

/// Links the files under `from` into the new directory `to` (copies them where a link
/// fails, as on a file system without hard links), but the saved spatial index's key and
/// files being written (#748, [`persist::derived`]): a save of the index writes them in the
/// checkpoint while it is copied, and they are a cache a rolled-back store builds again.
fn link_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if persist::derived(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            link_tree(&entry.path(), &target)?;
        } else if fs::hard_link(entry.path(), &target).is_err() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Takes a restore point of the store in `dir` at generation `generation`, whose writer is
/// held by the caller (the store closed and locked, or the writer lock of the open store), so
/// that nothing is appended to its log meanwhile. Keeps a restore point of an upgrade that
/// did not finish: it holds the store as it was before that one. Replaces any other.
pub(crate) fn take(dir: &Path, generation: u64) -> Result<(), StoreError> {
    if let Some(point) = restore_point(dir)?
        && point.upgraded.is_none()
    {
        return Ok(());
    }
    for old in restore_dirs(dir) {
        fs::remove_dir_all(&old)?;
    }
    let name = format!("{PREFIX}{}", env!("CARGO_PKG_VERSION"));
    let tmp = dir.join(format!(".{name}"));
    fs::create_dir_all(&tmp)?;
    let (checkpoint, log) = persist::generation_paths(dir, generation);
    if generation > 0 {
        link_tree(
            &checkpoint,
            &tmp.join(checkpoint.file_name().unwrap_or_default()),
        )?;
    }
    if log.exists() {
        let to = tmp.join(log.file_name().unwrap_or_default());
        if fs::hard_link(&log, &to).is_err() {
            fs::copy(&log, &to)?;
        }
    }
    for file in ["CURRENT", "FORMAT"] {
        if dir.join(file).is_file() {
            fs::copy(dir.join(file), tmp.join(file))?;
        }
    }
    {
        let mut f = File::create(tmp.join(INFO))?;
        writeln!(
            f,
            "upgraded-by {}\ngeneration {generation}\ntime {}",
            env!("CARGO_PKG_VERSION"),
            now_millis()
        )?;
        f.sync_all()?;
    }
    persist::sync_tree(&tmp)?;
    persist::rename_dir(&tmp, &dir.join(&name))?;
    persist::sync_dir(dir)?;
    Ok(())
}

/// Notes in the restore point of the store in `dir` that its upgrade is done, at generation
/// `upgraded`; nothing when it has none, or the note is there.
pub(crate) fn mark_done(dir: &Path, upgraded: u64) -> Result<(), StoreError> {
    let Some(point) = restore_point(dir)? else {
        return Ok(());
    };
    if point.upgraded.is_some() {
        return Ok(());
    }
    let info = point.path.join(INFO);
    let mut text = fs::read_to_string(&info)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("upgraded {upgraded}\n"));
    let tmp = point.path.join(format!("{INFO}.tmp"));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &info)?;
    persist::sync_dir(&point.path)?;
    Ok(())
}

/// Notes in the restore point of the store in `dir`, whose upgrade a crash stopped and which
/// is up to date now at generation `current`, that the upgrade is done. Its own checkpoint is
/// at most the one after the restore point's: every later one (writes made while the store was
/// opened as it is, a `load`) counts as written since the upgrade, for [`rollback`]'s check.
pub(crate) fn mark_done_late(dir: &Path, current: u64) -> Result<(), StoreError> {
    let Some(point) = restore_point(dir)? else {
        return Ok(());
    };
    mark_done(dir, current.min(point.generation + 1))
}

/// Refuses a store whose rollback did not finish.
pub(crate) fn check_no_rollback(dir: &Path) -> Result<(), StoreError> {
    if dir.join(ROLLBACK).exists() {
        return Err(StoreError::Unsupported(format!(
            "a store rollback of {} did not finish: run tripletrail store rollback again",
            dir.display()
        )));
    }
    Ok(())
}

/// What rolling the store in `dir` back to `point` drops.
fn what_it_drops(dir: &Path, point: &RestorePoint) -> Result<Rollback, StoreError> {
    let current = persist::current_generation(dir)?;
    let g = point.generation;
    // An upgrade a crash stopped wrote at most the rewrite's checkpoint.
    let upgraded = point
        .upgraded
        .unwrap_or(if current > g { g + 1 } else { g });
    // The log of the restore point's own generation is the restore point's (a link).
    let logged = |n: u64| -> Result<Option<u64>, StoreError> {
        let log = persist::generation_paths(dir, n).1;
        if log.exists() {
            Ok(Some(persist::read_log(&log)?.2))
        } else {
            Ok(None)
        }
    };
    let mut transactions = 0;
    for n in (upgraded.max(g + 1))..=current {
        transactions += logged(n)?.unwrap_or(0);
    }
    Ok(Rollback {
        generation: point.generation,
        transactions,
        checkpoints: current.saturating_sub(upgraded),
    })
}

/// What [`rollback`] of the store in `dir` would drop, with its restore point; an error when
/// it has none.
pub(crate) fn plan(dir: &Path) -> Result<(RestorePoint, Rollback), StoreError> {
    let point = restore_point(dir)?.ok_or_else(|| {
        StoreError::Unsupported(format!(
            "{} has no restore point: it was not upgraded by this TripleTrail, or the restore point was removed (store upgrade --finish)",
            dir.display()
        ))
    })?;
    let drops = what_it_drops(dir, &point)?;
    Ok((point, drops))
}

fn write_synced(path: &Path, text: &str) -> Result<(), StoreError> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Makes the restore point of the closed store in `dir` (locked by the caller) current again.
/// Refuses, changing nothing, when that drops writes made since the upgrade and `force` is
/// not given. A rollback a crash stopped is finished whatever it drops.
pub(crate) fn rollback(dir: &Path, force: bool) -> Result<Rollback, StoreError> {
    let marker = dir.join(ROLLBACK);
    let resumed = marker.exists();
    if resumed && restore_point(dir)?.is_none() {
        return finish_without_restore_point(dir, &marker);
    }
    let (point, drops) = plan(dir)?;
    if !resumed && drops.drops_writes() && !force {
        return Err(StoreError::Unsupported(format!(
            "rolling {} back drops {}: run it again with --force to drop them",
            dir.display(),
            drops.text()
        )));
    }
    let g = point.generation;
    write_synced(&marker, &format!("{g}\n"))?;
    persist::sync_dir(dir)?;
    // The checkpoint and log of the restore point, linked back in place of any left.
    let (checkpoint, log) = persist::generation_paths(dir, g);
    if g > 0 {
        let _ = fs::remove_dir_all(&checkpoint);
        link_tree(
            &point.path.join(checkpoint.file_name().unwrap_or_default()),
            &checkpoint,
        )?;
        persist::sync_tree(&checkpoint)?;
    }
    let saved_log = point.path.join(log.file_name().unwrap_or_default());
    let _ = fs::remove_file(&log);
    if saved_log.exists() {
        if fs::hard_link(&saved_log, &log).is_err() {
            fs::copy(&saved_log, &log)?;
        }
    } else {
        File::create(&log)?;
    }
    crate::persist::sync_file(&log)?;
    let saved_format = point.path.join("FORMAT");
    if saved_format.exists() {
        write_synced(&dir.join("FORMAT"), &fs::read_to_string(&saved_format)?)?;
    } else {
        let _ = fs::remove_file(dir.join("FORMAT"));
    }
    write_synced(&dir.join("CURRENT"), &format!("{g}\n"))?;
    persist::sync_dir(dir)?;
    // Every later generation goes, and the store starts a new timeline.
    remove_other_generations(dir, g)?;
    fs::remove_dir_all(&point.path)?;
    fs::remove_file(&marker)?;
    persist::sync_dir(dir)?;
    Ok(drops)
}

/// A rollback a crash stopped after it removed the restore point: `CURRENT`, the checkpoint
/// and the log of the generation in `ROLLBACK` are back already, so only the clean-up is left.
fn finish_without_restore_point(dir: &Path, marker: &Path) -> Result<Rollback, StoreError> {
    let g: u64 = fs::read_to_string(marker)?
        .trim()
        .parse()
        .map_err(|_| StoreError::Corrupt(marker.display().to_string()))?;
    if persist::current_generation(dir)? != g {
        return Err(StoreError::Corrupt(marker.display().to_string()));
    }
    remove_other_generations(dir, g)?;
    for old in restore_dirs(dir) {
        fs::remove_dir_all(&old)?;
    }
    fs::remove_file(marker)?;
    persist::sync_dir(dir)?;
    Ok(Rollback {
        generation: g,
        transactions: 0,
        checkpoints: 0,
    })
}

/// Removes every checkpoint and log of `dir` but those of generation `g`, and the timeline:
/// the dropped writes' logs never mix with those of the store from here on in an archive or
/// on a follower.
fn remove_other_generations(dir: &Path, g: u64) -> Result<(), StoreError> {
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let n = name.strip_prefix("checkpoint-").or_else(|| {
            name.strip_prefix("wal-")
                .and_then(|n| n.strip_suffix(".log"))
        });
        if let Some(n) = n.and_then(|n| n.parse::<u64>().ok())
            && n != g
        {
            if entry.file_type()?.is_dir() {
                let stale = dir.join(format!("{STALE}{name}"));
                fs::rename(entry.path(), &stale)?;
                fs::remove_dir_all(&stale)?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    for file in [persist::TIMELINE_FILE, persist::RETIRED_FILE] {
        let _ = fs::remove_file(dir.join(file));
    }
    Ok(())
}

/// Removes the restore point of the store in `dir`; whether it had one.
pub(crate) fn finish(dir: &Path) -> Result<bool, StoreError> {
    check_no_rollback(dir)?;
    let dirs = restore_dirs(dir);
    for d in &dirs {
        fs::remove_dir_all(d)?;
    }
    persist::sync_dir(dir)?;
    Ok(!dirs.is_empty())
}
