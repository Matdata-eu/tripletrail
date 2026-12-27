//! How the built-in services evaluate the sub-selects inside them.

use crate::{Dataset, RowFilter, RowView, Snapshot, table_scope};
use oxigraph::sparql::{QueryDataset, QueryEvaluationError, QueryResults, SparqlEvaluator};
use spargebra::Query;
use std::sync::Arc;

/// What an engine makes of a sub-select before the evaluator sees it.
// Made once a sub-select: its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Planned {
    /// The query for the evaluator.
    Query(Query),
    /// Its whole answer.
    Answer(QueryResults<'static>),
}

/// An engine's planning of a query on a view, of which the caller sees what the rows leave,
/// read as the dataset (`None`: the default graph and the named graphs as they are).
type Plan = dyn Fn(
        Query,
        &Snapshot,
        Option<&Arc<RowFilter>>,
        Option<&QueryDataset>,
    ) -> Result<Planned, QueryEvaluationError>
    + Send
    + Sync;

/// Evaluates the sub-selects of the built-in services, planned as the engine plans a query of
/// its own. The default plans nothing: the evaluator gets each as it is written.
#[derive(Clone, Default)]
pub struct SubSelects(Option<Arc<Plan>>);

impl SubSelects {
    /// Sub-selects planned by `plan`, which is called inside a [`table_scope`]. Only those on
    /// the tripletrail store are.
    pub fn new(
        plan: impl Fn(
            Query,
            &Snapshot,
            Option<&Arc<RowFilter>>,
            Option<&QueryDataset>,
        ) -> Result<Planned, QueryEvaluationError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self(Some(Arc::new(plan)))
    }

    /// `query` on `store`: read as `dataset` when given, only what `rows` shows when given,
    /// and else on `view`, or on the store as it is now. `evaluator` answers what the planning
    /// leaves; it carries the calling query's cancellation token.
    pub fn evaluate(
        &self,
        store: &Dataset,
        evaluator: SparqlEvaluator,
        query: Query,
        dataset: Option<&QueryDataset>,
        rows: Option<&RowView>,
        view: Option<&Snapshot>,
    ) -> Result<QueryResults<'static>, QueryEvaluationError> {
        let prepare = |query| {
            let mut prepared = evaluator.for_query(query);
            if let Some(dataset) = dataset {
                *prepared.dataset_mut() = dataset.clone();
            }
            prepared
        };
        let (Some(plan), Dataset::TripleTrail(s)) = (&self.0, store) else {
            return match rows {
                Some(_) => store.execute_in(prepare(query), rows),
                None => store.execute_on(prepare(query), view.cloned()),
            };
        };
        table_scope(|| {
            // What is planned and what is evaluated read one view.
            let base = match (rows, view) {
                (Some(rows), _) => rows.base.clone(),
                (None, Some(view)) => view.clone(),
                (None, None) => s.snapshot(),
            }
            .with_pending_tables();
            match plan(query, &base, rows.map(|r| &r.rows), dataset)? {
                Planned::Answer(answer) => Ok(answer),
                Planned::Query(query) => match rows {
                    Some(r) => store.execute_with_rows(prepare(query), Arc::clone(&r.rows), base),
                    None => store.execute_on(prepare(query), Some(base)),
                },
            }
        })
    }
}
