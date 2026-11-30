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
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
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
    let plan = info_with(dir, steps, target)?;
    drop(lock);
    if plan.up_to_date() {
        return Ok(plan);
    }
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
            let store = Store::open(dir)?;
            store.rewrite_checkpoint()?;
        }
        persist::remove_stale_now(dir, persist::current_generation(dir)?);
        progress(&format!(
            "  done in {:.1} s",
            started.elapsed().as_secs_f64()
        ));
    }
    for from in format..target {
        let step = steps
            .iter()
            .find(|s| s.from == from)
            .expect("checked by info_with");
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
    info_with(dir, steps, target)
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
            self.rewrite_checkpoint()?;
            progress(&format!(
                "  done in {:.1} s",
                started.elapsed().as_secs_f64()
            ));
        }
        self.upgrade_info()?.ok_or_else(not_open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxigraph::model::{GraphNameRef, NamedNodeRef, QuadRef};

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
