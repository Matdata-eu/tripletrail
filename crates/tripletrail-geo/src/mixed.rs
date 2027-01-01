//! Geometries in two coordinate systems that a function refused (#1763). The PostGIS-style
//! `st:` functions give no value for them, as PostGIS stops with an error: a FILTER then drops
//! the row, and the answer looks as if nothing was near. A query run in [`noting_mixed_crs`]
//! can say so. The same goes for a nearest edge measured in degrees, for a time without a
//! timezone compared with one that has it, and for compatibility rules that no edge has a value
//! for.

use crate::Crs;
use crate::sync::LockUnpoisoned;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock};

/// Why a service call had no rows, in the words of a hint (#2235).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyCall {
    pub kind: &'static str,
    /// What of the call it is about: a vertex, or two.
    pub about: String,
    pub message: String,
    /// A few values that would have rows.
    pub examples: Vec<String>,
}

/// How many reasons are kept: a query may call a service once per row.
const EMPTY_CALLS: usize = 5;

/// What a query's user should know of its coordinate systems, of the query's text (#1997) and of
/// the compatibility rules (#2029) and its date patterns (#2267). Read without a lock once it is
/// known, as a join of two systems refuses every pair (#1928).
#[derive(Debug, Default)]
pub struct MixedCrs {
    /// The first two systems of geometries that were not compared.
    refused: OnceLock<(Crs, Crs)>,
    /// The first two systems of geometries that a function of many rows got.
    grouped: OnceLock<(Crs, Crs)>,
    /// A system in which nothing can be measured in metres.
    unmeasured: OnceLock<Crs>,
    /// The two systems of a transform that copied heights.
    heights: OnceLock<(Crs, Crs)>,
    /// The system in degrees in which `pgr_findCloseEdges` measured.
    degrees: OnceLock<Crs>,
    /// That no edge of a network has a value for the compatibility rules (#2029).
    unused_rules: OnceLock<String>,
    /// Whether a time with a timezone met one without, and they were not compared.
    times: OnceLock<()>,
    /// The first letter of a date pattern that has no meaning, as a sentence.
    pattern: OnceLock<String>,
    /// The first call to another server that was not made, as a sentence (#2656).
    blocked: OnceLock<String>,
    /// Why its service calls had no rows; `None` when nobody asks.
    empty_calls: Option<Mutex<Vec<EmptyCall>>>,
    /// What the text of the query already shows, each once.
    query: Mutex<Vec<String>>,
}

impl MixedCrs {
    /// Notes geometries in `a` and `b` that were not compared.
    pub fn note(&self, a: &Crs, b: &Crs) {
        self.refused.get_or_init(|| (a.clone(), b.clone()));
    }

    /// Notes that the closest edges were looked for in `crs`, whose unit is the degree.
    pub fn note_degrees(&self, crs: &Crs) {
        self.degrees.get_or_init(|| crs.clone());
    }

    /// Notes that compatibility rules had nothing to compare: `text` says which, for the user.
    pub fn note_unused_rules(&self, text: &str) {
        self.unused_rules.get_or_init(|| one_line(text));
    }

    /// Notes that also ask each service call without rows why (#2235).
    pub fn asking_why_empty() -> Self {
        Self {
            empty_calls: Some(Mutex::default()),
            ..Self::default()
        }
    }

    /// Whether a service call without rows should say why.
    pub fn asks_why_empty(&self) -> bool {
        self.empty_calls.is_some()
    }

    /// Notes why a service call had no rows, the first few reasons and each once.
    pub fn note_empty_call(&self, call: EmptyCall) {
        if let Some(calls) = &self.empty_calls {
            let mut calls = calls.lock_unpoisoned();
            if calls.len() < EMPTY_CALLS && !calls.contains(&call) {
                calls.push(call);
            }
        }
    }

    /// Why the query's service calls had no rows.
    pub fn empty_calls(&self) -> Vec<EmptyCall> {
        let calls = self.empty_calls.as_ref();
        calls.map_or_else(Vec::new, |c| c.lock_unpoisoned().clone())
    }

    /// Notes what the query's text shows, on one line of ASCII.
    pub fn note_query(&self, text: String) {
        let mut query = self.query.lock_unpoisoned();
        if !query.contains(&text) {
            query.push(text);
        }
    }

    /// Whether there is anything to tell.
    pub fn any(&self) -> bool {
        !self.query.lock_unpoisoned().is_empty() || self.from_rows()
    }

    /// Whether anything was noted while rows were evaluated: a kept answer would lose that,
    /// while each run finds what the query's text shows again.
    pub fn from_rows(&self) -> bool {
        self.refused.get().is_some()
            || self.degrees.get().is_some()
            || self.grouped.get().is_some()
            || self.unmeasured.get().is_some()
            || self.heights.get().is_some()
            || self.unused_rules.get().is_some()
            || self.times.get().is_some()
            || self.pattern.get().is_some()
            || self.blocked.get().is_some()
            || !self.empty_calls().is_empty()
    }

