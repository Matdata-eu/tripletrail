//! tripletrail (#11): an expression compiled once with the evaluator's own code, for the id
//! executor, which calls it once per distinct tuple of values.

use crate::CancellationToken;
use crate::dataset::{ExpressionTerm, QueryableDataset};
use crate::expression::{
    CustomFunctionRegistry, ExpressionEvaluatorContext, build_bound_evaluator,
    build_expression_evaluator, try_build_internal_expression_evaluator,
};
use oxiri::Iri;
use oxrdf::{Literal, NamedNode, Term, Variable};
use oxsdatatypes::DateTime;
use sparopt::algebra::GraphPattern;
use std::sync::{Arc, LazyLock};

struct Context<'a, 'v, D> {
    dataset: &'a D,
    variables: &'v [Variable],
    token: CancellationToken,
}

/// The bytes of the longest text a kernel computes: past it the kernel gives up, and the
/// evaluator, which knows the limits of the query, computes the rows.
const LONGEST_TEXT: usize = 1 << 20;

/// No custom functions: the caller only compiles built-ins.
static NO_FUNCTIONS: LazyLock<CustomFunctionRegistry> = LazyLock::new(Default::default);

impl<'a, D: QueryableDataset<'a>> ExpressionEvaluatorContext<'a> for Context<'a, '_, D> {
    type Term = D::InternalTerm;
    type Tuple = Vec<Option<D::InternalTerm>>;
    type Error = ();

    fn build_variable_lookup(
        &mut self,
        variable: &Variable,
    ) -> impl Fn(&Vec<Option<D::InternalTerm>>) -> Option<D::InternalTerm> + 'a {
        let i = self.variables.iter().position(|v| v == variable);
        move |tuple| tuple.get(i?)?.clone()
    }

    fn build_is_variable_bound(
        &mut self,
        variable: &Variable,
    ) -> impl Fn(&Vec<Option<D::InternalTerm>>) -> bool + 'a {
        let i = self.variables.iter().position(|v| v == variable);
        move |tuple| i.is_some_and(|i| tuple.get(i).is_some_and(Option::is_some))
    }

    fn build_exists(
        &mut self,
        _: &GraphPattern,
    ) -> Result<impl Fn(&Vec<Option<D::InternalTerm>>) -> bool + 'a, ()> {
        Err::<fn(&Vec<Option<D::InternalTerm>>) -> bool, _>(())
    }

    fn internalize_named_node(&mut self, term: &NamedNode) -> Result<D::InternalTerm, ()> {
        self.dataset
            .internalize_term(term.clone().into())
            .map_err(|_| ())
    }

    fn internalize_literal(&mut self, term: &Literal) -> Result<D::InternalTerm, ()> {
        self.dataset
            .internalize_term(term.clone().into())
            .map_err(|_| ())
    }

    fn build_internalize_expression_term(
        &mut self,
    ) -> impl Fn(ExpressionTerm) -> Option<D::InternalTerm> + 'a {
        let dataset = self.dataset;
        move |t| dataset.internalize_expression_term(t).ok()
    }

    fn build_externalize_expression_term(
        &mut self,
    ) -> impl Fn(D::InternalTerm) -> Option<ExpressionTerm> + 'a {
        let dataset = self.dataset;
        move |t| dataset.externalize_expression_term(t).ok()
    }

    fn build_externalize_written_term(
        &mut self,
    ) -> impl Fn(D::InternalTerm) -> Option<ExpressionTerm> + 'a {
        let dataset = self.dataset;
        move |t| dataset.externalize_written_term(t).ok()
    }

    fn now(&mut self) -> DateTime {
        crate::eval::local_now()
    }

    fn base_iri(&mut self) -> Option<Arc<Iri<String>>> {
        None
    }

    fn custom_functions(&mut self) -> &CustomFunctionRegistry {
        &NO_FUNCTIONS
    }

    fn cancellation_token(&mut self) -> Option<CancellationToken> {
        Some(self.token.clone())
    }
}

/// tripletrail (#11): `expression` compiled as the evaluator compiles it over `dataset`, as a
/// function of the values of `variables` (`None` unbound), to the term it gives (`None` an
/// error). `None` around it: a text is too long for a kernel ([`LONGEST_TEXT`]), so the evaluator
/// is to compute the rows, or `query` is cancelled. The caller leaves out what depends on more than the values: `NOW`, `RAND`, `UUID`,
/// `STRUUID`, `BNODE`, `EXISTS`, a relative `IRI` and custom functions (there are none here).
/// `None` if it does not compile.
pub fn expression_kernel<'a, D: QueryableDataset<'a>>(
    dataset: &'a D,
    expression: &spargebra::algebra::Expression,
    variables: &[Variable],
    query: Option<&CancellationToken>,
) -> Option<impl Fn(&Vec<Option<D::InternalTerm>>) -> Option<Option<Term>> + 'a> {
    let (eval, token) = build(dataset, expression, variables, query)?;
    Some(move |tuple: &Vec<Option<D::InternalTerm>>| {
        let value = eval(tuple);
        (!token.is_cancelled()).then(|| value.map(Term::from))
    })
}

