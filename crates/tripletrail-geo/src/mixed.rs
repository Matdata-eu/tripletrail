//! Geometries in two coordinate systems that a function refused (#1763). The PostGIS-style
//! `st:` functions give no value for them, as PostGIS stops with an error: a FILTER then drops
//! the row, and the answer looks as if nothing was near. A query run in [`noting_mixed_crs`]
//! can say so. The same goes for a nearest edge measured in degrees, and for a time without a
//! timezone compared with one that has it.

use crate::Crs;
use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

/// What a query's user should know of its coordinate systems, and of the query's text (#1997). Read without a lock once it is
/// known, as a join of two systems refuses every pair (#1928).
#[derive(Debug, Default)]
pub struct MixedCrs {
    /// The first two systems of geometries that were not compared.
    refused: OnceLock<(Crs, Crs)>,
    /// The system in degrees in which `pgr_findCloseEdges` measured.
    degrees: OnceLock<Crs>,
    /// Whether a time with a timezone met one without, and they were not compared.
    times: OnceLock<()>,
    /// What the text of the query already shows.
    query: OnceLock<String>,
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

    /// Notes a comparison of two times of which only one has a timezone (#2241).
    pub fn note_times(&self) {
        self.times.get_or_init(|| ());
    }

    /// Notes what the query's text shows, on one line of ASCII.
    pub fn note_query(&self, text: String) {
        self.query.get_or_init(|| text);
    }

    /// Whether there is anything to tell.
    pub fn any(&self) -> bool {
        self.query.get().is_some() || self.from_rows()
    }

    /// Whether anything was noted while rows were evaluated: a kept answer would lose that,
    /// while each run finds what the query's text shows again.
    pub fn from_rows(&self) -> bool {
        self.refused.get().is_some() || self.degrees.get().is_some() || self.times.get().is_some()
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
        let notes: Vec<String> = [self.query.get().cloned(), refused, degrees, times]
            .into_iter()
            .flatten()
            .collect();
        (!notes.is_empty()).then(|| notes.join(" "))
    }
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

/// Notes a time without a timezone that is not compared with one that has it, for the query on
/// this thread (#2241).
pub fn undecided_times() {
    NOTES.with(|n| {
        if let Some(notes) = &*n.borrow() {
            notes.note_times();
        }
    });
}

/// Notes that geometries in `a` and `b` are not compared, for the query on this thread.
pub(crate) fn refused(a: &Crs, b: &Crs) {
    NOTES.with(|n| {
        if let Some(notes) = &*n.borrow() {
            notes.note(a, b);
        }
    });
}
