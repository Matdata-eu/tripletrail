//! The write grant of the request a thread answers (DR 0020): the graphs its caller may add
//! to and remove from. Every route checks a write against the caller's grants before it runs;
//! the store checks again at commit, so a write path that forgets its own check still
//! cannot write past them. A commit refused here applies nothing.
//!
//! The grant names one store (by [`crate::Store::store_id`]): scratch stores, overlays and
//! other datasets written while the request runs are not limited by it. It is kept per
//! thread, from [`set`] until [`clear`], so a commit on another thread is not checked.

use std::cell::RefCell;
use std::sync::Arc;

use oxigraph::model::NamedNode;

/// Graphs, by name: the default graph and named graphs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphSet {
    pub default_graph: bool,
    pub named: Vec<NamedNode>,
}

/// What the caller of a request may change in one store. `None` is no limit.
#[derive(Clone, Debug)]
pub struct WriteGrant {
    /// [`crate::Store::store_id`] of the store it limits.
    pub store: u64,
    /// The graphs it may add quads to.
    pub insert: Option<GraphSet>,
    /// The graphs it may remove quads from.
    pub remove: Option<GraphSet>,
}

thread_local! {
    static GRANT: RefCell<Option<Arc<WriteGrant>>> = const { RefCell::new(None) };
}

/// Limits the commits of this thread to `grant`, until [`clear`]. A grant with no limits
/// is no grant.
pub fn set(grant: WriteGrant) {
    let grant = (grant.insert.is_some() || grant.remove.is_some()).then(|| Arc::new(grant));
    GRANT.with(|g| *g.borrow_mut() = grant);
}

/// Ends the grant of this thread: at the end of each request.
pub fn clear() {
    GRANT.with(|g| *g.borrow_mut() = None);
}

/// The grant of this thread for the store `store`.
pub(crate) fn active(store: u64) -> Option<Arc<WriteGrant>> {
    GRANT.with(|g| g.borrow().as_ref().filter(|g| g.store == store).cloned())
}
