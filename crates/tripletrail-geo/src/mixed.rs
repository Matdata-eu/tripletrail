//! Geometries in two coordinate systems that a function refused (#1763). The PostGIS-style
//! `st:` functions give no value for them, as PostGIS stops with an error: a FILTER then drops
//! the row, and the answer looks as if nothing was near. A query run in [`noting_mixed_crs`]
//! can say so.

use crate::Crs;
use crate::sync::LockUnpoisoned;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

/// What was refused while a query ran: the first two coordinate systems.
#[derive(Debug, Default)]
pub struct MixedCrs(Mutex<Option<(Crs, Crs)>>);

impl MixedCrs {
    /// Notes geometries in `a` and `b` that were not compared.
    pub fn note(&self, a: &Crs, b: &Crs) {
        self.0
            .lock_unpoisoned()
            .get_or_insert_with(|| (a.clone(), b.clone()));
    }

    /// Whether anything was refused.
    pub fn any(&self) -> bool {
        self.0.lock_unpoisoned().is_some()
    }

    /// What to tell the user, on one line of ASCII; `None` when nothing was refused.
    pub fn warning(&self) -> Option<String> {
        let (a, b) = self.0.lock_unpoisoned().clone()?;
        Some(format!(
            "Geometries in two coordinate systems, {} and {}, were not compared: an st: function \
             (and a geof: one under --strict-crs) gives no value for them, so a FILTER leaves them out. Transform one with \
             st:ST_Transform, or use the geof: function, which transforms the second one.",
            name(&a),
            name(&b)
        ))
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

/// Notes that geometries in `a` and `b` are not compared, for the query on this thread.
pub(crate) fn refused(a: &Crs, b: &Crs) {
    NOTES.with(|n| {
        if let Some(notes) = &*n.borrow() {
            notes.note(a, b);
        }
    });
}
