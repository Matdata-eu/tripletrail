#[cfg(feature = "sparql-12")]
use crate::ExpressionTriple;
use crate::dataset::{ExpressionTerm, decimal_divide, decimal_multiply, is_big_integer};
use crate::eval::undecided_times;
use md5::{Digest, Md5};
use oxiri::Iri;
use oxrdf::vocab::{rdf, xsd};
#[cfg(feature = "sparql-12")]
use oxrdf::{BaseDirection, NamedOrBlankNode};
use oxrdf::{BlankNode, Literal, NamedNode, NamedNodeRef, Term, Variable};
#[cfg(feature = "sep-0002")]
use oxsdatatypes::{Date, DayTimeDuration, Duration, Time, TimezoneOffset, YearMonthDuration};
use oxsdatatypes::{DateTime, Decimal, Double, Float, Integer};
use rand::random;
use crate::pattern::{QueryPattern, compile_pattern};
use regex::Regex;
use sha1::Sha1;
use sha2::{Sha256, Sha384, Sha512};
use spargebra::algebra::Function;
use sparopt::algebra::{Expression, GraphPattern};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::rc::Rc;
use std::sync::Arc;
use thiserror::Error;

pub type CustomFunctionRegistry =
    HashMap<NamedNode, Arc<dyn (Fn(&[Term]) -> Option<Term>) + Send + Sync>>;


pub trait ExpressionEvaluatorContext<'a> {
    type Term: Clone + Eq + 'a;
    type Tuple: 'a;
    type Error;

    fn build_variable_lookup(
        &mut self,
        variable: &Variable,
    ) -> impl Fn(&Self::Tuple) -> Option<Self::Term> + 'a;
    fn build_is_variable_bound(
        &mut self,
        variable: &Variable,
    ) -> impl Fn(&Self::Tuple) -> bool + 'a;
    fn build_exists(
        &mut self,
        plan: &GraphPattern,
    ) -> Result<impl Fn(&Self::Tuple) -> bool + 'a, Self::Error>;
    fn internalize_named_node(&mut self, term: &NamedNode) -> Result<Self::Term, Self::Error>;
    fn internalize_literal(&mut self, term: &Literal) -> Result<Self::Term, Self::Error>;
    fn build_internalize_expression_term(
        &mut self,
    ) -> impl Fn(ExpressionTerm) -> Option<Self::Term> + 'a; // TODO: return result
    fn build_externalize_expression_term(
        &mut self,
    ) -> impl Fn(Self::Term) -> Option<ExpressionTerm> + 'a; // TODO: return result
    /// tripletrail: a term with its datatype and lexical form as stored, for `STR`, `LANG` and
    /// `DATATYPE` (see `ExpressionTerm::from_literal_as_written`).
    fn build_externalize_written_term(
        &mut self,
    ) -> impl Fn(Self::Term) -> Option<ExpressionTerm> + 'a;
    fn now(&mut self) -> DateTime;
    fn base_iri(&mut self) -> Option<Arc<Iri<String>>>;
    fn custom_functions(&mut self) -> &CustomFunctionRegistry;

    /// tripletrail (#897): whether a call of `name`, a function it does not know, evaluates as
    /// an error for each row (as in Jena) rather than failing the query.
    fn unknown_function(&mut self, _name: &NamedNode) -> bool {
        false
    }

    /// tripletrail (#186): the cancellation token of the query, for
    /// [`crate::custom_function_call_cancelled`].
    fn cancellation_token(&mut self) -> Option<crate::CancellationToken> {
        None
    }

    /// tripletrail (#224): the solution `BNODE(str)` is evaluated in, so that it gives the same
    /// blank node for the same string in one solution and another in the next. `None`: one
    /// blank node per string.
    fn bnode_scope(&mut self) -> Option<Rc<BNodeScope>> {
        None
    }
}

/// tripletrail (#224): the blank nodes `BNODE(str)` gave in the current solution.
#[derive(Default)]
pub struct BNodeScope {
    solution: std::cell::Cell<u64>,
    labels: std::cell::RefCell<(u64, rustc_hash::FxHashMap<String, BlankNode>)>,
}

impl BNodeScope {
    /// The next solution starts.
    pub fn next_solution(&self) {
        self.solution.set(self.solution.get().wrapping_add(1));
    }

    /// The blank node of `label` in the current solution.
    fn get(&self, label: String) -> BlankNode {
        let mut labels = self.labels.borrow_mut();
        let solution = self.solution.get();
        if labels.0 != solution {
            labels.0 = solution;
            labels.1.clear();
        }
        labels.1.entry(label).or_default().clone()
    }
}

pub type ExpressionEvaluator<'a, I, O> = Rc<dyn (Fn(&I) -> Option<O>) + 'a>;

#[derive(Debug, Error)]
pub enum ExpressionEvaluationError<C> {
    /// Error from the evaluation context
    #[error(transparent)]
    Context(C),
    /// The given custom function is not supported
    #[error("The custom function {0} is not supported")]
    UnsupportedCustomFunction(NamedNode),
    /// The given custom function arity is not supported
    #[error("The custom function {name} requires between {} and {} arguments, but {actual} were given", .expected.start(), .expected.end())]
    UnsupportedCustomFunctionArity {
        name: NamedNode,
        expected: RangeInclusive<usize>,
        actual: usize,
    },
}