/// tripletrail (#11): `expression` as the evaluator computes a `BIND` of it when it can give
/// back a term it holds (a variable, a constant, and `IF` or `COALESCE` of those): the
/// internal term itself, so a number keeps the text it was written with. `None` when the
/// evaluator computes it as a value instead ([`expression_kernel`]).
pub fn internal_kernel<'a, D: QueryableDataset<'a>>(
    dataset: &'a D,
    expression: &spargebra::algebra::Expression,
    variables: &[Variable],
    query: Option<&CancellationToken>,
) -> Option<impl Fn(&Vec<Option<D::InternalTerm>>) -> Option<Option<D::InternalTerm>> + 'a> {
    let expression = sparopt::algebra::Expression::from_sparql(expression);
    let token = CancellationToken::with_longest_value(LONGEST_TEXT, query);
    let mut context = Context {
        dataset,
        variables,
        token: token.clone(),
    };
    let eval = try_build_internal_expression_evaluator(&expression, &mut context).ok()??;
    Some(move |tuple: &Vec<Option<D::InternalTerm>>| {
        let value = eval(tuple);
        (!token.is_cancelled()).then_some(value)
    })
}

/// tripletrail (#11): `expression` as the evaluator computes a `BIND` of it when
/// [`internal_kernel`] can't ([`crate::expression::build_bound_evaluator`]: an `IF` or
/// `COALESCE` gives back the branch it picks as written), as the internal term the evaluator
/// stores. `Some(None)` an error or unbound, `None` as for [`expression_kernel`].
pub fn bound_kernel<'a, D: QueryableDataset<'a>>(
    dataset: &'a D,
    expression: &spargebra::algebra::Expression,
    variables: &[Variable],
    query: Option<&CancellationToken>,
) -> Option<impl Fn(&Vec<Option<D::InternalTerm>>) -> Option<Option<D::InternalTerm>> + 'a> {
    let expression = sparopt::algebra::Expression::from_sparql(expression);
    let token = CancellationToken::with_longest_value(LONGEST_TEXT, query);
    let mut context = Context {
        dataset,
        variables,
        token: token.clone(),
    };
    let eval = build_bound_evaluator(&expression, &mut context).ok()?;
    Some(move |tuple: &Vec<Option<D::InternalTerm>>| {
        let value = eval(tuple);
        (!token.is_cancelled())
            .then(|| value.and_then(|v| dataset.internalize_expression_term(v).ok()))
    })
}

/// tripletrail (#11): the effective boolean value of `expression` ([`expression_kernel`]), as
/// a `FILTER` reads it (`Some(None)` an error, `None` as for that). A variable is read as the evaluator reads it, from
/// its term.
pub fn condition_kernel<'a, D: QueryableDataset<'a>>(
    dataset: &'a D,
    expression: &spargebra::algebra::Expression,
    variables: &[Variable],
    query: Option<&CancellationToken>,
) -> Option<Box<dyn Fn(&Vec<Option<D::InternalTerm>>) -> Option<Option<bool>> + 'a>> {
    if let spargebra::algebra::Expression::Variable(v) = expression {
        let i = variables.iter().position(|x| x == v);
        return Some(Box::new(move |tuple: &Vec<Option<D::InternalTerm>>| {
            Some(i.and_then(|i| {
                let t = tuple.get(i)?.clone()?;
                crate::dataset::boolean_value_of_term(dataset, t).ok()?
            }))
        }));
    }
    let (eval, token) = build(dataset, expression, variables, query)?;
    Some(Box::new(move |tuple: &Vec<Option<D::InternalTerm>>| {
        let value = eval(tuple);
        (!token.is_cancelled()).then(|| value?.effective_boolean_value())
    }))
}

fn build<'a, D: QueryableDataset<'a>>(
    dataset: &'a D,
    expression: &spargebra::algebra::Expression,
    variables: &[Variable],
    query: Option<&CancellationToken>,
) -> Option<(
    crate::expression::ExpressionEvaluator<'a, Vec<Option<D::InternalTerm>>, ExpressionTerm>,
    CancellationToken,
)> {
    let expression = sparopt::algebra::Expression::from_sparql(expression);
    let token = CancellationToken::with_longest_value(LONGEST_TEXT, query);
    let mut context = Context {
        dataset,
        variables,
        token: token.clone(),
    };
    let eval = build_expression_evaluator(&expression, &mut context).ok()?;
    Some((eval, token))
}
