//! The violations a change adds: what a write would break, without validating the whole data
//! graph (#1659, step 2 of #1078).

use crate::ShaclError;
use crate::affected::Foci;
use crate::graph::Triple3;
use crate::report::ValidationResult;
use crate::shapes::{ShapeId, Shapes};
use crate::validate::Validator;
use crate::vocab::sh;
use oxigraph::model::Term;
use rustc_hash::FxHashSet;

/// How many focus nodes are judged between two looks at the time limit, and share one query
/// per SHACL-SPARQL constraint.
const BATCH: usize = 4096;

/// One violation a change adds.
#[derive(Debug)]
pub struct Added<'a> {
    /// The focus node that was judged. That of `result` is another one for a property shape of
    /// a property shape: the value node.
    pub judged: Term,
    pub result: ValidationResult<'a>,
}

/// The violations a change adds, as [`Shapes::added_violations`] finds them.
#[derive(Debug, Default)]
pub struct AddedViolations<'a> {
    /// The first of them, up to the limit asked for.
    pub results: Vec<Added<'a>>,
    /// How many there are.
    pub count: usize,
}

impl Shapes {
    /// The results of severity `sh:Violation` that a change adds: those a focus node has in
    /// `after` and had not in `before`, told apart by their
    /// [finding keys](ValidationResult::key). Both
    /// validate these shapes, on the data graph without and with the change, and `changed` are
    /// the triples it added or removed, as for [`Shapes::affected`]. Only the focus nodes the
    /// change affects are judged, and the graph before it only for those that fail after it.
    ///
    /// A key has no count: one more value where there were too many already adds nothing.
    /// Fails when a SHACL-SPARQL query does, and with [`ShaclError::Cancelled`] once
    /// `cancelled` says so.
    pub fn added_violations<'a, 't>(
        &'a self,
        before: &Validator<'a>,
        after: &Validator<'a>,
        changed: impl IntoIterator<Item = &'t Triple3>,
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<AddedViolations<'a>, ShaclError> {
        let mut out = AddedViolations::default();
        // A violation found through two shapes with targets is one.
        let mut found: FxHashSet<u128> = FxHashSet::default();
        for (shape, foci) in self.affected(before.data(), after.data(), changed) {
            let few = foci != Foci::All;
            before.judge_few(few);
            after.judge_few(few);
            let foci: Vec<Term> = match foci {
                Foci::All => after.focus_nodes(shape),
                Foci::Nodes(nodes) => {
                    let mut nodes: Vec<Term> = nodes
                        .into_iter()
                        .filter(|n| after.is_focus_node(n, shape))
                        .collect();
                    nodes.sort_by_cached_key(Term::to_string);
                    nodes
                }
            };
            for foci in foci.chunks(BATCH) {
                if cancelled() {
                    return Err(ShaclError::Cancelled);
                }
                let mut new = violations(after, foci, shape);
                // Those the same shape gave before first: nearly all there are in data with old
                // errors. Then those another shape gave, for a node that became a target of
                // this one.
                let others = before.targeted().iter().filter(|&&s| s != shape);
                for &earlier in std::iter::once(&shape).chain(others) {
                    if new.is_empty() {
                        break;
                    }
                    let mut failing: Vec<Term> =
                        new.iter().map(|v| v.added.judged.clone()).collect();
                    failing.dedup();
                    failing.retain(|f| before.is_focus_node(f, earlier));
                    let known: FxHashSet<(Term, u128)> = violations(before, &failing, earlier)
                        .into_iter()
                        .map(|v| (v.added.judged, v.key))
                        .collect();
                    new.retain(|v| !known.contains(&(v.added.judged.clone(), v.key)));
                }
                for Violation { key, added } in new {
                    if found.insert(key) {
                        out.count += 1;
                        if out.results.len() < limit {
                            out.results.push(added);
                        }
                    }
                }
            }
        }
        match after.take_error().or_else(|| before.take_error()) {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }
}

/// A result of severity `sh:Violation`, with its [finding key](ValidationResult::key).
struct Violation<'a> {
    key: u128,
    added: Added<'a>,
}

/// The results of severity `sh:Violation` of `foci` for `shape`.
fn violations<'a>(v: &Validator<'a>, foci: &[Term], shape: ShapeId) -> Vec<Violation<'a>> {
    let mut out = Vec::new();
    v.prefetch_for(shape, foci);
    for focus in foci {
        v.report_focus(focus, shape, &mut |result| {
            if result.severity.as_ref() == sh::VIOLATION.into() {
                out.push(Violation {
                    key: result.key(),
                    added: Added {
                        judged: focus.clone(),
                        result,
                    },
                });
            }
        });
    }
    out
}