pub fn build_expression_evaluator<'a, C: ExpressionEvaluatorContext<'a>>(
    expression: &Expression,
    context: &mut C,
) -> Result<ExpressionEvaluator<'a, C::Tuple, ExpressionTerm>, ExpressionEvaluationError<C::Error>>
{
    Ok(match expression {
        Expression::NamedNode(t) => {
            let t = ExpressionTerm::from(Term::from(t.clone()));
            Rc::new(move |_| Some(t.clone()))
        }
        Expression::Literal(t) => {
            // tripletrail: with its datatype and lexical form, see `from_literal_as_written`.
            let t = ExpressionTerm::from_literal_as_written(t.clone());
            Rc::new(move |_| Some(t.clone()))
        }
        Expression::Variable(v) => {
            let lookup = context.build_variable_lookup(v);
            let externalize = context.build_externalize_expression_term();
            Rc::new(move |t| externalize(lookup(t)?))
        }
        Expression::Bound(v) => {
            let lookup = context.build_is_variable_bound(v);
            Rc::new(move |tuple| Some(lookup(tuple).into()))
        }
        Expression::Exists(plan) => {
            let exists = context
                .build_exists(plan)
                .map_err(ExpressionEvaluationError::Context)?;
            Rc::new(move |tuple| Some(exists(tuple).into()))
        }
        Expression::Or(children) => {
            let children = children
                .iter()
                .map(|i| build_expression_evaluator(i, context))
                .collect::<Result<Vec<_>, _>>()?;
            Rc::new(move |tuple| {
                let mut error = false;
                for child in &children {
                    match child(tuple).and_then(|e| e.effective_boolean_value()) {
                        Some(true) => return Some(true.into()),
                        Some(false) => (),
                        None => error = true,
                    }
                }
                if error { None } else { Some(false.into()) }
            })
        }
        Expression::And(children) => {
            let children = children
                .iter()
                .map(|i| build_expression_evaluator(i, context))
                .collect::<Result<Vec<_>, _>>()?;
            Rc::new(move |tuple| {
                let mut error = false;
                for child in &children {
                    match child(tuple).and_then(|e| e.effective_boolean_value()) {
                        Some(true) => (),
                        Some(false) => return Some(false.into()),
                        None => error = true,
                    }
                }
                if error { None } else { Some(true.into()) }
            })
        }
        Expression::Equal(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| equals(&a(tuple)?, &b(tuple)?).map(Into::into))
        }
        Expression::SameTerm(a, b) => {
            match (
                try_build_internal_expression_evaluator(a, context)?,
                try_build_internal_expression_evaluator(b, context)?,
            ) {
                (Some(a), Some(b)) => Rc::new(move |tuple| Some((a(tuple)? == b(tuple)?).into())),
                (Some(a), None) => {
                    let b = build_expression_evaluator(b, context)?;
                    let internalize = context.build_internalize_expression_term();
                    Rc::new(move |tuple| Some((a(tuple)? == internalize(b(tuple)?)?).into()))
                }
                (None, Some(b)) => {
                    let a = build_expression_evaluator(a, context)?;
                    let internalize = context.build_internalize_expression_term();
                    Rc::new(move |tuple| Some((internalize(a(tuple)?)? == b(tuple)?).into()))
                }
                (None, None) => {
                    let a = build_expression_evaluator(a, context)?;
                    let b = build_expression_evaluator(b, context)?;
                    Rc::new(move |tuple| Some((a(tuple)? == b(tuple)?).into()))
                }
            }
        }
        Expression::Greater(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                compare(&a(tuple)?, &b(tuple)?, Ordering::is_gt).map(Into::into)
            })
        }
        Expression::GreaterOrEqual(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                compare(&a(tuple)?, &b(tuple)?, Ordering::is_ge).map(Into::into)
            })
        }
        Expression::Less(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                compare(&a(tuple)?, &b(tuple)?, Ordering::is_lt).map(Into::into)
            })
        }
        Expression::LessOrEqual(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                compare(&a(tuple)?, &b(tuple)?, Ordering::is_le).map(Into::into)
            })
        }
        Expression::Add(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                let (x, y) = (a(tuple)?, b(tuple)?);
                // tripletrail: the optimizer orders the operands of `+` (sparopt `order_pair`), so
                // `?dateTime + ?duration` can come as `?duration + ?dateTime`: a duration
                // added to a date or time is taken the other way round.
                let (x, y) = if is_duration(&x) && !is_duration(&y) {
                    (y, x)
                } else {
                    (x, y)
                };
                Some(match NumericBinaryOperands::new(x, y)? {
                    NumericBinaryOperands::Float(v1, v2) => ExpressionTerm::FloatLiteral(v1 + v2),
                    NumericBinaryOperands::Double(v1, v2) => ExpressionTerm::DoubleLiteral(v1 + v2),
                    NumericBinaryOperands::Integer(v1, v2) => {
                        integer_operation(v1, v2, Integer::checked_add, i128::checked_add)?
                    }
                    NumericBinaryOperands::BigInteger(v1, v2) => {
                        ExpressionTerm::integer(v1.checked_add(v2)?)
                    }
                    NumericBinaryOperands::Decimal(v1, v2) => {
                        ExpressionTerm::DecimalLiteral(v1.checked_add(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::Duration(v1, v2) => {
                        ExpressionTerm::DurationLiteral(v1.checked_add(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::YearMonthDuration(v1, v2) => {
                        ExpressionTerm::YearMonthDurationLiteral(v1.checked_add(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DayTimeDuration(v1, v2) => {
                        ExpressionTerm::DayTimeDurationLiteral(v1.checked_add(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_add_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeYearMonthDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_add_year_month_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeDayTimeDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_add_day_time_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_add_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateYearMonthDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_add_year_month_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateDayTimeDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_add_day_time_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::TimeDuration(v1, v2) => {
                        ExpressionTerm::TimeLiteral(v1.checked_add_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::TimeDayTimeDuration(v1, v2) => {
                        ExpressionTerm::TimeLiteral(v1.checked_add_day_time_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTime(_, _)
                    | NumericBinaryOperands::Time(_, _)
                    | NumericBinaryOperands::Date(_, _) => return None,
                })
            })
        }
        Expression::Subtract(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                Some(match NumericBinaryOperands::new(a(tuple)?, b(tuple)?)? {
                    NumericBinaryOperands::Float(v1, v2) => ExpressionTerm::FloatLiteral(v1 - v2),
                    NumericBinaryOperands::Double(v1, v2) => ExpressionTerm::DoubleLiteral(v1 - v2),
                    NumericBinaryOperands::Integer(v1, v2) => {
                        integer_operation(v1, v2, Integer::checked_sub, i128::checked_sub)?
                    }
                    NumericBinaryOperands::BigInteger(v1, v2) => {
                        ExpressionTerm::integer(v1.checked_sub(v2)?)
                    }
                    NumericBinaryOperands::Decimal(v1, v2) => {
                        ExpressionTerm::DecimalLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTime(v1, v2) => {
                        if v1.timezone_offset().is_some() != v2.timezone_offset().is_some() {
                            undecided_times();
                        }
                        ExpressionTerm::DayTimeDurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::Date(v1, v2) => {
                        if v1.timezone_offset().is_some() != v2.timezone_offset().is_some() {
                            undecided_times();
                        }
                        ExpressionTerm::DayTimeDurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::Time(v1, v2) => {
                        if v1.timezone_offset().is_some() != v2.timezone_offset().is_some() {
                            undecided_times();
                        }
                        ExpressionTerm::DayTimeDurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::Duration(v1, v2) => {
                        ExpressionTerm::DurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::YearMonthDuration(v1, v2) => {
                        ExpressionTerm::YearMonthDurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DayTimeDuration(v1, v2) => {
                        ExpressionTerm::DayTimeDurationLiteral(v1.checked_sub(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_sub_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeYearMonthDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_sub_year_month_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateTimeDayTimeDuration(v1, v2) => {
                        ExpressionTerm::DateTimeLiteral(v1.checked_sub_day_time_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_sub_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateYearMonthDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_sub_year_month_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::DateDayTimeDuration(v1, v2) => {
                        ExpressionTerm::DateLiteral(v1.checked_sub_day_time_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::TimeDuration(v1, v2) => {
                        ExpressionTerm::TimeLiteral(v1.checked_sub_duration(v2)?)
                    }
                    #[cfg(feature = "sep-0002")]
                    NumericBinaryOperands::TimeDayTimeDuration(v1, v2) => {
                        ExpressionTerm::TimeLiteral(v1.checked_sub_day_time_duration(v2)?)
                    }
                })
            })
        }
        Expression::Multiply(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                let (x, y) = (a(tuple)?, b(tuple)?);
                // tripletrail (#2221): a duration times or divided by a number, or by a duration.
                #[cfg(feature = "sep-0002")]
                if is_duration(&x) || is_duration(&y) {
                    return crate::duration::multiply(&x, &y);
                }
                Some(match NumericBinaryOperands::new(x, y)? {
                    NumericBinaryOperands::Float(v1, v2) => ExpressionTerm::FloatLiteral(v1 * v2),
                    NumericBinaryOperands::Double(v1, v2) => ExpressionTerm::DoubleLiteral(v1 * v2),
                    NumericBinaryOperands::Integer(v1, v2) => {
                        integer_operation(v1, v2, Integer::checked_mul, i128::checked_mul)?
                    }
                    NumericBinaryOperands::BigInteger(v1, v2) => {
                        ExpressionTerm::integer(v1.checked_mul(v2)?)
                    }
                    // tripletrail: as Jena, exact (`oxsdatatypes` refuses a product with more
                    // than 18 fraction digits).
                    NumericBinaryOperands::Decimal(v1, v2) => decimal_multiply(v1, v2)?,
                    #[cfg(feature = "sep-0002")]
                    _ => return None,
                })
            })
        }
        Expression::Divide(a, b) => {
            let a = build_value_evaluator(a, context)?;
            let b = build_value_evaluator(b, context)?;
            Rc::new(move |tuple| {
                let (x, y) = (a(tuple)?, b(tuple)?);
                // tripletrail (#2221): a duration times or divided by a number, or by a duration.
                #[cfg(feature = "sep-0002")]
                if is_duration(&x) || is_duration(&y) {
                    return crate::duration::divide(&x, &y);
                }
                Some(match NumericBinaryOperands::new(x, y)? {
                    NumericBinaryOperands::Float(v1, v2) => ExpressionTerm::FloatLiteral(v1 / v2),
                    NumericBinaryOperands::Double(v1, v2) => ExpressionTerm::DoubleLiteral(v1 / v2),
                    // tripletrail (#8): as Jena, exact or 24 fraction digits.
                    NumericBinaryOperands::Integer(v1, v2) => {
                        decimal_divide(Decimal::from(v1), Decimal::from(v2))?
                    }
                    NumericBinaryOperands::BigInteger(v1, v2) => {
                        decimal_divide(big_to_decimal(v1)?, big_to_decimal(v2)?)?
                    }
                    NumericBinaryOperands::Decimal(v1, v2) => decimal_divide(v1, v2)?,
                    #[cfg(feature = "sep-0002")]
                    _ => return None,
                })
            })
        }
        Expression::UnaryPlus(e) => {
            // tripletrail: a number comes back as it is written, as in Jena (`+?w` of a stored
            // "3"^^xsd:decimal is "3", not "3.0").
            let e = build_written_evaluator(e, context)?;
            Rc::new(move |tuple| {
                let written = e(tuple)?;
                if let ExpressionTerm::OtherTypedLiteral { datatype, .. } = &written
                    && is_numeric_datatype(datatype.as_str())
                {
                    return matches!(
                        written.clone().value(),
                        ExpressionTerm::IntegerLiteral(_)
                            | ExpressionTerm::BigIntegerLiteral(_)
                            | ExpressionTerm::DecimalLiteral(_)
                            | ExpressionTerm::FloatLiteral(_)
                            | ExpressionTerm::DoubleLiteral(_)
                    )
                    .then_some(written);
                }
                Some(match written.value() {
                    ExpressionTerm::FloatLiteral(value) => ExpressionTerm::FloatLiteral(value),
                    ExpressionTerm::DoubleLiteral(value) => ExpressionTerm::DoubleLiteral(value),
                    ExpressionTerm::IntegerLiteral(value) => ExpressionTerm::IntegerLiteral(value),
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        ExpressionTerm::BigIntegerLiteral(value)
                    }
                    ExpressionTerm::DecimalLiteral(value) => ExpressionTerm::DecimalLiteral(value),
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::DurationLiteral(value) => {
                        ExpressionTerm::DurationLiteral(value)
                    }
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::YearMonthDurationLiteral(value) => {
                        ExpressionTerm::YearMonthDurationLiteral(value)
                    }
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::DayTimeDurationLiteral(value) => {
                        ExpressionTerm::DayTimeDurationLiteral(value)
                    }
                    _ => return None,
                })
            })
        }
        Expression::UnaryMinus(e) => {
            let e = build_value_evaluator(e, context)?;
            Rc::new(move |tuple| {
                Some(match e(tuple)? {
                    ExpressionTerm::FloatLiteral(value) => ExpressionTerm::FloatLiteral(-value),
                    ExpressionTerm::DoubleLiteral(value) => ExpressionTerm::DoubleLiteral(-value),
                    ExpressionTerm::IntegerLiteral(value) => {
                        ExpressionTerm::integer(-i128::from(i64::from(value)))
                    }
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        ExpressionTerm::integer(value.checked_neg()?)
                    }
                    ExpressionTerm::DecimalLiteral(value) => {
                        ExpressionTerm::DecimalLiteral(value.checked_neg()?)
                    }
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::DurationLiteral(value) => {
                        ExpressionTerm::DurationLiteral(value.checked_neg()?)
                    }
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::YearMonthDurationLiteral(value) => {
                        ExpressionTerm::YearMonthDurationLiteral(value.checked_neg()?)
                    }
                    #[cfg(feature = "sep-0002")]
                    ExpressionTerm::DayTimeDurationLiteral(value) => {
                        ExpressionTerm::DayTimeDurationLiteral(value.checked_neg()?)
                    }
                    _ => return None,
                })
            })
        }
        Expression::Not(e) => {
            let e = build_value_evaluator(e, context)?;
            Rc::new(move |tuple| Some((!e(tuple)?.effective_boolean_value()?).into()))
        }
        Expression::Coalesce(l) => {
            let l = l
                .iter()
                .map(|e| build_expression_evaluator(e, context))
                .collect::<Result<Vec<_>, _>>()?;
            Rc::new(move |tuple| {
                for e in &l {
                    if let Some(result) = e(tuple) {
                        return Some(result);
                    }
                }
                None
            })
        }
        Expression::If(a, b, c) => {
            let a = build_expression_evaluator(a, context)?;
            let b = build_expression_evaluator(b, context)?;
            let c = build_expression_evaluator(c, context)?;
            Rc::new(move |tuple| {
                if a(tuple)?.effective_boolean_value()? {
                    b(tuple)
                } else {
                    c(tuple)
                }
            })
        }
        Expression::FunctionCall(function, parameters) => match function {
            Function::Str => {
                let e = build_written_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::StringLiteral(match e(tuple)?.into() {
                        Term::NamedNode(term) => term.into_string(),
                        Term::BlankNode(_) => return None,
                        Term::Literal(term) => term.destruct().0,
                        #[cfg(feature = "sparql-12")]
                        Term::Triple(_) => return None,
                    }))
                })
            }
            Function::Lang => {
                let e = build_written_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let language = match e(tuple)? {
                        ExpressionTerm::LangStringLiteral { language, .. } => language,
                        #[cfg(feature = "sparql-12")]
                        ExpressionTerm::DirLangStringLiteral { language, .. } => language,
                        ExpressionTerm::NamedNode(_) | ExpressionTerm::BlankNode(_) => {
                            return None;
                        }
                        #[cfg(feature = "sparql-12")]
                        ExpressionTerm::Triple(_) => return None,
                        _ => String::new(),
                    };
                    // tripletrail: with the case of RFC 5646 (#2073).
                    Some(ExpressionTerm::StringLiteral(if language.contains('-') {
                        oxttl::language::format_language_tag(&language).into_owned()
                    } else {
                        language
                    }))
                })
            }
            Function::LangMatches => {
                let language_tag = build_value_evaluator(&parameters[0], context)?;
                let language_range = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let ExpressionTerm::StringLiteral(mut language_tag) = language_tag(tuple)?
                    else {
                        return None;
                    };
                    language_tag.make_ascii_lowercase();
                    let ExpressionTerm::StringLiteral(mut language_range) = language_range(tuple)?
                    else {
                        return None;
                    };
                    language_range.make_ascii_lowercase();
                    Some(
                        if &*language_range == "*" {
                            !language_tag.is_empty()
                        } else {
                            !ZipLongest::new(language_range.split('-'), language_tag.split('-'))
                                .any(|parts| match parts {
                                    (Some(range_subtag), Some(language_subtag)) => {
                                        range_subtag != language_subtag
                                    }
                                    (Some(_), None) => true,
                                    (None, _) => false,
                                })
                        }
                        .into(),
                    )
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::LangDir => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::StringLiteral(match e(tuple)? {
                        ExpressionTerm::DirLangStringLiteral { direction, .. } => match direction {
                            BaseDirection::Ltr => "ltr".into(),
                            BaseDirection::Rtl => "rtl".into(),
                        },
                        ExpressionTerm::NamedNode(_) | ExpressionTerm::BlankNode(_) => {
                            return None;
                        }
                        #[cfg(feature = "sparql-12")]
                        ExpressionTerm::Triple(_) => return None,
                        _ => String::new(),
                    }))
                })
            }
            Function::Datatype => {
                let e = build_written_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::NamedNode(match e(tuple)? {
                        ExpressionTerm::StringLiteral(_) => xsd::STRING.into(),
                        ExpressionTerm::LangStringLiteral { .. } => rdf::LANG_STRING.into(),
                        #[cfg(feature = "sparql-12")]
                        ExpressionTerm::DirLangStringLiteral { .. } => rdf::DIR_LANG_STRING.into(),
                        ExpressionTerm::BooleanLiteral(_) => xsd::BOOLEAN.into(),
                        ExpressionTerm::IntegerLiteral(_)
                        | ExpressionTerm::BigIntegerLiteral(_) => xsd::INTEGER.into(),
                        ExpressionTerm::DecimalLiteral(_) => xsd::DECIMAL.into(),
                        ExpressionTerm::FloatLiteral(_) => xsd::FLOAT.into(),
                        ExpressionTerm::DoubleLiteral(_) => xsd::DOUBLE.into(),
                        ExpressionTerm::DateTimeLiteral(_) => xsd::DATE_TIME.into(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::DateLiteral(_) => xsd::DATE.into(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::TimeLiteral(_) => xsd::TIME.into(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearLiteral(_) => xsd::G_YEAR.into(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearMonthLiteral(_) => xsd::G_YEAR_MONTH.into(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthLiteral(_) => xsd::G_MONTH.into(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthDayLiteral(_) => xsd::G_MONTH_DAY.into(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GDayLiteral(_) => xsd::G_DAY.into(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::DurationLiteral(_) => xsd::DURATION.into(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::YearMonthDurationLiteral(_) => {
                            xsd::YEAR_MONTH_DURATION.into()
                        }
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::DayTimeDurationLiteral(_) => xsd::DAY_TIME_DURATION.into(),
                        ExpressionTerm::OtherTypedLiteral { datatype, .. } => datatype,
                        ExpressionTerm::NamedNode(_) | ExpressionTerm::BlankNode(_) => {
                            return None;
                        }
                        #[cfg(feature = "sparql-12")]
                        ExpressionTerm::Triple(_) => return None,
                    }))
                })
            }
            Function::Iri => {
                let e = build_value_evaluator(&parameters[0], context)?;
                let base_iri = context.base_iri();
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::NamedNode(match e(tuple)? {
                        ExpressionTerm::NamedNode(iri) => iri,
                        ExpressionTerm::StringLiteral(iri) => if let Some(base_iri) = &base_iri {
                            base_iri.resolve(&iri)
                        } else {
                            Iri::parse(iri)
                        }
                        .ok()?
                        .into(),
                        _ => return None,
                    }))
                })
            }
            Function::BNode => match parameters.first() {
                Some(id) => {
                    let id = build_expression_evaluator(id, context)?;
                    let scope = context.bnode_scope();
                    Rc::new(move |tuple| {
                        let ExpressionTerm::StringLiteral(id) = id(tuple)? else {
                            return None;
                        };
                        Some(ExpressionTerm::BlankNode(match &scope {
                            Some(scope) => scope.get(id),
                            None => BlankNode::new(id).ok()?,
                        }))
                    })
                }
                None => Rc::new(|_| Some(ExpressionTerm::BlankNode(BlankNode::default()))),
            },
            Function::Rand => {
                Rc::new(|_| Some(ExpressionTerm::DoubleLiteral(random::<f64>().into())))
            }
            Function::Abs => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| match e(tuple)? {
                    ExpressionTerm::IntegerLiteral(value) => {
                        Some(ExpressionTerm::integer(i128::from(i64::from(value)).abs()))
                    }
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        Some(ExpressionTerm::BigIntegerLiteral(value.checked_abs()?))
                    }
                    ExpressionTerm::DecimalLiteral(value) => {
                        Some(ExpressionTerm::DecimalLiteral(value.checked_abs()?))
                    }
                    ExpressionTerm::FloatLiteral(value) => {
                        Some(ExpressionTerm::FloatLiteral(value.abs()))
                    }
                    ExpressionTerm::DoubleLiteral(value) => {
                        Some(ExpressionTerm::DoubleLiteral(value.abs()))
                    }
                    _ => None,
                })
            }
            Function::Ceil => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| match e(tuple)? {
                    ExpressionTerm::IntegerLiteral(value) => {
                        Some(ExpressionTerm::IntegerLiteral(value))
                    }
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        Some(ExpressionTerm::BigIntegerLiteral(value))
                    }
                    ExpressionTerm::DecimalLiteral(value) => {
                        Some(ExpressionTerm::DecimalLiteral(value.checked_ceil()?))
                    }
                    ExpressionTerm::FloatLiteral(value) => {
                        Some(ExpressionTerm::FloatLiteral(value.ceil()))
                    }
                    ExpressionTerm::DoubleLiteral(value) => {
                        Some(ExpressionTerm::DoubleLiteral(value.ceil()))
                    }
                    _ => None,
                })
            }
            Function::Floor => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| match e(tuple)? {
                    ExpressionTerm::IntegerLiteral(value) => {
                        Some(ExpressionTerm::IntegerLiteral(value))
                    }
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        Some(ExpressionTerm::BigIntegerLiteral(value))
                    }
                    ExpressionTerm::DecimalLiteral(value) => {
                        Some(ExpressionTerm::DecimalLiteral(value.checked_floor()?))
                    }
                    ExpressionTerm::FloatLiteral(value) => {
                        Some(ExpressionTerm::FloatLiteral(value.floor()))
                    }
                    ExpressionTerm::DoubleLiteral(value) => {
                        Some(ExpressionTerm::DoubleLiteral(value.floor()))
                    }
                    _ => None,
                })
            }
            Function::Round => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| match e(tuple)? {
                    ExpressionTerm::IntegerLiteral(value) => {
                        Some(ExpressionTerm::IntegerLiteral(value))
                    }
                    ExpressionTerm::BigIntegerLiteral(value) => {
                        Some(ExpressionTerm::BigIntegerLiteral(value))
                    }
                    ExpressionTerm::DecimalLiteral(value) => {
                        Some(ExpressionTerm::DecimalLiteral(value.checked_round()?))
                    }
                    ExpressionTerm::FloatLiteral(value) => {
                        Some(ExpressionTerm::FloatLiteral(value.round()))
                    }
                    ExpressionTerm::DoubleLiteral(value) => {
                        Some(ExpressionTerm::DoubleLiteral(value.round()))
                    }
                    _ => None,
                })
            }
            Function::Concat => {
                let l = parameters
                    .iter()
                    .map(|e| build_value_evaluator(e, context))
                    .collect::<Result<Vec<_>, _>>()?;
                let token = context.cancellation_token();
                Rc::new(move |tuple| {
                    let mut result = String::default();
                    let mut language = None;
                    for e in &l {
                        let (value, e_language) = to_string_and_language(e(tuple)?)?;
                        if let Some(lang) = &language {
                            if *lang != e_language {
                                language = Some(None)
                            }
                        } else {
                            language = Some(e_language)
                        }
                        // tripletrail: a chain of `CONCAT`s doubles a text at each step.
                        fits(token.as_ref(), result.len() + value.len()).then_some(())?;
                        result += &value
                    }
                    Some(build_plain_literal(result, language.flatten()))
                })
            }
            Function::SubStr => {
                let source = build_value_evaluator(&parameters[0], context)?;
                let starting_loc = build_value_evaluator(&parameters[1], context)?;
                let length = parameters
                    .get(2)
                    .map(|l| build_value_evaluator(l, context))
                    .transpose()?;
                Rc::new(move |tuple| {
                    let (source, language) = to_string_and_language(source(tuple)?)?;

                    let start = starting_loc(tuple)?;
                    let length = match &length {
                        Some(length) => Some(length(tuple)?),
                        None => None,
                    };
                    let result = match (&start, &length) {
                        (ExpressionTerm::IntegerLiteral(start), None) => {
                            substring(&source, i64::from(*start), None)?
                        }
                        (
                            ExpressionTerm::IntegerLiteral(start),
                            Some(ExpressionTerm::IntegerLiteral(length)),
                        ) => substring(&source, i64::from(*start), Some(i64::from(*length)))?,
                        // tripletrail (#2074): other numbers are rounded, as `fn:substring`.
                        _ => substring_rounded(
                            &source,
                            as_double(&start)?,
                            length.as_ref().map_or(Some(f64::INFINITY), as_double)?,
                        ),
                    };
                    Some(build_plain_literal(result.into(), language))
                })
            }
            Function::StrLen => {
                let arg = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let (string, _) = to_string_and_language(arg(tuple)?)?;
                    Some(ExpressionTerm::IntegerLiteral(
                        i64::try_from(string.chars().count()).ok()?.into(),
                    ))
                })
            }
            Function::Replace => {
                let arg = build_value_evaluator(&parameters[0], context)?;
                let replacement = build_value_evaluator(&parameters[2], context)?;
                let token = context.cancellation_token();
                if let Some(regex) =
                    compile_static_pattern_if_exists(&parameters[1], parameters.get(3), token.as_ref())
                {
                    Rc::new(move |tuple| {
                        let (text, language) = to_string_and_language(arg(tuple)?)?;
                        let ExpressionTerm::StringLiteral(replacement) = replacement(tuple)? else {
                            return None;
                        };
                        Some(build_plain_literal(
                            match replace(
                                token.as_ref(),
                                matching(&regex, &text, token.as_ref())?,
                                &text,
                                &replacement,
                            )? {
                                Cow::Owned(replaced) => replaced,
                                Cow::Borrowed(_) => text,
                            },
                            language,
                        ))
                    })
                } else {
                    let pattern = build_value_evaluator(&parameters[1], context)?;
                    let flags = parameters
                        .get(3)
                        .map(|flags| build_value_evaluator(flags, context))
                        .transpose()?;
                    let patterns = RowPatterns::default();
                    Rc::new(move |tuple| {
                        let ExpressionTerm::StringLiteral(pattern) = pattern(tuple)? else {
                            return None;
                        };
                        let options = if let Some(flags) = &flags {
                            let ExpressionTerm::StringLiteral(options) = flags(tuple)? else {
                                return None;
                            };
                            Some(options)
                        } else {
                            None
                        };
                        let regex = patterns.get(&pattern, options.as_deref(), token.as_ref())?;
                        let (text, language) = to_string_and_language(arg(tuple)?)?;
                        let ExpressionTerm::StringLiteral(replacement) = replacement(tuple)? else {
                            return None;
                        };
                        Some(build_plain_literal(
                            match replace(
                                token.as_ref(),
                                matching(&regex, &text, token.as_ref())?,
                                &text,
                                &replacement,
                            )? {
                                Cow::Owned(replaced) => replaced,
                                Cow::Borrowed(_) => text,
                            },
                            language,
                        ))
                    })
                }
            }
            Function::UCase => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let (value, language) = to_string_and_language(e(tuple)?)?;
                    Some(build_plain_literal(value.to_uppercase(), language))
                })
            }
            Function::LCase => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let (value, language) = to_string_and_language(e(tuple)?)?;
                    Some(build_plain_literal(value.to_lowercase(), language))
                })
            }
            Function::StrStarts => {
                let arg1 = build_value_evaluator(&parameters[0], context)?;
                let arg2 = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let (arg1, arg2, _) =
                        to_argument_compatible_strings(arg1(tuple)?, arg2(tuple)?)?;
                    Some(arg1.starts_with(arg2.as_str()).into())
                })
            }
            Function::EncodeForUri => {
                let ltrl = build_value_evaluator(&parameters[0], context)?;
                let token = context.cancellation_token();
                Rc::new(move |tuple| {
                    let (ltlr, _) = to_string_and_language(ltrl(tuple)?)?;
                    fits(token.as_ref(), encoded_len(&ltlr)).then_some(())?;
                    let mut result = Vec::with_capacity(ltlr.len());
                    for c in ltlr.bytes() {
                        match c {
                            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                                result.push(c)
                            }
                            _ => {
                                result.push(b'%');
                                let high = c / 16;
                                let low = c % 16;
                                result.push(if high < 10 {
                                    b'0' + high
                                } else {
                                    b'A' + (high - 10)
                                });
                                result.push(if low < 10 {
                                    b'0' + low
                                } else {
                                    b'A' + (low - 10)
                                });
                            }
                        }
                    }
                    Some(ExpressionTerm::StringLiteral(
                        String::from_utf8(result).ok()?,
                    ))
                })
            }
            Function::StrEnds => {
                let arg1 = build_value_evaluator(&parameters[0], context)?;
                let arg2 = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let (arg1, arg2, _) =
                        to_argument_compatible_strings(arg1(tuple)?, arg2(tuple)?)?;
                    Some(arg1.ends_with(arg2.as_str()).into())
                })
            }
            Function::Contains => {
                let arg1 = build_value_evaluator(&parameters[0], context)?;
                let arg2 = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let (arg1, arg2, _) =
                        to_argument_compatible_strings(arg1(tuple)?, arg2(tuple)?)?;
                    Some(arg1.contains(arg2.as_str()).into())
                })
            }
            Function::StrBefore => {
                let arg1 = build_value_evaluator(&parameters[0], context)?;
                let arg2 = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let (arg1, arg2, language) =
                        to_argument_compatible_strings(arg1(tuple)?, arg2(tuple)?)?;
                    Some(if let Some(position) = arg1.find(arg2.as_str()) {
                        build_plain_literal(arg1[..position].into(), language)
                    } else {
                        ExpressionTerm::StringLiteral(String::new())
                    })
                })
            }
            Function::StrAfter => {
                let arg1 = build_value_evaluator(&parameters[0], context)?;
                let arg2 = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let (arg1, arg2, language) =
                        to_argument_compatible_strings(arg1(tuple)?, arg2(tuple)?)?;
                    Some(if let Some(position) = arg1.find(arg2.as_str()) {
                        build_plain_literal(arg1[position + arg2.len()..].into(), language)
                    } else {
                        ExpressionTerm::StringLiteral(String::new())
                    })
                })
            }
            Function::Year => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::IntegerLiteral(
                        match e(tuple)? {
                            ExpressionTerm::DateTimeLiteral(date_time) => date_time.year(),
                            #[cfg(feature = "sep-0002")]
                            ExpressionTerm::DateLiteral(date) => date.year(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GYearMonthLiteral(year_month) => year_month.year(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GYearLiteral(year) => year.year(),
                            _ => return None,
                        }
                        .into(),
                    ))
                })
            }
            Function::Month => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::IntegerLiteral(
                        match e(tuple)? {
                            ExpressionTerm::DateTimeLiteral(date_time) => date_time.month(),
                            #[cfg(feature = "sep-0002")]
                            ExpressionTerm::DateLiteral(date) => date.month(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GYearMonthLiteral(year_month) => year_month.month(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GMonthDayLiteral(month_day) => month_day.month(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GMonthLiteral(month) => month.month(),
                            _ => return None,
                        }
                        .into(),
                    ))
                })
            }
            Function::Day => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::IntegerLiteral(
                        match e(tuple)? {
                            ExpressionTerm::DateTimeLiteral(date_time) => date_time.day(),
                            #[cfg(feature = "sep-0002")]
                            ExpressionTerm::DateLiteral(date) => date.day(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GMonthDayLiteral(month_day) => month_day.day(),
                            #[cfg(feature = "calendar-ext")]
                            ExpressionTerm::GDayLiteral(day) => day.day(),
                            _ => return None,
                        }
                        .into(),
                    ))
                })
            }
            Function::Hours => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::IntegerLiteral(
                        match e(tuple)? {
                            ExpressionTerm::DateTimeLiteral(date_time) => date_time.hour(),
                            #[cfg(feature = "sep-0002")]
                            ExpressionTerm::TimeLiteral(time) => time.hour(),
                            _ => return None,
                        }
                        .into(),
                    ))
                })
            }
            Function::Minutes => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::IntegerLiteral(
                        match e(tuple)? {
                            ExpressionTerm::DateTimeLiteral(date_time) => date_time.minute(),
                            #[cfg(feature = "sep-0002")]
                            ExpressionTerm::TimeLiteral(time) => time.minute(),
                            _ => return None,
                        }
                        .into(),
                    ))
                })
            }
            Function::Seconds => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTerm::DecimalLiteral(match e(tuple)? {
                        ExpressionTerm::DateTimeLiteral(date_time) => date_time.second(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::TimeLiteral(time) => time.second(),
                        _ => return None,
                    }))
                })
            }
            Function::Timezone => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let result = match e(tuple)? {
                        ExpressionTerm::DateTimeLiteral(date_time) => date_time.timezone(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::TimeLiteral(time) => time.timezone(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::DateLiteral(date) => date.timezone(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearMonthLiteral(year_month) => year_month.timezone(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearLiteral(year) => year.timezone(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthDayLiteral(month_day) => month_day.timezone(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GDayLiteral(day) => day.timezone(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthLiteral(month) => month.timezone(),
                        _ => None,
                    }?;
                    #[cfg(feature = "sep-0002")]
                    {
                        Some(ExpressionTerm::DayTimeDurationLiteral(result))
                    }
                    #[cfg(not(feature = "sep-0002"))]
                    {
                        Some(ExpressionTerm::OtherTypedLiteral {
                            value: result.to_string(),
                            datatype: xsd::DAY_TIME_DURATION.into(),
                        })
                    }
                })
            }
            Function::Tz => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    let timezone_offset = match e(tuple)? {
                        ExpressionTerm::DateTimeLiteral(date_time) => date_time.timezone_offset(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::TimeLiteral(time) => time.timezone_offset(),
                        #[cfg(feature = "sep-0002")]
                        ExpressionTerm::DateLiteral(date) => date.timezone_offset(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearMonthLiteral(year_month) => {
                            year_month.timezone_offset()
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearLiteral(year) => year.timezone_offset(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthDayLiteral(month_day) => month_day.timezone_offset(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GDayLiteral(day) => day.timezone_offset(),
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthLiteral(month) => month.timezone_offset(),
                        _ => return None,
                    };
                    Some(ExpressionTerm::StringLiteral(
                        timezone_offset.map_or_else(String::new, |o| o.to_string()),
                    ))
                })
            }
            #[cfg(feature = "sep-0002")]
            Function::Adjust => {
                let dt = build_value_evaluator(&parameters[0], context)?;
                let tz = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let timezone_offset = Some(
                        match tz(tuple)? {
                            ExpressionTerm::DayTimeDurationLiteral(tz) => {
                                TimezoneOffset::try_from(tz)
                            }
                            ExpressionTerm::DurationLiteral(tz) => TimezoneOffset::try_from(tz),
                            _ => return None,
                        }
                        .ok()?,
                    );
                    Some(match dt(tuple)? {
                        ExpressionTerm::DateTimeLiteral(date_time) => {
                            ExpressionTerm::DateTimeLiteral(date_time.adjust(timezone_offset)?)
                        }
                        ExpressionTerm::TimeLiteral(time) => {
                            ExpressionTerm::TimeLiteral(time.adjust(timezone_offset)?)
                        }
                        ExpressionTerm::DateLiteral(date) => {
                            ExpressionTerm::DateLiteral(date.adjust(timezone_offset)?)
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearMonthLiteral(year_month) => {
                            ExpressionTerm::GYearMonthLiteral(year_month.adjust(timezone_offset)?)
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GYearLiteral(year) => {
                            ExpressionTerm::GYearLiteral(year.adjust(timezone_offset)?)
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthDayLiteral(month_day) => {
                            ExpressionTerm::GMonthDayLiteral(month_day.adjust(timezone_offset)?)
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GDayLiteral(day) => {
                            ExpressionTerm::GDayLiteral(day.adjust(timezone_offset)?)
                        }
                        #[cfg(feature = "calendar-ext")]
                        ExpressionTerm::GMonthLiteral(month) => {
                            ExpressionTerm::GMonthLiteral(month.adjust(timezone_offset)?)
                        }
                        _ => return None,
                    })
                })
            }
            Function::Now => {
                let now = context.now();
                Rc::new(move |_| Some(ExpressionTerm::DateTimeLiteral(now)))
            }
            Function::Uuid => Rc::new(move |_| {
                let mut buffer = String::with_capacity(44);
                buffer.push_str("urn:uuid:");
                generate_uuid(&mut buffer);
                Some(ExpressionTerm::NamedNode(NamedNode::new_unchecked(buffer)))
            }),
            Function::StrUuid => Rc::new(move |_| {
                let mut buffer = String::with_capacity(36);
                generate_uuid(&mut buffer);
                Some(ExpressionTerm::StringLiteral(buffer))
            }),
            Function::Md5 => build_hash_expression_evaluator::<_, Md5>(parameters, context)?,
            Function::Sha1 => build_hash_expression_evaluator::<_, Sha1>(parameters, context)?,
            Function::Sha256 => build_hash_expression_evaluator::<_, Sha256>(parameters, context)?,
            Function::Sha384 => build_hash_expression_evaluator::<_, Sha384>(parameters, context)?,
            Function::Sha512 => build_hash_expression_evaluator::<_, Sha512>(parameters, context)?,
            Function::StrLang => {
                let lexical_form = build_value_evaluator(&parameters[0], context)?;
                let lang_tag = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let ExpressionTerm::StringLiteral(value) = lexical_form(tuple)? else {
                        return None;
                    };
                    let ExpressionTerm::StringLiteral(language) = lang_tag(tuple)? else {
                        return None;
                    };
                    Some(
                        Term::from(Literal::new_language_tagged_literal(value, language).ok()?)
                            .into(),
                    )
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::StrLangDir => {
                let lexical_form = build_value_evaluator(&parameters[0], context)?;
                let lang_tag = build_value_evaluator(&parameters[1], context)?;
                let direction = build_value_evaluator(&parameters[2], context)?;
                Rc::new(move |tuple| {
                    let ExpressionTerm::StringLiteral(value) = lexical_form(tuple)? else {
                        return None;
                    };
                    let ExpressionTerm::StringLiteral(language) = lang_tag(tuple)? else {
                        return None;
                    };
                    let ExpressionTerm::StringLiteral(direction) = direction(tuple)? else {
                        return None;
                    };
                    let direction = match direction.as_str() {
                        "ltr" => BaseDirection::Ltr,
                        "rtl" => BaseDirection::Rtl,
                        _ => return None,
                    };
                    Some(
                        Term::from(
                            Literal::new_directional_language_tagged_literal(
                                value, language, direction,
                            )
                            .ok()?,
                        )
                        .into(),
                    )
                })
            }
            Function::StrDt => {
                let lexical_form = build_value_evaluator(&parameters[0], context)?;
                let datatype = build_value_evaluator(&parameters[1], context)?;
                Rc::new(move |tuple| {
                    let ExpressionTerm::StringLiteral(value) = lexical_form(tuple)? else {
                        return None;
                    };
                    let ExpressionTerm::NamedNode(datatype) = datatype(tuple)? else {
                        return None;
                    };
                    // tripletrail: exactly this datatype and lexical form (SPARQL 1.1 17.4.2.11),
                    // also for a derived type (`xsd:long`, `xsd:dateTimeStamp`), #379.
                    Some(ExpressionTerm::from_literal_as_written(
                        Literal::new_typed_literal(value, datatype),
                    ))
                })
            }

            Function::IsIri => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| Some(matches!(e(tuple)?, ExpressionTerm::NamedNode(_)).into()))
            }
            Function::IsBlank => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| Some(matches!(e(tuple)?, ExpressionTerm::BlankNode(_)).into()))
            }
            Function::IsLiteral => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(
                        match e(tuple)? {
                            ExpressionTerm::NamedNode(_) | ExpressionTerm::BlankNode(_) => false,
                            #[cfg(feature = "sparql-12")]
                            ExpressionTerm::Triple(_) => false,
                            _ => true,
                        }
                        .into(),
                    )
                })
            }
            Function::IsNumeric => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(
                        match e(tuple)? {
                            ExpressionTerm::IntegerLiteral(_)
                            | ExpressionTerm::BigIntegerLiteral(_)
                            | ExpressionTerm::DecimalLiteral(_)
                            | ExpressionTerm::FloatLiteral(_)
                            | ExpressionTerm::DoubleLiteral(_) => true,
                            // tripletrail (#2072): an integer of more than 128 bits, which
                            // the evaluator doesn't compute with, is a number all the same.
                            ExpressionTerm::OtherTypedLiteral { value, datatype } => {
                                is_big_integer(&value, datatype.as_str())
                            }
                            _ => false,
                        }
                        .into(),
                    )
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::HasLang => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(
                        matches!(
                            e(tuple)?,
                            ExpressionTerm::LangStringLiteral { .. }
                                | ExpressionTerm::DirLangStringLiteral { .. }
                        )
                        .into(),
                    )
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::HasLangDir => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    Some(matches!(e(tuple)?, ExpressionTerm::DirLangStringLiteral { .. }).into())
                })
            }
            Function::Regex => {
                let text = build_value_evaluator(&parameters[0], context)?;
                let token = context.cancellation_token();
                if let Some(regex) =
                    compile_static_pattern_if_exists(&parameters[1], parameters.get(2), token.as_ref())
                {
                    Rc::new(move |tuple| {
                        let (text, _) = to_string_and_language(text(tuple)?)?;
                        Some(matching(&regex, &text, token.as_ref())?.is_match(&text).into())
                    })
                } else {
                    let pattern = build_value_evaluator(&parameters[1], context)?;
                    let flags = parameters
                        .get(2)
                        .map(|flags| build_value_evaluator(flags, context))
                        .transpose()?;
                    let patterns = RowPatterns::default();
                    Rc::new(move |tuple| {
                        let ExpressionTerm::StringLiteral(pattern) = pattern(tuple)? else {
                            return None;
                        };
                        let options = if let Some(flags) = &flags {
                            let ExpressionTerm::StringLiteral(options) = flags(tuple)? else {
                                return None;
                            };
                            Some(options)
                        } else {
                            None
                        };
                        let regex = patterns.get(&pattern, options.as_deref(), token.as_ref())?;
                        let (text, _) = to_string_and_language(text(tuple)?)?;
                        Some(matching(&regex, &text, token.as_ref())?.is_match(&text).into())
                    })
                }
            }
            #[cfg(feature = "sparql-12")]
            Function::Triple => {
                let s = build_value_evaluator(&parameters[0], context)?;
                let p = build_value_evaluator(&parameters[1], context)?;
                // tripletrail: the object as written (#2576).
                let o = build_written_evaluator(&parameters[2], context)?;
                Rc::new(move |tuple| {
                    Some(ExpressionTriple::new(s(tuple)?, p(tuple)?, o(tuple)?)?.into())
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::Subject => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    if let ExpressionTerm::Triple(t) = e(tuple)? {
                        Some(t.subject.into())
                    } else {
                        None
                    }
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::Predicate => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    if let ExpressionTerm::Triple(t) = e(tuple)? {
                        Some(t.predicate.into())
                    } else {
                        None
                    }
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::Object => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| {
                    if let ExpressionTerm::Triple(t) = e(tuple)? {
                        Some(t.object)
                    } else {
                        None
                    }
                })
            }
            #[cfg(feature = "sparql-12")]
            Function::IsTriple => {
                let e = build_value_evaluator(&parameters[0], context)?;
                Rc::new(move |tuple| Some(matches!(e(tuple)?, ExpressionTerm::Triple(_)).into()))
            }
            Function::Custom(function_name) => {
                if let Some(function) = context.custom_functions().get(function_name).cloned() {
                    // tripletrail: a variable is passed as written, as Jena passes nodes:
                    // `xsd:decimal(?w)` of a stored "3"^^xsd:decimal keeps "3".
                    let args = parameters
                        .iter()
                        .map(|e| build_written_evaluator(e, context))
                        .collect::<Result<Vec<_>, _>>()?;
                    let token = context.cancellation_token();
                    return Ok(Rc::new(move |tuple| {
                        // tripletrail: no value, for which the operator around it ends the query.
                        if token.as_ref().is_some_and(crate::CancellationToken::is_cancelled) {
                            return None;
                        }
                        let args = args
                            .iter()
                            .map(|f| Some(f(tuple)?.into()))
                            .collect::<Option<Vec<_>>>()?;
                        // tripletrail: a literal result keeps its datatype and lexical form
                        // (`xsd:long(...)` gives an `xsd:long`), see `from_literal_as_written`.
                        let result = crate::eval::with_custom_function_call(token.as_ref(), || {
                            function(&args)
                        })?;
                        // tripletrail: a function that did not ask before
                        // ([`crate::custom_function_value_fits`]).
                        let bytes = match &result {
                            Term::Literal(literal) => literal.value().len(),
                            Term::NamedNode(iri) => iri.as_str().len(),
                            _ => 0,
                        };
                        fits(token.as_ref(), bytes).then_some(())?;
                        Some(match result {
                            Term::Literal(literal) => {
                                ExpressionTerm::from_literal_as_written(literal)
                            }
                            term => term.into(),
                        })
                    }));
                }

                macro_rules! cast_fn {
                    ($eval:expr) => {{
                        if parameters.len() != 1 {
                            return Err(
                                ExpressionEvaluationError::UnsupportedCustomFunctionArity {
                                    name: function_name.clone(),
                                    expected: 1..=1,
                                    actual: parameters.len(),
                                },
                            );
                        }
                        // tripletrail: casts read a literal kept as written by its value (a
                        // cast to xsd:string writes the canonical form, as XPath has it).
                        let e = build_value_evaluator(&parameters[0], context)?;
                        Rc::new(move |tuple| ($eval)(e(tuple)?))
                    }};
                }

                match function_name.as_ref() {
                    // tripletrail: the casts the id executor computes too (`cast`).
                    xsd::STRING
                    | xsd::BOOLEAN
                    | xsd::FLOAT
                    | xsd::INTEGER
                    | xsd::DECIMAL
                    | xsd::DATE_TIME => {
                        let name = function_name.clone();
                        cast_fn!(|t: ExpressionTerm| cast_value(name.as_ref(), t))
                    }
                    xsd::DOUBLE => {
                        // tripletrail: as Jena, which casts by lexical form when it is valid for
                        // the target type: an integer, a decimal (stored as written, or computed
                        // in Jena's form, "3.0") or a string keeps its text ("100.0" stays
                        // "100.0", not "100").
                        if parameters.len() == 1 {
                            let e = build_written_evaluator(&parameters[0], context)?;
                            return Ok(Rc::new(move |tuple| cast_double(e(tuple)?)));
                        }
                        cast_fn!(|t: ExpressionTerm| cast_double(t))
                    }
                    #[cfg(feature = "sep-0002")]
                    xsd::DATE => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::DateLiteral(match t {
                                ExpressionTerm::DateLiteral(value) => value,
                                ExpressionTerm::DateTimeLiteral(value) => value.try_into().ok()?,
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }))
                        )
                    }
                    #[cfg(feature = "sep-0002")]
                    xsd::TIME => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::TimeLiteral(match t {
                                ExpressionTerm::TimeLiteral(value) => value,
                                ExpressionTerm::DateTimeLiteral(value) => value.into(),
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }))
                        )
                    }
                    #[cfg(feature = "sep-0002")]
                    xsd::DURATION => {
                        cast_fn!(|t: ExpressionTerm| Some(ExpressionTerm::DurationLiteral(
                            match t {
                                ExpressionTerm::DurationLiteral(value) => value,
                                ExpressionTerm::YearMonthDurationLiteral(value) => value.into(),
                                ExpressionTerm::DayTimeDurationLiteral(value) => value.into(),
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }
                        )))
                    }
                    #[cfg(feature = "sep-0002")]
                    xsd::YEAR_MONTH_DURATION => {
                        cast_fn!(|t: ExpressionTerm| Some(
                            ExpressionTerm::YearMonthDurationLiteral(match t {
                                ExpressionTerm::DurationLiteral(value) => value.try_into().ok()?,
                                ExpressionTerm::YearMonthDurationLiteral(value) => value,
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            })
                        ))
                    }
                    #[cfg(feature = "sep-0002")]
                    xsd::DAY_TIME_DURATION => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::DayTimeDurationLiteral(
                                match t {
                                    ExpressionTerm::DurationLiteral(value) =>
                                        value.try_into().ok()?,
                                    ExpressionTerm::DayTimeDurationLiteral(value) => value,
                                    ExpressionTerm::StringLiteral(value) =>
                                        xsd_trim(&value).parse().ok()?,
                                    _ => return None,
                                }
                            ))
                        )
                    }
                    #[cfg(feature = "calendar-ext")]
                    xsd::G_YEAR => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::GYearLiteral(match t {
                                ExpressionTerm::GYearLiteral(value) => value,
                                ExpressionTerm::GYearMonthLiteral(value) => {
                                    value.try_into().ok()?
                                }
                                ExpressionTerm::DateLiteral(value) => value.try_into().ok()?,
                                ExpressionTerm::DateTimeLiteral(value) => value.try_into().ok()?,
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }))
                        )
                    }
                    #[cfg(feature = "calendar-ext")]
                    xsd::G_YEAR_MONTH => {
                        cast_fn!(|t: ExpressionTerm| Some(ExpressionTerm::GYearMonthLiteral(
                            match t {
                                ExpressionTerm::GYearMonthLiteral(value) => value,
                                ExpressionTerm::DateLiteral(value) => value.into(),
                                ExpressionTerm::DateTimeLiteral(value) => value.try_into().ok()?,
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }
                        )))
                    }
                    #[cfg(feature = "calendar-ext")]
                    xsd::G_MONTH => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::GMonthLiteral(match t {
                                ExpressionTerm::GMonthLiteral(value) => value,
                                ExpressionTerm::GYearMonthLiteral(value) => value.into(),
                                ExpressionTerm::GMonthDayLiteral(value) => value.into(),
                                ExpressionTerm::DateLiteral(value) => value.into(),
                                ExpressionTerm::DateTimeLiteral(value) => value.into(),
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }))
                        )
                    }
                    #[cfg(feature = "calendar-ext")]
                    xsd::G_MONTH_DAY => {
                        cast_fn!(|t: ExpressionTerm| Some(ExpressionTerm::GMonthDayLiteral(
                            match t {
                                ExpressionTerm::GMonthDayLiteral(value) => value,
                                ExpressionTerm::DateLiteral(value) => value.into(),
                                ExpressionTerm::DateTimeLiteral(value) => value.into(),
                                ExpressionTerm::StringLiteral(value) => {
                                    match xsd_trim(&value).parse() {
                                        Ok(value) => value,
                                        Err(_) => return february_29(xsd_trim(&value)),
                                    }
                                }
                                _ => return None,
                            }
                        )))
                    }
                    #[cfg(feature = "calendar-ext")]
                    xsd::G_DAY => {
                        cast_fn!(
                            |t: ExpressionTerm| Some(ExpressionTerm::GDayLiteral(match t {
                                ExpressionTerm::GDayLiteral(value) => value,
                                ExpressionTerm::GMonthDayLiteral(value) => value.into(),
                                ExpressionTerm::DateLiteral(value) => value.into(),
                                ExpressionTerm::DateTimeLiteral(value) => value.into(),
                                ExpressionTerm::StringLiteral(value) =>
                                    xsd_trim(&value).parse().ok()?,
                                _ => return None,
                            }))
                        )
                    }
                    _ if context.unknown_function(function_name) => Rc::new(|_| None),
                    _ => {
                        return Err(ExpressionEvaluationError::UnsupportedCustomFunction(
                            function_name.clone(),
                        ));
                    }
                }
            }
        },
    })
}

