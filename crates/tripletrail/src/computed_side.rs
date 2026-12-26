//! The side of a spatial join whose geometry a function computes from its rows (#2438), such as
//! the `?m` of `BIND(st:ST_Centroid(?g) AS ?m) FILTER(geof:sfWithin(?m, ?parcel))`, on term ids:
//! only the boxes of the computed geometries are kept, and the join computes a geometry again
//! when it tests it. However many there are, they take no more memory than stored ones.

use std::sync::Arc;

use oxigraph::model::Term;
use oxigraph::sparql::Variable;
use spargebra::algebra::{Expression, Function, GraphPattern};
use tripletrail_geo::cancel;
use tripletrail_spatial::{IdSide, SideGeometry};
use tripletrail_store::{IdRows, Snapshot, TermId};

/// The geometries computed at a time on one core.
const PART: usize = 256;

/// A side as [`tripletrail_spatial::SpatialContext::side_ids_each`] is asked for it: `BIND(call
/// AS ?var)` over a pattern, maybe under tests.
pub(crate) struct Computed<'p> {
    /// The pattern the call reads, under those of the tests that do not read its value: the
    /// query's FILTER still has the others.
    pub(crate) pattern: GraphPattern,
    pub(crate) call: &'p Expression,
    /// A variable the call reads.
    pub(crate) reads: Variable,
}

impl<'p> Computed<'p> {
    /// `pattern` as one, when a `BIND` of `var` is its outermost part.
    pub(crate) fn of(pattern: &'p GraphPattern, var: &Variable) -> Option<Self> {
        let (tests, extend) = match pattern {
            GraphPattern::Filter { expr, inner } => (Some(expr), &**inner),
            p => (None, p),
        };
        let GraphPattern::Extend {
            inner,
            variable,
            expression,
        } = extend
        else {
            return None;
        };
        if variable != var {
            return None;
        }
        let mut read = Vec::new();
        variables(expression, &mut read);
        let mut conjuncts = Vec::new();
        if let Some(tests) = tests {
            crate::split_conjuncts(tests, &mut conjuncts);
        }
        let own = conjuncts.into_iter().filter(|c| {
            let mut read = std::collections::HashSet::new();
            tripletrail_spatial::expression_variables(c, &mut read) && !read.contains(var)
        });
        let own = own
            .cloned()
            .reduce(|a, b| Expression::And(Box::new(a), Box::new(b)));
        Some(Self {
            pattern: match own {
                Some(expr) => GraphPattern::Filter {
                    expr,
                    inner: inner.clone(),
                },
                None => (**inner).clone(),
            },
            call: expression,
            reads: read.into_iter().next()?,
        })
    }
}

/// The variables of a call of geometry functions.
fn variables(call: &Expression, out: &mut Vec<Variable>) {
    match call {
        Expression::Variable(v) => out.push(v.clone()),
        Expression::FunctionCall(_, args) => args.iter().for_each(|a| variables(a, out)),
        _ => {}
    }
}

/// A call of geometry functions, reading the columns of a row.
enum Value {
    Column(usize),
    Constant(Term),
    Call(tripletrail_geo::Func, Vec<Value>),
}

impl Value {
    fn new(e: &Expression, columns: &[Variable]) -> Option<Self> {
        Some(match e {
            Expression::Variable(v) => Self::Column(columns.iter().position(|c| c == v)?),
            Expression::NamedNode(n) => Self::Constant(n.clone().into()),
            Expression::Literal(l) => Self::Constant(l.clone().into()),
            Expression::FunctionCall(Function::Custom(name), args) => Self::Call(
                tripletrail_geo::function(name.as_str())?,
                args.iter()
                    .map(|a| Self::new(a, columns))
                    .collect::<Option<_>>()?,
            ),
            _ => return None,
        })
    }

    /// Its value for a row, given by the terms of its columns; `None` for an error.
    fn of(&self, term: &dyn Fn(usize) -> Option<Term>) -> Option<Term> {
        match self {
            Self::Column(c) => term(*c),
            Self::Constant(t) => Some(t.clone()),
            Self::Call(f, args) => {
                let args: Option<Vec<Term>> = args.iter().map(|a| a.of(term)).collect();
                f(&args?)
            }
        }
    }
}

/// What the join reads the geometries of a side with.
struct Calls {
    value: Value,
    snapshot: Snapshot,
    stopped: Option<cancel::Check>,
    source: Option<Arc<tripletrail_geo::GeometrySource>>,
    /// The terms the call reads, `width` for each of its geometries.
    read: Vec<TermId>,
    width: usize,
}