    /// What to tell the user, on one line of ASCII; `None` when there is nothing.
    pub fn warning(&self) -> Option<String> {
        let degrees = self.degrees.get().map(|crs| {
            format!(
                "pgr_findCloseEdges measured in degrees, as the geometries are in {}: a degree of \
                 longitude is shorter than one of latitude, so the edge it gives may not be the \
                 closest on the ground. Transform the points and the edges with st:ST_Transform \
                 to a coordinate system in metres, and give pgr:tolerance in metres.",
                name(crs)
            )
        });
        let refused = self.refused.get().map(|(a, b)| format!(
            "Geometries in two coordinate systems, {} and {}, were not compared: an st: function \
             (and a geof: one under --strict-crs) gives no value for them, so a FILTER leaves them out. Transform one with \
             st:ST_Transform, or use the geof: function, which transforms the second one.",
            name(a),
            name(b)
        ));
        let times = self.times.get().map(|()| {
            "A date or time without a timezone was compared with one that has a timezone, less \
             than 14 hours apart: that has no value, so a FILTER leaves the row out. Give the \
             first one its timezone, for example with ADJUST(?t, \"PT0S\"^^xsd:dayTimeDuration) \
             for UTC."
                .to_owned()
        });
        let grouped = self.grouped.get().map(|(a, b)| {
            format!(
                "An aggregate or cluster function got geometries in two coordinate systems, {} and \
                 {}, and gives no value for them. Transform them to one system first, with \
                 st:ST_Transform or geof:transform.",
                name(a),
                name(b)
            )
        });
        let unmeasured = self.unmeasured.get().map(|crs| {
            format!(
                "Nothing was measured in metres for geometries in {}: TripleTrail does not know \
                 this coordinate system or its unit.",
                name(crs)
            )
        });
        let heights = self.heights.get().map(|(a, b)| {
            format!(
                "The heights were copied, not converted, from {} to {}, which measure them from \
                 different surfaces: they can be tens of metres off. Only X and Y are transformed.",
                name(a),
                name(b)
            )
        });
        let mut notes = self.query.lock_unpoisoned().clone();
        let from_rows = [
            refused,
            grouped,
            unmeasured,
            heights,
            degrees,
            times,
            self.pattern.get().cloned(),
            self.blocked.get().cloned(),
            self.unused_rules.get().cloned(),
        ];
        notes.extend(from_rows.into_iter().flatten());
        (!notes.is_empty()).then(|| notes.join(" "))
    }
}

/// `text` without the characters a header can't hold.
fn one_line(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect()
}

/// `EPSG:31370`, `CRS84`, or the IRI without the characters a header can't hold.
fn name(crs: &Crs) -> String {
    let iri = crs.iri();
    if let Some(code) = iri.strip_prefix("http://www.opengis.net/def/crs/EPSG/0/") {
        return format!("EPSG:{code}");
    }
    if matches!(crs, Crs::Crs84) {
        return "CRS84".to_owned();
    }
    iri.chars()
        .filter(char::is_ascii_graphic)
        .take(200)
        .collect()
}

thread_local! {
    static NOTES: RefCell<Option<Arc<MixedCrs>>> = const { RefCell::new(None) };
}

/// Runs `f` with what its functions refuse on this thread noted in `notes`; then puts back
/// what was there before. A query that spreads its work over helper threads gives them its
/// notes ([`mixed_crs_notes`]) with this.
pub fn noting_mixed_crs<R>(notes: Option<Arc<MixedCrs>>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<MixedCrs>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NOTES.with(|n| *n.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(NOTES.with(|n| n.replace(notes)));
    f()
}

/// Where the query running on this thread notes what it refuses; `None` when nobody asks.
pub fn mixed_crs_notes() -> Option<Arc<MixedCrs>> {
    NOTES.with(|n| n.borrow().clone())
}

fn note(f: impl FnOnce(&MixedCrs)) {
    NOTES.with(|n| {
        if let Some(notes) = &*n.borrow() {
            f(notes);
        }
    });
}

/// Notes that geometries in `a` and `b` are not compared, for the query on this thread.
pub(crate) fn refused(a: &Crs, b: &Crs) {
    note(|notes| notes.note(a, b));
}

/// Notes a time without a timezone that is not compared with one that has it, for the query on
/// this thread (#2241).
pub fn undecided_times() {
    note(|notes| {
        notes.times.get_or_init(|| ());
    });
}

/// Notes that `function` gives no value for a date pattern with `letter`, as it knows only
/// `letters`, for the query on this thread (#2267).
pub fn unknown_pattern_letter(function: &str, letter: char, letters: &str) {
    note(|notes| {
        notes.pattern.get_or_init(|| {
            one_line(&format!(
                "{function} gives no value for a pattern with the letter {letter}: it knows \
                 {letters}. Put text that is not part of the date between single quotes."
            ))
        });
    });
}

/// Notes that a `SERVICE` of the query on this thread was not called: `message` says why.
pub fn blocked_call(message: &str) {
    note(|notes| {
        notes.blocked.get_or_init(|| one_line(message));
    });
}

/// Notes that an aggregate or a cluster function got rows in `a` and `b` (#2249).
pub(crate) fn grouped(a: &Crs, b: &Crs) {
    note(|notes| {
        notes.grouped.get_or_init(|| (a.clone(), b.clone()));
    });
}

/// Notes that a measure in metres has no value in `crs` (#2248).
pub(crate) fn unmeasured(crs: &Crs) {
    note(|notes| {
        notes.unmeasured.get_or_init(|| crs.clone());
    });
}

/// Notes that a transform from `a` to `b` copied the heights (#2282).
pub(crate) fn heights_copied(a: &Crs, b: &Crs) {
    note(|notes| {
        notes.heights.get_or_init(|| (a.clone(), b.clone()));
    });
}