/// Evaluates an expression and returns an internal term
///
/// Returns None if building such expression implies to convert into an [`ExpressionTerm`] then back.
/// tripletrail: the evaluator of a function argument read by its value: a literal kept as
/// written (`STRDT(..., xsd:long)`, `"01"^^xsd:integer` in the query) as its typed value.
fn build_value_evaluator<'a, C: ExpressionEvaluatorContext<'a>>(
    expression: &Expression,
    context: &mut C,
) -> Result<ExpressionEvaluator<'a, C::Tuple, ExpressionTerm>, ExpressionEvaluationError<C::Error>>
{
    if let Expression::Literal(literal) = expression {
        // Parsed once, not for every row.
        let value = ExpressionTerm::from(Term::from(literal.clone()));
        return Ok(Rc::new(move |_| Some(value.clone())));
    }
    let e = build_expression_evaluator(expression, context)?;
    Ok(Rc::new(move |tuple| Some(e(tuple)?.value())))
}

/// tripletrail: the evaluator of an argument of `STR`, `LANG` and `DATATYPE`: a variable gives
/// the literal as stored, with its datatype and lexical form (other expressions read
/// variables by their value).
pub(crate) fn build_written_evaluator<'a, C: ExpressionEvaluatorContext<'a>>(
    expression: &Expression,
    context: &mut C,
) -> Result<ExpressionEvaluator<'a, C::Tuple, ExpressionTerm>, ExpressionEvaluationError<C::Error>>
{
    if let Expression::Variable(v) = expression {
        let lookup = context.build_variable_lookup(v);
        let externalize = context.build_externalize_written_term();
        return Ok(Rc::new(move |t| externalize(lookup(t)?)));
    }
    build_expression_evaluator(expression, context)
}

