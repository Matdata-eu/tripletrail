//! What a query's user should know of its coordinate systems (#2032), as a Python warning: the
//! text that the server sends as `TripleTrail-Warning`.

use pyo3::exceptions::PyUserWarning;
use pyo3::prelude::*;
use std::ffi::CString;
use std::sync::Arc;
use tripletrail::geo::{MixedCrs, noting_mixed_crs};

/// The notes of one query, which go on while its results are read.
#[derive(Default)]
pub struct Notes {
    crs: Arc<MixedCrs>,
    told: bool,
}

impl Notes {
    /// Runs a part of the query, on this thread.
    pub fn during<R>(&self, f: impl FnOnce() -> R) -> R {
        noting_mixed_crs(Some(Arc::clone(&self.crs)), f)
    }

    /// Gives the warning, once for the query. An error when Python's filters make it one.
    pub fn tell(&mut self, py: Python<'_>) -> PyResult<()> {
        if self.told || !self.crs.any() {
            return Ok(());
        }
        self.told = true;
        let Some(text) = self.crs.warning().and_then(|w| CString::new(w).ok()) else {
            return Ok(());
        };
        PyErr::warn(py, &py.get_type::<PyUserWarning>(), &text, 1)
    }
}
