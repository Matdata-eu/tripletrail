//! The write grant of the request a thread answers (DR 0020): the graphs its caller may add
//! to and remove from. Every route checks a write against the caller's grants before it runs;
//! the store checks again at commit, so a write path that forgets its own check still
//! cannot write past them. A commit refused here applies nothing.
//!
//! A grant names one store (by [`crate::Store::store_id`]): scratch stores, overlays and
//! other datasets written while the request runs are not limited by it, and a request that
//! uses two datasets keeps a grant for each. Grants are kept per thread, from [`set`] until
//! [`clear`], so a commit on another thread is not checked.
//!
//! The changes the store makes itself to keep an entailment ([`crate::Store::kept_entailment`])
//! are not checked; a write the caller makes to the entailment graph is, as any other.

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
    /// A refused commit is a bug of the route that let it through, which debug builds assert
    /// (outside the store's own tests); tests of the check itself turn this off.
    pub strict: bool,
}

thread_local! {
    static GRANTS: RefCell<Vec<Arc<WriteGrant>>> = const { RefCell::new(Vec::new()) };
}

/// Limits the commits of this thread to its store to `grant`, until [`clear`], in place of
/// an earlier grant for that store. A grant with no limits is no grant.
pub fn set(grant: WriteGrant) {
    GRANTS.with(|g| {
        let mut grants = g.borrow_mut();
        grants.retain(|old| old.store != grant.store);
        if grant.insert.is_some() || grant.remove.is_some() {
            grants.push(Arc::new(grant));
        }
    });
}

/// Ends the grants of this thread: at the end of each request.
pub fn clear() {
    GRANTS.with(|g| g.borrow_mut().clear());
}

/// The grant of this thread for the store `store`.
pub(crate) fn active(store: u64) -> Option<Arc<WriteGrant>> {
    GRANTS.with(|g| g.borrow().iter().find(|g| g.store == store).cloned())
}
