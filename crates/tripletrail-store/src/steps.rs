//! Where a bulk load spends its time (#730): the wall time of each of its steps, the busy
//! time of the parts that run side by side within a step, and the process's peak memory at
//! the end of each. [`crate::Store::load_steps`] gives those of the last load.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One step of a bulk load, or one part of a step (see [`LoadStep::part`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadStep {
    /// The step (`read`, `sort`, `write`, `entail`), or `step/part` for a part of one, such
    /// as `read/parse` or `write/dict-0.bin`.
    pub name: String,
    /// Wall time of a step; for a part, the time a thread was busy with it. Parts of one step
    /// run side by side, so their times add up to more than the step's.
    pub seconds: f64,
    /// The process's peak resident memory so far, in bytes, read as the step or part ended
    /// (`VmHWM` on Linux; `None` elsewhere). A step that raised the peak shows a larger value
    /// than the step before it.
    pub peak_rss: Option<u64>,
}

impl LoadStep {
    /// Whether this is a part of a step (its name has a `/`) rather than a step.
    pub fn part(&self) -> bool {
        self.name.contains('/')
    }
}

impl std::fmt::Display for LoadStep {
    /// `read: 12.3 s, peak RSS 1.2 GB`, or `  read/parse: 10.1 s busy` for a part.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.part() {
            write!(f, "  {}: {:.1} s busy", self.name, self.seconds)?;
        } else {
            write!(f, "{}: {:.1} s", self.name, self.seconds)?;
        }
        if let Some(b) = self.peak_rss {
            write!(f, ", peak RSS {:.1} GB", b as f64 / 1e9)?;
        }
        Ok(())
    }
}

/// The steps of the load under way, in the order they ended.
#[derive(Default)]
pub(crate) struct Steps(Mutex<Vec<LoadStep>>);

impl Steps {
    pub(crate) fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Records a step or part that took `time`.
    pub(crate) fn record(&self, name: impl Into<String>, time: Duration) {
        let step = LoadStep {
            name: name.into(),
            seconds: time.as_secs_f64(),
            peak_rss: peak_rss(),
        };
        self.0.lock().unwrap_or_else(|e| e.into_inner()).push(step);
    }

    /// Records a step that started at `started`.
    pub(crate) fn since(&self, name: impl Into<String>, started: Instant) {
        self.record(name, started.elapsed());
    }

    /// The steps in the order they ended, each followed by its parts.
    pub(crate) fn all(&self) -> Vec<LoadStep> {
        let recorded = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let step_of = |s: &LoadStep| s.name.split('/').next().unwrap_or_default().to_owned();
        let mut out = Vec::with_capacity(recorded.len());
        for step in recorded.iter().filter(|s| !s.part()) {
            out.push(step.clone());
            out.extend(
                recorded
                    .iter()
                    .filter(|p| p.part() && step_of(p) == step.name)
                    .cloned(),
            );
        }
        // Parts of a step that did not end (a load that failed in it).
        let ended: Vec<String> = out
            .iter()
            .filter(|s| !s.part())
            .map(|s| s.name.clone())
            .collect();
        out.extend(
            recorded
                .into_iter()
                .filter(|p| p.part() && !ended.contains(&step_of(p))),
        );
        out
    }
}

/// Busy time added up over the batches of a step, for a part that runs many times.
#[derive(Default, Clone, Copy)]
pub(crate) struct Busy(pub(crate) Duration);

impl Busy {
    /// Runs `f`, adding its time.
    #[inline]
    pub(crate) fn time<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let started = Instant::now();
        let r = f();
        self.0 += started.elapsed();
        r
    }
}

/// The process's peak resident memory in bytes (`VmHWM` of `/proc/self/status`), on Linux.
pub(crate) fn peak_rss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: u64 = line
        .trim_start_matches("VmHWM:")
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_and_a_part_read_as_a_line_each() {
        let step = LoadStep {
            name: "read".into(),
            seconds: 12.34,
            peak_rss: Some(1_200_000_000),
        };
        assert_eq!(step.to_string(), "read: 12.3 s, peak RSS 1.2 GB");
        let part = LoadStep {
            name: "read/parse".into(),
            seconds: 10.06,
            peak_rss: None,
        };
        assert!(part.part());
        assert_eq!(part.to_string(), "  read/parse: 10.1 s busy");
    }

    #[test]
    fn each_step_is_followed_by_its_parts() {
        let steps = Steps::default();
        let ms = Duration::from_millis;
        steps.record("read/look up", ms(1));
        steps.record("read", ms(3));
        steps.record("read/parse", ms(2));
        steps.record("sort/posg", ms(1));
        steps.record("sort", ms(2));
        steps.record("write/spog.seg", ms(1));
        let names: Vec<String> = steps.all().into_iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "read",
                "read/look up",
                "read/parse",
                "sort",
                "sort/posg",
                "write/spog.seg"
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_peak_memory_is_read_on_linux() {
        assert!(peak_rss().is_some_and(|b| b > 0));
    }
}