impl Calls {
    fn value(&self, at: usize) -> Option<Term> {
        let row = &self.read[at * self.width..(at + 1) * self.width];
        let call = || {
            self.value
                .of(&|column| self.snapshot.term(*row.get(column)?).ok())
        };
        let call = || {
            let control = self.stopped.clone().map(cancel::Control::new);
            cancel::scope(control, call)
        };
        match &self.source {
            Some(source) => tripletrail_geo::with_geometry_source(&**source, call),
            None => call(),
        }
    }
}

/// The id the rows have the geometry `at` by: in this side alone, and never in a result.
fn id_of(at: usize) -> TermId {
    TermId(((at as u64) << 4) | tripletrail_store::Kind::Ephemeral as u64)
}

/// `side` with one more column, the geometry `call` gives for each row. `None` when it gives
/// something else than a WKT literal for one of them, or once `stopped`.
pub(crate) fn computed(
    side: IdSide,
    var: &Variable,
    call: &Expression,
    snapshot: Snapshot,
    source: Option<Arc<tripletrail_geo::GeometrySource>>,
    stopped: cancel::Check,
) -> Option<IdSide> {
    // The columns the call reads, and the rows by their values: each is computed once.
    let mut columns = Vec::new();
    variables(call, &mut columns);
    let mut seen = std::collections::HashSet::new();
    columns.retain(|v| seen.insert(v.clone()));
    let at: Vec<usize> = columns
        .iter()
        .map(|c| side.variables.iter().position(|v| v == c))
        .collect::<Option<_>>()?;
    let value = Value::new(call, &columns)?;
    let old = side.rows.width;
    let count = side.rows.len();
    let ids = &side.rows.ids;
    let key = |row: usize| at.iter().map(move |c| ids[row * old + c].0);
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_unstable_by(|&a, &b| key(a).cmp(key(b)));
    let (mut read, mut geometry_of) = (Vec::new(), vec![TermId(0); count]);
    let mut distinct = 0;
    for (i, &row) in order.iter().enumerate() {
        if i == 0 || !key(order[i - 1]).eq(key(row)) {
            read.extend(key(row).map(TermId));
            distinct += 1;
        }
        geometry_of[row] = id_of(distinct - 1);
    }
    drop(order);
    let calls = Arc::new(Calls {
        value,
        snapshot,
        stopped: Some(Arc::clone(&stopped)),
        source,
        read,
        width: columns.len(),
    });
    let geometries: Vec<Vec<SideGeometry>> =
        tripletrail_store::par::chunks_sized(distinct, PART, PART, |range| {
            let mut out = Vec::with_capacity(range.len());
            for at in range {
                if stopped() {
                    return None;
                }
                let Some(value) = calls.value(at) else {
                    continue;
                };
                match &value {
                    Term::Literal(l) if l.datatype().as_str() == tripletrail_geo::WKT_LITERAL => {}
                    _ => return None,
                }
                // An empty geometry meets nothing, as with a stored one.
                if let Some(geometry) = tripletrail_geo::parse_wkt_literal_uncached(&value)
                    && let Some(bbox) = tripletrail_spatial::box_of(&geometry)
                {
                    out.push(SideGeometry {
                        id: id_of(at),
                        crs: geometry.crs.clone(),
                        bbox,
                        frame: None,
                    });
                }
            }
            Some(out)
        })
        .into_iter()
        .collect::<Option<_>>()?;
    if stopped() {
        return None;
    }
    let mut ids = Vec::with_capacity(count * (old + 1));
    for (row, geometry) in side.rows.rows().zip(geometry_of) {
        ids.extend_from_slice(row);
        ids.push(geometry);
    }
    let mut variables = side.variables;
    variables.push(var.clone());
    let geometry = move |id: TermId| {
        let value = calls.value((id.0 >> 4) as usize)?;
        tripletrail_geo::parse_wkt_literal_uncached(&value)
    };
    let load: Arc<dyn Fn(TermId) -> Option<Arc<tripletrail_geo::Geom>> + Send + Sync> =
        Arc::new(geometry);
    Some(IdSide {
        variables,
        rows: IdRows {
            width: old + 1,
            ids,
        },
        geometry: old,
        geometries: geometries.into_iter().flatten().collect(),
        read: Arc::clone(&load),
        load,
    })
}