/// tripletrail: the evaluator of a `BIND` value: an `IF` or `COALESCE` gives back the term
/// of the branch it picks as [`build_written_evaluator`] reads it, so a stored number keeps the
/// text it was written with (`28.0e0`, `07`), as in Jena, where the evaluator computed it
/// as a value (`"28"^^xsd:double`). Other expressions as [`build_written_evaluator`].
pub(crate) fn build_bound_evaluator<'a, C: ExpressionEvaluatorContext<'a>>(
    expression: &Expression,
    context: &mut C,
) -> Result<ExpressionEvaluator<'a, C::Tuple, ExpressionTerm>, ExpressionEvaluationError<C::Error>>
{
    match expression {
        Expression::If(a, b, c) => {
            let a = build_expression_evaluator(a, context)?;
            let b = build_bound_evaluator(b, context)?;
            let c = build_bound_evaluator(c, context)?;
            Ok(Rc::new(move |tuple| {
                if a(tuple)?.effective_boolean_value()? {
                    b(tuple)
                } else {
                    c(tuple)
                }
            }))
        }
        Expression::Coalesce(l) => {
            let l = l
                .iter()
                .map(|e| build_bound_evaluator(e, context))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Rc::new(move |tuple| {
                for e in &l {
                    if let Some(result) = e(tuple) {
                        return Some(result);
                    }
                }
                None
            }))
        }
        _ => build_written_evaluator(expression, context),
    }
}

pub fn try_build_internal_expression_evaluator<'a, C: ExpressionEvaluatorContext<'a>>(
    expression: &Expression,
    context: &mut C,
) -> Result<Option<ExpressionEvaluator<'a, C::Tuple, C::Term>>, ExpressionEvaluationError<C::Error>>
{
    Ok(Some(match expression {
        Expression::NamedNode(t) => {
            let t = context
                .internalize_named_node(t)
                .map_err(ExpressionEvaluationError::Context)?;
            Rc::new(move |_| Some(t.clone()))
        }
        Expression::Literal(t) => {
            let t = context
                .internalize_literal(t)
                .map_err(ExpressionEvaluationError::Context)?;
            Rc::new(move |_| Some(t.clone()))
        }
        Expression::Variable(v) => Rc::new(context.build_variable_lookup(v)),
        Expression::Coalesce(l) => {
            let Some(l) = l
                .iter()
                .map(|e| try_build_internal_expression_evaluator(e, context))
                .collect::<Result<Option<Vec<_>>, _>>()?
            else {
                return Ok(None);
            };
            Rc::new(move |tuple| {
                for e in &l {
                    if let Some(result) = e(tuple) {
                        return Some(result);
                    }
                }
                None
            })
        }
        Expression::If(a, b, c) => {
            let a = build_value_evaluator(a, context)?;
            let Some(b) = try_build_internal_expression_evaluator(b, context)? else {
                return Ok(None);
            };
            let Some(c) = try_build_internal_expression_evaluator(c, context)? else {
                return Ok(None);
            };
            Rc::new(move |tuple| {
                if a(tuple)?.effective_boolean_value()? {
                    b(tuple)
                } else {
                    c(tuple)
                }
            })
        }
        _ => return Ok(None),
    }))
}

fn build_hash_expression_evaluator<'a, C: ExpressionEvaluatorContext<'a>, H: Digest>(
    parameters: &[Expression],
    context: &mut C,
) -> Result<ExpressionEvaluator<'a, C::Tuple, ExpressionTerm>, ExpressionEvaluationError<C::Error>>
{
    let arg = build_value_evaluator(&parameters[0], context)?;
    Ok(Rc::new(move |tuple| {
        let ExpressionTerm::StringLiteral(input) = arg(tuple)? else {
            return None;
        };
        let hash = hex::encode(H::new().chain_update(input.as_str()).finalize());
        Some(ExpressionTerm::StringLiteral(hash))
    }))
}

#[cfg(feature = "sparql-12")]
type LanguageWithMaybeBaseDirection = (String, Option<BaseDirection>);
#[cfg(not(feature = "sparql-12"))]
type LanguageWithMaybeBaseDirection = String;

#[cfg(feature = "sparql-12")]
fn to_string_and_language(
    term: ExpressionTerm,
) -> Option<(String, Option<LanguageWithMaybeBaseDirection>)> {
    match term {
        ExpressionTerm::StringLiteral(value) => Some((value, None)),
        ExpressionTerm::LangStringLiteral { value, language } => {
            Some((value, Some((language, None))))
        }
        ExpressionTerm::DirLangStringLiteral {
            value,
            language,
            direction,
        } => Some((value, Some((language, Some(direction))))),
        _ => None,
    }
}

#[cfg(not(feature = "sparql-12"))]
fn to_string_and_language(
    term: ExpressionTerm,
) -> Option<(String, Option<LanguageWithMaybeBaseDirection>)> {
    match term {
        ExpressionTerm::StringLiteral(value) => Some((value, None)),
        ExpressionTerm::LangStringLiteral { value, language } => Some((value, Some(language))),
        _ => None,
    }
}

#[cfg(feature = "sparql-12")]
fn build_plain_literal(
    value: String,
    language: Option<LanguageWithMaybeBaseDirection>,
) -> ExpressionTerm {
    if let Some((language, direction)) = language {
        if let Some(direction) = direction {
            ExpressionTerm::DirLangStringLiteral {
                value,
                language,
                direction,
            }
        } else {
            ExpressionTerm::LangStringLiteral { value, language }
        }
    } else {
        ExpressionTerm::StringLiteral(value)
    }
}

#[cfg(not(feature = "sparql-12"))]
fn build_plain_literal(
    value: String,
    language: Option<LanguageWithMaybeBaseDirection>,
) -> ExpressionTerm {
    if let Some(language) = language {
        ExpressionTerm::LangStringLiteral { value, language }
    } else {
        ExpressionTerm::StringLiteral(value)
    }
}

fn to_argument_compatible_strings(
    arg1: ExpressionTerm,
    arg2: ExpressionTerm,
) -> Option<(String, String, Option<LanguageWithMaybeBaseDirection>)> {
    let (value1, language1) = to_string_and_language(arg1)?;
    let (value2, language2) = to_string_and_language(arg2)?;
    (language2.is_none() || language1 == language2).then_some((value1, value2, language1))
}

/// `REPLACE(text, pattern, replacement)` with `regex` (#726): the replacement string as Jena and
/// Fuseki read it (Java's `Matcher.appendReplacement`, the syntax of XPath `fn:replace` and a
/// little more): `$N` is group N, where N is the first digit and each next digit that still
/// names a group of the pattern (`$1x` is group 1 then `x`, `$11` group 11 only if there are
/// eleven groups); `${name}` is a named group; `\` followed by any character is that character
/// (`\$` a dollar, `\\` a backslash); a group that did not take part is empty. A `$` without a
/// group number or name, a group the pattern does not have, or a `\` at the end is an error
/// (`None`), but only when the pattern matches, as in Jena.
pub fn regex_replace<'t>(regex: &Regex, text: &'t str, replacement: &str) -> Option<Cow<'t, str>> {
    regex_replace_within(regex, text, replacement, &|_| true)
}

/// tripletrail: whether a query may have a value of `bytes` ([`crate::CancellationToken`]).
fn fits(token: Option<&crate::CancellationToken>, bytes: usize) -> bool {
    token.is_none_or(|token| token.fits(bytes))
}

fn replace<'t>(
    token: Option<&crate::CancellationToken>,
    regex: &Regex,
    text: &'t str,
    replacement: &str,
) -> Option<Cow<'t, str>> {
    regex_replace_within(regex, text, replacement, &|bytes| fits(token, bytes))
}

/// tripletrail: the bytes of `text` percent-encoded by `ENCODE_FOR_URI`.
fn encoded_len(text: &str) -> usize {
    text.bytes()
        .map(|c| match c {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => 1,
            _ => 3,
        })
        .sum()
}

/// [`regex_replace`], which stops with `None` once `fits` says that a result of so many bytes
/// is too long: every match may put the whole text, or a long replacement, in the result.
pub fn regex_replace_within<'t>(
    regex: &Regex,
    text: &'t str,
    replacement: &str,
    fits: &dyn Fn(usize) -> bool,
) -> Option<Cow<'t, str>> {
    let mut matches = regex.captures_iter(text).peekable();
    if matches.peek().is_none() {
        return Some(Cow::Borrowed(text));
    }
    let pieces = parse_replacement(regex, replacement)?;
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for captures in matches {
        let whole = captures.get(0)?;
        out.push_str(&text[last..whole.start()]);
        for piece in &pieces {
            let piece = match piece {
                ReplacementPiece::Text(t) => t.as_str(),
                ReplacementPiece::Group(g) => captures.get(*g).map_or("", |m| m.as_str()),
            };
            fits(out.len() + piece.len()).then_some(())?;
            out.push_str(piece);
        }
        last = whole.end();
    }
    out.push_str(&text[last..]);
    Some(Cow::Owned(out))
}

enum ReplacementPiece {
    Text(String),
    Group(usize),
}

/// The pieces of a replacement string, read as Java's `Matcher.appendReplacement` reads it.
fn parse_replacement(regex: &Regex, replacement: &str) -> Option<Vec<ReplacementPiece>> {
    let groups = regex.captures_len() - 1;
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => text.push(chars.next()?),
            '$' => {
                let group = if chars.peek() == Some(&'{') {
                    chars.next();
                    let mut name = String::new();
                    loop {
                        match chars.next()? {
                            '}' => break,
                            c if c.is_ascii_alphanumeric() => name.push(c),
                            _ => return None,
                        }
                    }
                    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
                        return None;
                    }
                    regex.capture_names().position(|n| n == Some(name.as_str()))?
                } else {
                    let mut group = usize::try_from(chars.next()?.to_digit(10)?).ok()?;
                    while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                        let longer = group * 10 + usize::try_from(digit).ok()?;
                        if longer > groups {
                            break;
                        }
                        group = longer;
                        chars.next();
                    }
                    if group > groups {
                        return None;
                    }
                    group
                };
                if !text.is_empty() {
                    pieces.push(ReplacementPiece::Text(std::mem::take(&mut text)));
                }
                pieces.push(ReplacementPiece::Group(group));
            }
            c => text.push(c),
        }
    }
    if !text.is_empty() {
        pieces.push(ReplacementPiece::Text(text));
    }
    Some(pieces)
}

/// tripletrail: the patterns of a `REGEX` or `REPLACE` that has one for each row. It keeps the one
/// of the row before, as many rows may have the same.
#[derive(Default)]
struct RowPatterns {
    last: std::cell::RefCell<Option<LastPattern>>,
    /// The bytes of the largest so far, which are counted against the query's memory.
    counted: std::cell::Cell<usize>,
}

struct LastPattern {
    pattern: String,
    flags: Option<String>,
    regex: Option<QueryPattern>,
}

impl RowPatterns {
    /// `None` too when the query is to stop: rows are looked at many at a time, and a pattern
    /// may take as long as all of them.
    fn get(
        &self,
        pattern: &str,
        flags: Option<&str>,
        token: Option<&crate::CancellationToken>,
    ) -> Option<QueryPattern> {
        let mut last = self.last.borrow_mut();
        if let Some(l) = &*last
            && l.pattern == pattern
            && l.flags.as_deref() == flags
        {
            return l.regex.clone();
        }
        let regex = if let Some(token) = token {
            if token.is_cancelled() {
                return None;
            }
            token.pattern(pattern, flags).map(|(regex, bytes)| {
                let counted = self.counted.get();
                if bytes > counted {
                    token.keep_bytes(bytes - counted);
                    self.counted.set(bytes);
                }
                regex
            })
        } else {
            compile_pattern(pattern, flags).ok().map(Into::into)
        };
        *last = Some(LastPattern {
            pattern: pattern.to_owned(),
            flags: flags.map(ToOwned::to_owned),
            regex: regex.clone(),
        });
        regex
    }
}

/// tripletrail (#2608): the regular expression to match `text`; `None` when that may take too long,
/// which ends the query.
fn matching<'a>(
    pattern: &'a QueryPattern,
    text: &str,
    token: Option<&crate::CancellationToken>,
) -> Option<&'a Regex> {
    pattern
        .matching(text)
        .map_err(|why| token.map(|t| t.pattern_too_large(why)))
        .ok()
}

fn compile_static_pattern_if_exists(
    pattern: &Expression,
    options: Option<&Expression>,
    token: Option<&crate::CancellationToken>,
) -> Option<QueryPattern> {
    let static_pattern = if let Expression::Literal(pattern) = pattern {
        (pattern.datatype() == xsd::STRING).then(|| pattern.value())
    } else {
        None
    };
    let static_options = if let Some(options) = options {
        if let Expression::Literal(options) = options {
            (options.datatype() == xsd::STRING).then(|| Some(options.value()))
        } else {
            None
        }
    } else {
        Some(None)
    };
    if let (Some(static_pattern), Some(static_options)) = (static_pattern, static_options) {
        // tripletrail: it is kept until the query ends, and counts against its memory.
        let Some(token) = token else {
            return compile_pattern(static_pattern, static_options)
                .ok()
                .map(Into::into);
        };
        let (regex, bytes) = token.pattern(static_pattern, static_options)?;
        token.keep_bytes(bytes);
        Some(regex)
    } else {
        None
    }
}

/// Equality operator (=)
/// tripletrail: two dates or times are equal when they compare as equal. When one has a timezone
/// and the other has none and they are less than 14 hours apart, the comparison is
/// indeterminate, so `=` and `!=` are errors (W3C open-world date-2). Upstream's `==` gave false.
fn temporal_equals(order: Option<Ordering>) -> Option<bool> {
    if order.is_none() {
        undecided_times(); // tripletrail (#2241)
    }
    order.map(|o| o == Ordering::Equal)
}

fn equals(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<bool> {
    // tripletrail: literals kept as written compare by value.
    let (a, b) = (a.value_ref(), b.value_ref());
    let (a, b) = (a.as_ref(), b.as_ref());
    if is_big(a) || is_big(b) {
        return if as_double(a).is_some() && as_double(b).is_some() {
            Some(cmp_big_integers(a, b) == Some(Ordering::Equal))
        } else {
            let unknown = |t: &_| matches!(t, ExpressionTerm::OtherTypedLiteral { .. });
            (!unknown(a) && !unknown(b)).then_some(false)
        };
    }
    match a {
        ExpressionTerm::BigIntegerLiteral(_) => None, // Compared above.
        ExpressionTerm::NamedNode(_)
        | ExpressionTerm::BlankNode(_)
        | ExpressionTerm::LangStringLiteral { .. } => Some(a == b),
        #[cfg(feature = "sparql-12")]
        ExpressionTerm::DirLangStringLiteral { .. } => Some(a == b),
        ExpressionTerm::StringLiteral(a) => match b {
            ExpressionTerm::StringLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::OtherTypedLiteral { .. } => match b {
            ExpressionTerm::OtherTypedLiteral { .. } if a == b => Some(true),
            ExpressionTerm::NamedNode(_)
            | ExpressionTerm::BlankNode(_)
            | ExpressionTerm::LangStringLiteral { .. } => Some(false),
            #[cfg(feature = "sparql-12")]
            ExpressionTerm::DirLangStringLiteral { .. } => Some(false),
            #[cfg(feature = "sparql-12")]
            ExpressionTerm::Triple(_) => Some(false),
            _ => None,
        },
        ExpressionTerm::BooleanLiteral(a) => match b {
            ExpressionTerm::BooleanLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::FloatLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Some(a == b),
            ExpressionTerm::DoubleLiteral(b) => Some(Double::from(*a) == *b),
            ExpressionTerm::IntegerLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::DecimalLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::DoubleLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::DoubleLiteral(b) => Some(a == b),
            ExpressionTerm::IntegerLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::DecimalLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::IntegerLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Some(Float::from(*a) == *b),
            ExpressionTerm::DoubleLiteral(b) => Some(Double::from(*a) == *b),
            ExpressionTerm::IntegerLiteral(b) => Some(a == b),
            ExpressionTerm::DecimalLiteral(b) => Some(Decimal::from(*a) == *b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::DecimalLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Some(Float::from(*a) == *b),
            ExpressionTerm::DoubleLiteral(b) => Some(Double::from(*a) == *b),
            ExpressionTerm::IntegerLiteral(b) => Some(*a == (*b).into()),
            ExpressionTerm::DecimalLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        ExpressionTerm::DateTimeLiteral(a) => match b {
            ExpressionTerm::DateTimeLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::TimeLiteral(a) => match b {
            ExpressionTerm::TimeLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DateLiteral(a) => match b {
            ExpressionTerm::DateLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GYearMonthLiteral(a) => match b {
            ExpressionTerm::GYearMonthLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GYearLiteral(a) => match b {
            ExpressionTerm::GYearLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GMonthDayLiteral(a) => match b {
            ExpressionTerm::GMonthDayLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GDayLiteral(a) => match b {
            ExpressionTerm::GDayLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GMonthLiteral(a) => match b {
            ExpressionTerm::GMonthLiteral(b) => temporal_equals(a.partial_cmp(b)),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => Some(a == b),
            ExpressionTerm::YearMonthDurationLiteral(b) => Some(a == b),
            ExpressionTerm::DayTimeDurationLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::YearMonthDurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => Some(a == b),
            ExpressionTerm::YearMonthDurationLiteral(b) => Some(a == b),
            ExpressionTerm::DayTimeDurationLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DayTimeDurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => Some(a == b),
            ExpressionTerm::YearMonthDurationLiteral(b) => Some(a == b),
            ExpressionTerm::DayTimeDurationLiteral(b) => Some(a == b),
            ExpressionTerm::OtherTypedLiteral { .. } => None,
            _ => Some(false),
        },
        #[cfg(feature = "sparql-12")]
        ExpressionTerm::Triple(a) => {
            if let ExpressionTerm::Triple(b) = b {
                triple_equals(a, b)
            } else {
                Some(false)
            }
        }
    }
}

#[cfg(feature = "sparql-12")]
fn triple_equals(a: &ExpressionTriple, b: &ExpressionTriple) -> Option<bool> {
    // tripletrail: the objects are kept as written, and compared by value (#2576).
    Some(
        a.subject == b.subject
            && a.predicate == b.predicate
            && equals(&a.object.value_ref(), &b.object.value_ref())?,
    )
}

fn is_big(t: &ExpressionTerm) -> bool {
    matches!(t, ExpressionTerm::BigIntegerLiteral(_))
}

/// tripletrail: a number as a double; `None` for another term.
pub(crate) fn as_double(t: &ExpressionTerm) -> Option<f64> {
    Some(match t {
        ExpressionTerm::IntegerLiteral(v) => Double::from(*v).into(),
        ExpressionTerm::BigIntegerLiteral(v) => *v as f64,
        ExpressionTerm::DecimalLiteral(v) => Double::from(*v).into(),
        ExpressionTerm::FloatLiteral(v) => Double::from(*v).into(),
        ExpressionTerm::DoubleLiteral(v) => (*v).into(),
        _ => return None,
    })
}

/// tripletrail (#2072): an integer of 128 bits as a decimal, whose largest whole number is
/// about 1.7 × 10^20.
pub(crate) fn big_to_decimal(value: i128) -> Option<Decimal> {
    Decimal::new(value, 0).ok()
}

/// tripletrail (#2072): an operation on integers of 64 bits, with 128 bits for a result that
/// doesn't fit.
pub(crate) fn integer_operation(
    a: Integer,
    b: Integer,
    short: fn(Integer, Integer) -> Option<Integer>,
    long: fn(i128, i128) -> Option<i128>,
) -> Option<ExpressionTerm> {
    short(a, b).map_or_else(
        || long(i64::from(a).into(), i64::from(b).into()).map(ExpressionTerm::integer),
        |v| Some(ExpressionTerm::IntegerLiteral(v)),
    )
}

/// tripletrail (#2072): the order of two numbers of which one at least is a
/// [`ExpressionTerm::BigIntegerLiteral`]: exact with integers and decimals, and as doubles or
/// floats with those. `None` for other terms, and with `NaN`.
fn cmp_big_integers(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<Ordering> {
    use ExpressionTerm as T;
    let integer = |t: &T| match t {
        T::IntegerLiteral(v) => Some(i128::from(i64::from(*v))),
        T::BigIntegerLiteral(v) => Some(*v),
        _ => None,
    };
    match (a, b) {
        (T::BigIntegerLiteral(a), T::FloatLiteral(b)) => (*a as f32).partial_cmp(&f32::from(*b)),
        (T::FloatLiteral(a), T::BigIntegerLiteral(b)) => f32::from(*a).partial_cmp(&(*b as f32)),
        // An integer that no decimal reaches is beyond every decimal, on its side of zero.
        (T::BigIntegerLiteral(a), T::DecimalLiteral(b)) => {
            Some(big_to_decimal(*a).map_or(a.cmp(&0), |a| a.cmp(b)))
        }
        (T::DecimalLiteral(_), T::BigIntegerLiteral(_)) => {
            cmp_big_integers(b, a).map(Ordering::reverse)
        }
        _ => match (integer(a), integer(b)) {
            (Some(a), Some(b)) => Some(a.cmp(&b)),
            _ => as_double(a)?.partial_cmp(&as_double(b)?),
        },
    }
}

/// tripletrail (#2074): `<`, `>`, `<=` and `>=`. A comparison of numbers with `NaN` is false, as
/// in XPath and Jena, not an error.
fn compare(a: &ExpressionTerm, b: &ExpressionTerm, test: fn(Ordering) -> bool) -> Option<bool> {
    let nan = |t: &ExpressionTerm| match t {
        ExpressionTerm::FloatLiteral(v) => v.is_nan(),
        ExpressionTerm::DoubleLiteral(v) => v.is_nan(),
        _ => false,
    };
    if (nan(a) || nan(b)) && as_double(a).is_some() && as_double(b).is_some() {
        return Some(false);
    }
    let order = partial_cmp(a, b);
    // tripletrail (#2241): two values of one temporal type have an order, except when only one of
    // them has a timezone.
    if order.is_none() {
        let (a, b) = (a.value_ref(), b.value_ref());
        if is_temporal(a.as_ref())
            && std::mem::discriminant(a.as_ref()) == std::mem::discriminant(b.as_ref())
        {
            undecided_times();
        }
    }
    order.map(test)
}

fn is_temporal(t: &ExpressionTerm) -> bool {
    match t {
        ExpressionTerm::DateTimeLiteral(_) => true,
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DateLiteral(_) | ExpressionTerm::TimeLiteral(_) => true,
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GYearMonthLiteral(_)
        | ExpressionTerm::GYearLiteral(_)
        | ExpressionTerm::GMonthDayLiteral(_)
        | ExpressionTerm::GDayLiteral(_)
        | ExpressionTerm::GMonthLiteral(_) => true,
        _ => false,
    }
}

/// Comparison for <, >, <= and >= operators
fn partial_cmp(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<Ordering> {
    if a == b {
        return Some(Ordering::Equal);
    }
    #[cfg(feature = "sparql-12")]
    if let ExpressionTerm::Triple(a) = a {
        return if let ExpressionTerm::Triple(b) = b {
            partial_cmp_triples(a, b)
        } else {
            None
        };
    }
    partial_cmp_literals(a, b)
}

/// tripletrail (#78): [`partial_cmp_literals`] for sorting (`ORDER BY`, `MIN`, `MAX`), where
/// an order must be total or the sort panics. Two values XSD leaves undetermined compare as
/// F&O compares them, with an implicit timezone of UTC (Jena's `compareDateTimeFO`): a
/// date, time or dateTime without a timezone is read as UTC; values then at the same instant,
/// such as `2020-01-01T00:00:00` and `2020-01-01T00:00:00Z`, are ordered by their lexical
/// forms, as Jena orders terms of equal value. `NaN` sorts
/// after every other number. Everything else as [`partial_cmp_literals`].
pub fn order_cmp_literals(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<Ordering> {
    let (va, vb) = (a.value_ref(), b.value_ref());
    let lexical = || {
        let (Term::Literal(x), Term::Literal(y)) = (Term::from(a.clone()), Term::from(b.clone()))
        else {
            return Ordering::Equal;
        };
        x.value().cmp(y.value())
    };
    macro_rules! implicit_utc {
        ($t:ty, $x:expr, $y:expr) => {{
            // A value without a timezone, read as UTC.
            let utc = |v: &$t| -> Option<$t> {
                if v.timezone_offset().is_none() {
                    v.adjust(Some(oxsdatatypes::TimezoneOffset::UTC))
                } else {
                    Some(*v)
                }
            };
            match (utc($x), utc($y)) {
                (Some(x), Some(y)) => x.partial_cmp(&y).map(|o| o.then_with(lexical)),
                _ => Some(lexical()),
            }
        }};
    }
    let nan = |t: &ExpressionTerm| match t {
        ExpressionTerm::FloatLiteral(f) => Some(f.is_nan()),
        ExpressionTerm::DoubleLiteral(d) => Some(d.is_nan()),
        ExpressionTerm::IntegerLiteral(_)
        | ExpressionTerm::BigIntegerLiteral(_)
        | ExpressionTerm::DecimalLiteral(_) => Some(false),
        _ => None,
    };
    match (va.as_ref(), vb.as_ref()) {
        (ExpressionTerm::DateTimeLiteral(x), ExpressionTerm::DateTimeLiteral(y)) => {
            implicit_utc!(DateTime, x, y)
        }
        #[cfg(feature = "sep-0002")]
        (ExpressionTerm::DateLiteral(x), ExpressionTerm::DateLiteral(y)) => {
            implicit_utc!(Date, x, y)
        }
        #[cfg(feature = "sep-0002")]
        (ExpressionTerm::TimeLiteral(x), ExpressionTerm::TimeLiteral(y)) => {
            implicit_utc!(Time, x, y)
        }
        #[cfg(feature = "calendar-ext")]
        (ExpressionTerm::GYearLiteral(x), ExpressionTerm::GYearLiteral(y)) => {
            implicit_utc!(oxsdatatypes::GYear, x, y)
        }
        #[cfg(feature = "calendar-ext")]
        (ExpressionTerm::GYearMonthLiteral(x), ExpressionTerm::GYearMonthLiteral(y)) => {
            implicit_utc!(oxsdatatypes::GYearMonth, x, y)
        }
        #[cfg(feature = "calendar-ext")]
        (ExpressionTerm::GMonthLiteral(x), ExpressionTerm::GMonthLiteral(y)) => {
            implicit_utc!(oxsdatatypes::GMonth, x, y)
        }
        #[cfg(feature = "calendar-ext")]
        (ExpressionTerm::GMonthDayLiteral(x), ExpressionTerm::GMonthDayLiteral(y)) => {
            implicit_utc!(oxsdatatypes::GMonthDay, x, y)
        }
        #[cfg(feature = "calendar-ext")]
        (ExpressionTerm::GDayLiteral(x), ExpressionTerm::GDayLiteral(y)) => {
            implicit_utc!(oxsdatatypes::GDay, x, y)
        }
        (x, y) => match (nan(x), nan(y)) {
            (Some(true), Some(true)) => Some(Ordering::Equal),
            (Some(true), Some(false)) => Some(Ordering::Greater),
            (Some(false), Some(true)) => Some(Ordering::Less),
            _ => partial_cmp_literals(x, y),
        },
    }
}

pub fn partial_cmp_literals(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<Ordering> {
    // tripletrail: literals kept as written compare by value.
    let (a, b) = (a.value_ref(), b.value_ref());
    let (a, b) = (a.as_ref(), b.as_ref());
    if is_big(a) || is_big(b) {
        return cmp_big_integers(a, b);
    }
    match a {
        ExpressionTerm::StringLiteral(a) => {
            if let ExpressionTerm::StringLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        ExpressionTerm::LangStringLiteral {
            value: va,
            language: la,
        } => {
            if let ExpressionTerm::LangStringLiteral {
                value: vb,
                language: lb,
            } = b
            {
                if la == lb { va.partial_cmp(vb) } else { None }
            } else {
                None
            }
        }
        #[cfg(feature = "sparql-12")]
        ExpressionTerm::DirLangStringLiteral {
            value: va,
            language: la,
            direction: da,
        } => {
            if let ExpressionTerm::DirLangStringLiteral {
                value: vb,
                language: lb,
                direction: db,
            } = b
            {
                if la == lb && da == db {
                    va.partial_cmp(vb)
                } else {
                    None
                }
            } else {
                None
            }
        }
        // tripletrail: op:boolean-less-than and op:boolean-greater-than are in the SPARQL operator
        // table, false before true (#1272).
        ExpressionTerm::BooleanLiteral(a) => match b {
            ExpressionTerm::BooleanLiteral(b) => a.partial_cmp(b),
            _ => None,
        },
        ExpressionTerm::FloatLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::DoubleLiteral(b) => Double::from(*a).partial_cmp(b),
            ExpressionTerm::IntegerLiteral(b) => a.partial_cmp(&Float::from(*b)),
            ExpressionTerm::DecimalLiteral(b) => a.partial_cmp(&(*b).into()),
            _ => None,
        },
        ExpressionTerm::DoubleLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => a.partial_cmp(&(*b).into()),
            ExpressionTerm::DoubleLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::IntegerLiteral(b) => a.partial_cmp(&Double::from(*b)),
            ExpressionTerm::DecimalLiteral(b) => a.partial_cmp(&(*b).into()),
            _ => None,
        },
        ExpressionTerm::IntegerLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Float::from(*a).partial_cmp(b),
            ExpressionTerm::DoubleLiteral(b) => Double::from(*a).partial_cmp(b),
            ExpressionTerm::IntegerLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::DecimalLiteral(b) => Decimal::from(*a).partial_cmp(b),
            _ => None,
        },
        ExpressionTerm::DecimalLiteral(a) => match b {
            ExpressionTerm::FloatLiteral(b) => Float::from(*a).partial_cmp(b),
            ExpressionTerm::DoubleLiteral(b) => Double::from(*a).partial_cmp(b),
            ExpressionTerm::IntegerLiteral(b) => a.partial_cmp(&Decimal::from(*b)),
            ExpressionTerm::DecimalLiteral(b) => a.partial_cmp(b),
            _ => None,
        },
        ExpressionTerm::DateTimeLiteral(a) => {
            if let ExpressionTerm::DateTimeLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::TimeLiteral(a) => {
            if let ExpressionTerm::TimeLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DateLiteral(a) => {
            if let ExpressionTerm::DateLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GYearMonthLiteral(a) => {
            if let ExpressionTerm::GYearMonthLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GYearLiteral(a) => {
            if let ExpressionTerm::GYearLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GMonthDayLiteral(a) => {
            if let ExpressionTerm::GMonthDayLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GDayLiteral(a) => {
            if let ExpressionTerm::GDayLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "calendar-ext")]
        ExpressionTerm::GMonthLiteral(a) => {
            if let ExpressionTerm::GMonthLiteral(b) = b {
                a.partial_cmp(b)
            } else {
                None
            }
        }
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::YearMonthDurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::DayTimeDurationLiteral(b) => a.partial_cmp(b),
            _ => None,
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::YearMonthDurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::YearMonthDurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::DayTimeDurationLiteral(b) => a.partial_cmp(b),
            _ => None,
        },
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DayTimeDurationLiteral(a) => match b {
            ExpressionTerm::DurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::YearMonthDurationLiteral(b) => a.partial_cmp(b),
            ExpressionTerm::DayTimeDurationLiteral(b) => a.partial_cmp(b),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(feature = "sparql-12")]
fn partial_cmp_triples(a: &ExpressionTriple, b: &ExpressionTriple) -> Option<Ordering> {
    // We compare subjects
    match (&a.subject, &b.subject) {
        (NamedOrBlankNode::NamedNode(a), NamedOrBlankNode::NamedNode(b)) => {
            if a != b {
                return None;
            }
        }
        (NamedOrBlankNode::BlankNode(a), NamedOrBlankNode::BlankNode(b)) => {
            if a != b {
                return None;
            }
        }
        _ => return None,
    }
    if a.predicate != b.predicate {
        return None;
    }
    partial_cmp(&a.object.value_ref(), &b.object.value_ref())
}

pub enum NumericBinaryOperands {
    Float(Float, Float),
    Double(Double, Double),
    Integer(Integer, Integer),
    /// tripletrail (#2072): two integers of which one at least is outside 64 bits.
    BigInteger(i128, i128),
    Decimal(Decimal, Decimal),
    #[cfg(feature = "sep-0002")]
    Duration(Duration, Duration),
    #[cfg(feature = "sep-0002")]
    YearMonthDuration(YearMonthDuration, YearMonthDuration),
    #[cfg(feature = "sep-0002")]
    DayTimeDuration(DayTimeDuration, DayTimeDuration),
    #[cfg(feature = "sep-0002")]
    DateTime(DateTime, DateTime),
    #[cfg(feature = "sep-0002")]
    Time(Time, Time),
    #[cfg(feature = "sep-0002")]
    Date(Date, Date),
    #[cfg(feature = "sep-0002")]
    DateTimeDuration(DateTime, Duration),
    #[cfg(feature = "sep-0002")]
    DateTimeYearMonthDuration(DateTime, YearMonthDuration),
    #[cfg(feature = "sep-0002")]
    DateTimeDayTimeDuration(DateTime, DayTimeDuration),
    #[cfg(feature = "sep-0002")]
    DateDuration(Date, Duration),
    #[cfg(feature = "sep-0002")]
    DateYearMonthDuration(Date, YearMonthDuration),
    #[cfg(feature = "sep-0002")]
    DateDayTimeDuration(Date, DayTimeDuration),
    #[cfg(feature = "sep-0002")]
    TimeDuration(Time, Duration),
    #[cfg(feature = "sep-0002")]
    TimeDayTimeDuration(Time, DayTimeDuration),
}

impl NumericBinaryOperands {
    pub fn new(a: ExpressionTerm, b: ExpressionTerm) -> Option<Self> {
        use ExpressionTerm as T;
        // tripletrail: literals kept as written compute with their value.
        match (a.value(), b.value()) {
            // An integer outside 64 bits: with a decimal as a decimal, with a float or a double
            // as one of those (#2072).
            (T::BigIntegerLiteral(v1), T::BigIntegerLiteral(v2)) => Some(Self::BigInteger(v1, v2)),
            (T::BigIntegerLiteral(v1), T::IntegerLiteral(v2)) => {
                Some(Self::BigInteger(v1, i64::from(v2).into()))
            }
            (T::IntegerLiteral(v1), T::BigIntegerLiteral(v2)) => {
                Some(Self::BigInteger(i64::from(v1).into(), v2))
            }
            (T::BigIntegerLiteral(v1), T::DecimalLiteral(v2)) => {
                Some(Self::Decimal(big_to_decimal(v1)?, v2))
            }
            (T::DecimalLiteral(v1), T::BigIntegerLiteral(v2)) => {
                Some(Self::Decimal(v1, big_to_decimal(v2)?))
            }
            (T::BigIntegerLiteral(v1), T::FloatLiteral(v2)) => {
                Some(Self::Float((v1 as f32).into(), v2))
            }
            (T::FloatLiteral(v1), T::BigIntegerLiteral(v2)) => {
                Some(Self::Float(v1, (v2 as f32).into()))
            }
            (T::BigIntegerLiteral(v1), T::DoubleLiteral(v2)) => {
                Some(Self::Double((v1 as f64).into(), v2))
            }
            (T::DoubleLiteral(v1), T::BigIntegerLiteral(v2)) => {
                Some(Self::Double(v1, (v2 as f64).into()))
            }
            (ExpressionTerm::FloatLiteral(v1), ExpressionTerm::FloatLiteral(v2)) => {
                Some(Self::Float(v1, v2))
            }
            (ExpressionTerm::FloatLiteral(v1), ExpressionTerm::DoubleLiteral(v2)) => {
                Some(Self::Double(v1.into(), v2))
            }
            (ExpressionTerm::FloatLiteral(v1), ExpressionTerm::IntegerLiteral(v2)) => {
                Some(Self::Float(v1, v2.into()))
            }
            (ExpressionTerm::FloatLiteral(v1), ExpressionTerm::DecimalLiteral(v2)) => {
                Some(Self::Float(v1, v2.into()))
            }
            (ExpressionTerm::DoubleLiteral(v1), ExpressionTerm::FloatLiteral(v2)) => {
                Some(Self::Double(v1, v2.into()))
            }
            (ExpressionTerm::DoubleLiteral(v1), ExpressionTerm::DoubleLiteral(v2)) => {
                Some(Self::Double(v1, v2))
            }
            (ExpressionTerm::DoubleLiteral(v1), ExpressionTerm::IntegerLiteral(v2)) => {
                Some(Self::Double(v1, v2.into()))
            }
            (ExpressionTerm::DoubleLiteral(v1), ExpressionTerm::DecimalLiteral(v2)) => {
                Some(Self::Double(v1, v2.into()))
            }
            (ExpressionTerm::IntegerLiteral(v1), ExpressionTerm::FloatLiteral(v2)) => {
                Some(Self::Float(v1.into(), v2))
            }
            (ExpressionTerm::IntegerLiteral(v1), ExpressionTerm::DoubleLiteral(v2)) => {
                Some(Self::Double(v1.into(), v2))
            }
            (ExpressionTerm::IntegerLiteral(v1), ExpressionTerm::IntegerLiteral(v2)) => {
                Some(Self::Integer(v1, v2))
            }
            (ExpressionTerm::IntegerLiteral(v1), ExpressionTerm::DecimalLiteral(v2)) => {
                Some(Self::Decimal(v1.into(), v2))
            }
            (ExpressionTerm::DecimalLiteral(v1), ExpressionTerm::FloatLiteral(v2)) => {
                Some(Self::Float(v1.into(), v2))
            }
            (ExpressionTerm::DecimalLiteral(v1), ExpressionTerm::DoubleLiteral(v2)) => {
                Some(Self::Double(v1.into(), v2))
            }
            (ExpressionTerm::DecimalLiteral(v1), ExpressionTerm::IntegerLiteral(v2)) => {
                Some(Self::Decimal(v1, v2.into()))
            }
            (ExpressionTerm::DecimalLiteral(v1), ExpressionTerm::DecimalLiteral(v2)) => {
                Some(Self::Decimal(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DurationLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::Duration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DurationLiteral(v1), ExpressionTerm::YearMonthDurationLiteral(v2)) => {
                Some(Self::Duration(v1, v2.into()))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DurationLiteral(v1), ExpressionTerm::DayTimeDurationLiteral(v2)) => {
                Some(Self::Duration(v1, v2.into()))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::YearMonthDurationLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::Duration(v1.into(), v2))
            }
            #[cfg(feature = "sep-0002")]
            (
                ExpressionTerm::YearMonthDurationLiteral(v1),
                ExpressionTerm::YearMonthDurationLiteral(v2),
            ) => Some(Self::YearMonthDuration(v1, v2)),
            #[cfg(feature = "sep-0002")]
            (
                ExpressionTerm::YearMonthDurationLiteral(v1),
                ExpressionTerm::DayTimeDurationLiteral(v2),
            ) => Some(Self::Duration(v1.into(), v2.into())),
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DayTimeDurationLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::Duration(v1.into(), v2))
            }
            #[cfg(feature = "sep-0002")]
            (
                ExpressionTerm::DayTimeDurationLiteral(v1),
                ExpressionTerm::YearMonthDurationLiteral(v2),
            ) => Some(Self::Duration(v1.into(), v2.into())),
            #[cfg(feature = "sep-0002")]
            (
                ExpressionTerm::DayTimeDurationLiteral(v1),
                ExpressionTerm::DayTimeDurationLiteral(v2),
            ) => Some(Self::DayTimeDuration(v1, v2)),
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateTimeLiteral(v1), ExpressionTerm::DateTimeLiteral(v2)) => {
                Some(Self::DateTime(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateLiteral(v1), ExpressionTerm::DateLiteral(v2)) => {
                Some(Self::Date(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::TimeLiteral(v1), ExpressionTerm::TimeLiteral(v2)) => {
                Some(Self::Time(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateTimeLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::DateTimeDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateTimeLiteral(v1), ExpressionTerm::YearMonthDurationLiteral(v2)) => {
                Some(Self::DateTimeYearMonthDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateTimeLiteral(v1), ExpressionTerm::DayTimeDurationLiteral(v2)) => {
                Some(Self::DateTimeDayTimeDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::DateDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateLiteral(v1), ExpressionTerm::YearMonthDurationLiteral(v2)) => {
                Some(Self::DateYearMonthDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::DateLiteral(v1), ExpressionTerm::DayTimeDurationLiteral(v2)) => {
                Some(Self::DateDayTimeDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::TimeLiteral(v1), ExpressionTerm::DurationLiteral(v2)) => {
                Some(Self::TimeDuration(v1, v2))
            }
            #[cfg(feature = "sep-0002")]
            (ExpressionTerm::TimeLiteral(v1), ExpressionTerm::DayTimeDurationLiteral(v2)) => {
                Some(Self::TimeDayTimeDuration(v1, v2))
            }
            _ => None,
        }
    }
}

struct ZipLongest<T1, T2, I1: Iterator<Item = T1>, I2: Iterator<Item = T2>> {
    a: I1,
    b: I2,
}

impl<T1, T2, I1: Iterator<Item = T1>, I2: Iterator<Item = T2>> ZipLongest<T1, T2, I1, I2> {
    fn new(a: I1, b: I2) -> Self {
        Self { a, b }
    }
}

impl<T1, T2, I1: Iterator<Item = T1>, I2: Iterator<Item = T2>> Iterator
    for ZipLongest<T1, T2, I1, I2>
{
    type Item = (Option<T1>, Option<T2>);

    fn next(&mut self) -> Option<Self::Item> {
        match (self.a.next(), self.b.next()) {
            (None, None) => None,
            r => Some(r),
        }
    }
}

fn generate_uuid(buffer: &mut String) {
    let mut uuid = random::<u128>().to_le_bytes();
    uuid[6] = (uuid[6] & 0x0F) | 0x40;
    uuid[8] = (uuid[8] & 0x3F) | 0x80;

    write_hexa_bytes(&uuid[0..4], buffer);
    buffer.push('-');
    write_hexa_bytes(&uuid[4..6], buffer);
    buffer.push('-');
    write_hexa_bytes(&uuid[6..8], buffer);
    buffer.push('-');
    write_hexa_bytes(&uuid[8..10], buffer);
    buffer.push('-');
    write_hexa_bytes(&uuid[10..16], buffer);
}

fn write_hexa_bytes(bytes: &[u8], buffer: &mut String) {
    for b in bytes {
        let high = b / 16;
        buffer.push(char::from(if high < 10 {
            b'0' + high
        } else {
            b'a' + (high - 10)
        }));
        let low = b % 16;
        buffer.push(char::from(if low < 10 {
            b'0' + low
        } else {
            b'a' + (low - 10)
        }));
    }
}

fn substring(source_string: &str, start: i64, length: Option<i64>) -> Option<&str> {
    // We make start and end zero-based
    let start = start.checked_sub(1)?;
    let end = if let Some(length) = length {
        Some(start.checked_add(length)?)
    } else {
        None
    };
    let mut start_position = None;
    // We want to slice on char indices, not byte indices
    for (position, (byte_position, _)) in source_string.char_indices().enumerate() {
        let position = i64::try_from(position).ok()?;
        if start <= position && end.is_none_or(|end| position < end) {
            start_position.get_or_insert(byte_position);
        } else if let Some(start_position) = start_position {
            return Some(&source_string[start_position..byte_position]);
        }
    }
    Some(start_position.map_or("", |start_position| &source_string[start_position..]))
}

/// tripletrail (#2074): `fn:substring` with numbers that are not integers: the characters from
/// `round(start)`, before `round(start) + round(length)`. None with `NaN`.
fn substring_rounded(source: &str, start: f64, length: f64) -> &str {
    let round = |v: f64| (v + 0.5).floor();
    let (start, end) = (round(start), round(start) + round(length));
    let mut position = 0.0;
    let mut range = None;
    for (at, c) in source.char_indices() {
        position += 1.0;
        if position >= start && position < end {
            range = Some((range.map_or(at, |(from, _)| from), at + c.len_utf8()));
        }
    }
    range.map_or("", |(from, to)| &source[from..to])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substr_rounds() {
        assert_eq!(substring_rounded("12345", 1.5, 2.6), "234");
        assert_eq!(substring_rounded("12345", 0.0, 3.0), "12");
        assert_eq!(substring_rounded("12345", f64::NAN, 3.0), "");
        assert_eq!(substring_rounded("12345", 1.0, f64::NAN), "");
        assert_eq!(substring_rounded("12345", -42.0, f64::INFINITY), "12345");
        let all = substring_rounded("12345", f64::NEG_INFINITY, f64::INFINITY);
        assert_eq!(all, "");
        assert_eq!(substring_rounded("a\u{e9}z", 1.5, 1.4), "\u{e9}");
    }

    #[test]
    fn substr() {
        assert_eq!(substring("motor car", 6, None), Some(" car"));
        assert_eq!(substring("metadata", 4, Some(3)), Some("ada"));
        assert_eq!(substring("12345", 0, Some(3)), Some("12"));
        assert_eq!(substring("12345", 5, Some(-3)), Some(""));
        assert_eq!(substring("12345", -3, Some(5)), Some("1"));
        assert_eq!(substring("", 1, Some(3)), Some(""));
        assert_eq!(
            substring("a\u{e9}\u{65e5}z", 2, Some(2)),
            Some("\u{e9}\u{65e5}")
        );
    }

    #[test]
    fn uuid() {
        let mut buffer = String::default();
        generate_uuid(&mut buffer);
        assert!(
            Regex::new("^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
                .unwrap()
                .is_match(&buffer),
            "{buffer} is not a valid UUID"
        );
    }
}

/// `xsd:integer` of a double: its whole part, exactly. Oxigraph goes through a decimal made by
/// multiplying by 10^18 in floating point, which is inexact: `xsd:integer(xsd:double("2573"))`
/// gave 2572 (TripleTrail patch, as Jena).
#[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub(crate) fn double_to_integer(value: f64) -> Option<ExpressionTerm> {
    let whole = value.trunc();
    // i128::MAX as f64 rounds up to 2^127, which is out of range.
    (whole.is_finite() && whole >= i128::MIN as f64 && whole < i128::MAX as f64)
        .then(|| ExpressionTerm::integer(whole as i128))
}

/// `xsd:decimal` of a double: the shortest decimal that reads back as the same double, as
/// Jena's `BigDecimal.valueOf` (TripleTrail patch; Oxigraph's multiplication by 10^18 in floating
/// point gave 2572.999999999999737856 for 2573).
pub(crate) fn double_to_decimal(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    format!("{value}").parse().ok()
}

/// [`double_to_decimal`] for a float.
pub(crate) fn float_to_decimal(value: f32) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    format!("{value}").parse().ok()
}

#[cfg(test)]
mod numeric_cast_tests {
    use super::*;

    #[test]
    fn whole_doubles_cast_exactly() {
        let integer = |v| {
            double_to_integer(v).map(|t| match t {
                ExpressionTerm::IntegerLiteral(v) => i128::from(i64::from(v)),
                ExpressionTerm::BigIntegerLiteral(v) => v,
                _ => panic!("not an integer"),
            })
        };
        for n in [1_i64, 28, 2573, 6297, 123_456_789, -2573, 0] {
            #[expect(clippy::cast_precision_loss)]
            let d = n as f64;
            assert_eq!(integer(d), Some(n.into()));
            assert_eq!(double_to_decimal(d), Some(Decimal::from(n)));
        }
        assert_eq!(integer(2573.9), Some(2573));
        assert_eq!(integer(-2573.9), Some(-2573));
        assert_eq!(integer(1e20), Some(100_000_000_000_000_000_000));
        assert_eq!(integer(f64::NAN), None);
        assert_eq!(integer(f64::INFINITY), None);
        assert_eq!(integer(1e300), None);
        assert_eq!(double_to_decimal(0.1).unwrap().to_string(), "0.1");
        assert_eq!(
            double_to_decimal(526_216.596).unwrap().to_string(),
            "526216.596"
        );
        assert_eq!(float_to_decimal(0.1).unwrap().to_string(), "0.1");
        assert_eq!(double_to_decimal(f64::NAN), None);
    }
}

/// tripletrail: whether a datatype is one of the numeric types whose values the evaluator reads.
fn is_numeric_datatype(datatype: &str) -> bool {
    matches!(
        datatype,
        "http://www.w3.org/2001/XMLSchema#integer"
            | "http://www.w3.org/2001/XMLSchema#decimal"
            | "http://www.w3.org/2001/XMLSchema#double"
            | "http://www.w3.org/2001/XMLSchema#float"
    )
}

/// tripletrail: the text `xsd:double` keeps, as Jena: the lexical form of an integer, a decimal or
/// a double (as written, or a computed decimal in Jena's form), or of a string that is a valid
/// double (`xsd:double(3.0e0)` is "3.0e0", #517).
fn double_text(t: &ExpressionTerm) -> Option<String> {
    match t {
        ExpressionTerm::IntegerLiteral(v) => Some(v.to_string()),
        ExpressionTerm::BigIntegerLiteral(v) => Some(v.to_string()),
        ExpressionTerm::DecimalLiteral(v) => Some(crate::dataset::decimal_lexical(*v)),
        ExpressionTerm::OtherTypedLiteral { value, datatype }
            if (datatype.as_str() == "http://www.w3.org/2001/XMLSchema#integer"
                || datatype.as_str() == "http://www.w3.org/2001/XMLSchema#decimal"
                || datatype.as_str() == "http://www.w3.org/2001/XMLSchema#double")
                && is_double_lexical(value) =>
        {
            Some(value.clone())
        }
        ExpressionTerm::StringLiteral(v) if is_double_lexical(xsd_trim(v)) => {
            Some(xsd_trim(v).to_owned())
        }
        _ => None,
    }
}

/// tripletrail: a cast of an argument as written (as a variable gives it, see
/// `ExpressionTerm::from_literal_as_written`) to `xsd:string`, `xsd:boolean`, `xsd:double`,
/// `xsd:float`, `xsd:integer`, `xsd:decimal`, `xsd:dateTime`, `xsd:date` or `xsd:time`, as the
/// evaluator computes it.
/// `None` for an error, and for another name.
pub fn cast(name: NamedNodeRef<'_>, t: ExpressionTerm) -> Option<ExpressionTerm> {
    if name == xsd::DOUBLE {
        cast_double(t)
    } else {
        cast_value(name, t.value())
    }
}

/// tripletrail: a cast from a string reads it after XSD's whitespace collapse (#1272), as Jena
/// and Oxigraph do: `xsd:integer(" 12 ")` is 12. Only the ends matter here, as whitespace
/// inside is not valid in any of the types cast to.
fn xsd_trim(value: &str) -> &str {
    value.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
}

/// tripletrail: whether a text is in the lexical space of `xsd:double` and `xsd:float` (XSD 1.1
/// `doubleRep`, #1272). Rust's float parser also takes "inf", "infinity" and "nan" in any case,
/// which are not doubles: only `INF`, `+INF`, `-INF` and `NaN` are.
fn is_double_lexical(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    if unsigned == "INF" {
        return true;
    }
    if text == "NaN" {
        return true;
    }
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(i) => (&unsigned[..i], Some(&unsigned[i + 1..])),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() && fraction.is_empty() || !digits(whole) || !digits(fraction) {
        return false;
    }
    match exponent {
        None => true,
        Some(e) => {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && digits(e)
        }
    }
}

/// tripletrail: `--02-29` (with a timezone or not) as an `xsd:gMonthDay` kept as written
/// (#1272). XSD allows February 29 in a gMonthDay, as it has no year, but oxsdatatypes 0.2.4
/// refuses it (0.2.5 fixes this; oxigraph 0.5.13 pins 0.2.4). `None` for any other text.
#[cfg(feature = "calendar-ext")]
fn february_29(text: &str) -> Option<ExpressionTerm> {
    let timezone = text.strip_prefix("--02-29")?;
    // The timezone is valid when it is valid on another day.
    if !timezone.is_empty()
        && format!("--02-28{timezone}")
            .parse::<oxsdatatypes::GMonthDay>()
            .is_err()
    {
        return None;
    }
    Some(ExpressionTerm::OtherTypedLiteral {
        value: text.to_owned(),
        datatype: xsd::G_MONTH_DAY.into(),
    })
}

/// [`cast`] to `xsd:double`.
fn cast_double(t: ExpressionTerm) -> Option<ExpressionTerm> {
    if let Some(text) = double_text(&t) {
        // A text that is already the canonical form is the same term as the double itself,
        // so keep one representation (COUNT(DISTINCT) compares representations).
        if let Ok(d) = text.parse::<Double>() {
            if d.to_string() == text {
                return Some(ExpressionTerm::DoubleLiteral(d));
            }
        }
        return Some(ExpressionTerm::OtherTypedLiteral {
            value: text,
            datatype: xsd::DOUBLE.into(),
        });
    }
    Some(ExpressionTerm::DoubleLiteral(match t.value() {
        ExpressionTerm::FloatLiteral(value) => value.into(),
        ExpressionTerm::DoubleLiteral(value) => value,
        ExpressionTerm::IntegerLiteral(value) => value.into(),
        ExpressionTerm::BigIntegerLiteral(value) => (value as f64).into(),
        ExpressionTerm::DecimalLiteral(value) => value.into(),
        ExpressionTerm::BooleanLiteral(value) => value.into(),
        ExpressionTerm::StringLiteral(value) => {
            let text = xsd_trim(&value);
            if !is_double_lexical(text) {
                return None;
            }
            text.parse().ok()?
        }
        _ => return None,
    }))
}

/// [`cast`] of a value (a literal kept as written read by its value) to the other types.
fn cast_value(name: NamedNodeRef<'_>, t: ExpressionTerm) -> Option<ExpressionTerm> {
    Some(match name {
        xsd::STRING => ExpressionTerm::StringLiteral(match t {
            // The canonical form, as the W3C cast tests expect ("0", not the "0.0" a computed
            // decimal is written as).
            ExpressionTerm::DecimalLiteral(value) => value.to_string(),
            t => match t.into() {
                Term::NamedNode(term) => term.into_string(),
                Term::BlankNode(_) => return None,
                Term::Literal(term) => term.destruct().0,
                #[cfg(feature = "sparql-12")]
                Term::Triple(_) => return None,
            },
        }),
        xsd::BOOLEAN => ExpressionTerm::BooleanLiteral(match t {
            ExpressionTerm::BooleanLiteral(value) => value,
            ExpressionTerm::FloatLiteral(value) => value.into(),
            ExpressionTerm::DoubleLiteral(value) => value.into(),
            ExpressionTerm::IntegerLiteral(value) => value.into(),
            ExpressionTerm::BigIntegerLiteral(_) => true.into(),
            ExpressionTerm::DecimalLiteral(value) => value.into(),
            ExpressionTerm::StringLiteral(value) => xsd_trim(&value).parse().ok()?,
            _ => return None,
        }),
        xsd::FLOAT => ExpressionTerm::FloatLiteral(match t {
            ExpressionTerm::FloatLiteral(value) => value,
            ExpressionTerm::DoubleLiteral(value) => value.into(),
            ExpressionTerm::IntegerLiteral(value) => value.into(),
            ExpressionTerm::BigIntegerLiteral(value) => (value as f32).into(),
            ExpressionTerm::DecimalLiteral(value) => value.into(),
            ExpressionTerm::BooleanLiteral(value) => value.into(),
            ExpressionTerm::StringLiteral(value) => {
                let text = xsd_trim(&value);
                if !is_double_lexical(text) {
                    return None;
                }
                text.parse().ok()?
            }
            _ => return None,
        }),
        // tripletrail (#2072): integers of up to 128 bits.
        xsd::INTEGER => match t {
            ExpressionTerm::FloatLiteral(value) => double_to_integer(f64::from(f32::from(value)))?,
            ExpressionTerm::DoubleLiteral(value) => double_to_integer(f64::from(value))?,
            ExpressionTerm::IntegerLiteral(_) | ExpressionTerm::BigIntegerLiteral(_) => t,
            ExpressionTerm::DecimalLiteral(value) => ExpressionTerm::integer(
                i128::from_be_bytes(value.to_be_bytes()) / 1_000_000_000_000_000_000,
            ),
            ExpressionTerm::BooleanLiteral(value) => ExpressionTerm::IntegerLiteral(value.into()),
            ExpressionTerm::StringLiteral(value) => {
                ExpressionTerm::integer(xsd_trim(&value).parse().ok()?)
            }
            _ => return None,
        },
        xsd::DECIMAL => ExpressionTerm::DecimalLiteral(match t {
            ExpressionTerm::FloatLiteral(value) => float_to_decimal(f32::from(value))?,
            ExpressionTerm::DoubleLiteral(value) => double_to_decimal(f64::from(value))?,
            ExpressionTerm::IntegerLiteral(value) => value.into(),
            ExpressionTerm::BigIntegerLiteral(value) => big_to_decimal(value)?,
            ExpressionTerm::DecimalLiteral(value) => value,
            ExpressionTerm::BooleanLiteral(value) => value.into(),
            ExpressionTerm::StringLiteral(value) => xsd_trim(&value).parse().ok()?,
            _ => return None,
        }),
        xsd::DATE_TIME => ExpressionTerm::DateTimeLiteral(match t {
            ExpressionTerm::DateTimeLiteral(value) => value,
            #[cfg(feature = "sep-0002")]
            ExpressionTerm::DateLiteral(value) => value.try_into().ok()?,
            ExpressionTerm::StringLiteral(value) => xsd_trim(&value).parse().ok()?,
            _ => return None,
        }),
        #[cfg(feature = "sep-0002")]
        xsd::DATE => ExpressionTerm::DateLiteral(match t {
            ExpressionTerm::DateLiteral(value) => value,
            ExpressionTerm::DateTimeLiteral(value) => value.try_into().ok()?,
            ExpressionTerm::StringLiteral(value) => xsd_trim(&value).parse().ok()?,
            _ => return None,
        }),
        #[cfg(feature = "sep-0002")]
        xsd::TIME => ExpressionTerm::TimeLiteral(match t {
            ExpressionTerm::TimeLiteral(value) => value,
            ExpressionTerm::DateTimeLiteral(value) => value.into(),
            ExpressionTerm::StringLiteral(value) => xsd_trim(&value).parse().ok()?,
            _ => return None,
        }),
        _ => return None,
    })
}

/// tripletrail: whether a term is a duration (see `Expression::Add`).
fn is_duration(t: &ExpressionTerm) -> bool {
    match t {
        #[cfg(feature = "sep-0002")]
        ExpressionTerm::DurationLiteral(_)
        | ExpressionTerm::YearMonthDurationLiteral(_)
        | ExpressionTerm::DayTimeDurationLiteral(_) => true,
        _ => false,
    }
}
