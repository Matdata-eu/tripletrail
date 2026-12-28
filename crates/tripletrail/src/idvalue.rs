//! Numbers and dates read straight from inline term ids (#170): the values of integers,
//! plain decimals and dates the store keeps in the id (#125), and the arithmetic, functions
//! and comparisons on them that FILTERs and `SUM` use.
//!
//! Everything here follows the evaluator exactly or gives up (`None`): integer overflow,
//! doubles that are not finite, dictionary literals other than doubles (`xsd:int`; doubles
//! with an exponent are read from their dictionary key),
//! dates compared with date-times or with and without a time zone. The caller then leaves the
//! expression to the evaluator. The one difference is `SUM` and `AVG` over doubles (#62): the
//! evaluator adds them in row order, rounding after each addition, while these are summed
//! exactly and rounded once, so they don't depend on the order of the rows.

use oxigraph::model::{Literal, vocab::xsd};
use oxigraph::sparql::Variable;
use spargebra::algebra::{Expression, Function};
use std::cmp::Ordering;
use std::sync::Arc;
use tripletrail_geo::{Accessor, Geom, parse_wkt_literal};
use tripletrail_store::{Kind, Snapshot, TermId};

use crate::idtree::Table;

/// Fraction digits of the evaluator's decimals (`oxsdatatypes::Decimal`).
const SCALE: u32 = 18;
const ONE: i128 = 10_i128.pow(SCALE);
const MS_PER_DAY: i64 = 86_400_000;

/// A value computed on ids.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value {
    Integer(i64),
    /// A decimal times 10^18, as the evaluator holds it.
    Decimal(i128),
    /// An `xsd:double`, always finite: an inline one, or computed from one (#11).
    Double(f64),
    /// An `xsd:float`, always finite: made by an `xsd:float` cast, or computed from one
    /// (#1326).
    Float(f32),
    DateTime {
        /// `xsd:date`, else `xsd:dateTime`.
        date: bool,
        /// Milliseconds since 1970 (the local time read as UTC without a zone).
        instant: i64,
        tz: Option<i16>,
    },
}

/// A number as `SUM(DISTINCT …)` and `AVG(DISTINCT …)` tell values apart: by datatype and
/// value, as the evaluator's terms are equal (a double by its bits). `None` for other values.
pub(crate) fn distinct_key(v: Value) -> Option<(u8, i128)> {
    Some(match v {
        Value::Integer(i) => (0, i128::from(i)),
        Value::Decimal(d) => (1, d),
        Value::Double(d) => (2, i128::from(d.to_bits())),
        Value::Float(f) => (3, i128::from(f.to_bits())),
        Value::DateTime { .. } => return None,
    })
}

/// Evaluates on a row: `Some(Ok(v))` a value, `Some(Err(()))` an error (unbound), `None`
/// give up.
pub(crate) type ValueKernel<'k> = Box<dyn Fn(&[TermId]) -> Option<Result<Value, ()>> + Sync + 'k>;

/// The value of an id, if the ids decide it.
pub(crate) fn of_id(id: TermId) -> Option<Value> {
    match id.kind() {
        Kind::Integer => id.integer_value().map(Value::Integer),
        Kind::Decimal => match id.numeric()? {
            tripletrail_store::Numeric::Decimal { digits, scale } => Some(Value::Decimal(
                digits.checked_mul(10_i128.pow(SCALE - u32::from(scale)))?,
            )),
            tripletrail_store::Numeric::Double(_) => None,
        },
        Kind::Double => match id.numeric()? {
            tripletrail_store::Numeric::Double(d) => Some(Value::Double(d)),
            tripletrail_store::Numeric::Decimal { .. } => None,
        },
        Kind::DateTime => {
            let v = id.date_time_value()?;
            Some(Value::DateTime {
                date: v.date,
                instant: v.instant,
                tz: v.tz,
            })
        }
        _ => None,
    }
}

/// How the evaluator writes a whole decimal it made: `3.0` as Jena writes a computed one, or
/// `3`, the text of the integer an `xsd:decimal` cast keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Form {
    Computed,
    Cast,
}

/// A kernel that also gives the form its decimals are written in.
pub(crate) type OutputKernel<'k> =
    Box<dyn Fn(&[TermId]) -> Option<Result<(Value, Form), ()>> + Sync + 'k>;

/// [`compile`] for a value that becomes a term (a `BIND`, `STR`), whose lexical form counts.
/// `xsd:decimal` keeps the text of its argument, as Jena's: an integer's (`7`), a decimal's,
/// and the computed form of a double's (`1500.0`). A whole decimal argument may be written
/// either way (`3` or `3.0`), so it gives up.
pub(crate) fn compile_output<'k>(
    e: &Expression,
    t: &Table,
    snapshot: &'k Snapshot,
    ahead: Ahead<'_>,
) -> Option<OutputKernel<'k>> {
    match e {
        Expression::FunctionCall(Function::Custom(f), args) if f.as_ref() == xsd::DECIMAL => {
            let [a] = args.as_slice() else { return None };
            let a = cast_argument(a, t, snapshot, ahead)?;
            Some(Box::new(move |row| match a(row)? {
                Ok(x) => {
                    let form = match x {
                        Value::Integer(_) => Form::Cast,
                        Value::Decimal(d) if d % ONE == 0 => return None,
                        _ => Form::Computed,
                    };
                    Some(Ok((cast(false, x)?, form)))
                }
                Err(()) => Some(Err(())),
            }))
        }
        // A branch is the term it gives: a cast keeps its form through `IF` and `COALESCE`.
        Expression::If(c, a, b) => {
            let (c, a, b) = (
                condition(c, t, snapshot, ahead)?,
                compile_output(a, t, snapshot, ahead)?,
                compile_output(b, t, snapshot, ahead)?,
            );
            Some(Box::new(move |row| match c(row)? {
                Some(true) => a(row),
                Some(false) => b(row),
                None => Some(Err(())),
            }))
        }
        Expression::Coalesce(list) => {
            let list = list
                .iter()
                .map(|e| compile_output(e, t, snapshot, ahead))
                .collect::<Option<Vec<_>>>()?;
            Some(Box::new(move |row| {
                for k in &list {
                    if let Ok(v) = k(row)? {
                        return Some(Ok(v));
                    }
                }
                Some(Err(()))
            }))
        }
        _ => {
            let k = compile(e, t, snapshot, ahead)?;
            Some(Box::new(move |row| {
                Some(k(row)?.map(|v| (v, Form::Computed)))
            }))
        }
    }
}

/// The literal the evaluator gives for a value it computed (`BIND(?a * 1.21 AS ?b)`), with
/// whole decimals written in `form`, if the ids decide it: dates and date-times are left to
/// the evaluator.
pub(crate) fn literal(v: Value, form: Form) -> Option<Literal> {
    Some(match v {
        Value::Integer(i) => Literal::from(i),
        Value::Decimal(d) => Literal::new_typed_literal(decimal_lexical(d, form), xsd::DECIMAL),
        Value::Double(d) => Literal::from(oxsdatatypes::Double::from(d)),
        Value::Float(f) => Literal::from(oxsdatatypes::Float::from(f)),
        Value::DateTime { .. } => return None,
    })
}

/// The inline id of the literal [`literal`] gives for `v`, if the store inlines it: the id
/// it gives that literal, made without the literal.
pub(crate) fn inline_id(v: Value, form: Form) -> Option<TermId> {
    match v {
        Value::Integer(i) => TermId::inline_integer(i),
        Value::Decimal(d) => TermId::inline_number(false, &decimal_lexical(d, form)),
        Value::Double(d) if d.is_finite() => {
            use std::io::Write;
            // `oxsdatatypes::Double` writes a finite double as `f64` does.
            let mut buf = [0_u8; 32];
            let mut w = &mut buf[..];
            write!(w, "{d}").ok()?;
            let len = 32 - w.len();
            TermId::inline_number(true, std::str::from_utf8(&buf[..len]).ok()?)
        }
        _ => None,
    }
}

/// The rows of `t` a kernel is compiled for: the stored strings `STRLEN` and the text tests
/// read there are read ahead under one lock of the dictionary, released before any row is
/// computed, as the filters' text tests do (#654). Taken for each row, the lock's counter
/// went back and forth between the cores of a parallel sum, which took longer on four cores
/// than on one (#720). Rows outside it, and every row with [`Ahead::None`], read their
/// string when computed.
#[derive(Clone, Copy)]
pub(crate) enum Ahead<'a> {
    None,
    /// The rows `start..end`.
    Span(usize, usize),
    /// These rows.
    Rows(&'a [u32]),
}

impl Ahead<'_> {
    fn each(self, mut f: impl FnMut(usize)) {
        match self {
            Self::None => {}
            Self::Span(start, end) => (start..end).for_each(f),
            Self::Rows(rows) => rows.iter().for_each(|&r| f(r as usize)),
        }
    }
}

/// `f` of the stored string of column `c` in the rows `ahead` names, by id, read under one
/// lock of the dictionary.
fn read_ahead<T>(
    snapshot: &Snapshot,
    t: &Table,
    c: Option<usize>,
    ahead: Ahead<'_>,
    f: impl Fn(&str) -> T,
) -> crate::idtree::PreMap<T> {
    let mut known = crate::idtree::PreMap::default();
    let Some(c) = c else { return known };
    if matches!(ahead, Ahead::None) {
        return known;
    }
    let reader = snapshot.reader();
    ahead.each(|r| {
        let id = t.row(r)[c];
        if !known.contains_key(&crate::idtree::mix(id))
            && let Some(s) = reader.string_value(id)
        {
            known.insert(crate::idtree::mix(id), f(s));
        }
    });
    known
}

/// Compiles `e` to a kernel over the rows of `t`, if every part of it is decided on ids.
pub(crate) fn compile<'k>(
    e: &Expression,
    t: &Table,
    snapshot: &'k Snapshot,
    ahead: Ahead<'_>,
) -> Option<ValueKernel<'k>> {
    use Expression as E;
    Some(match e {
        E::Variable(v) => column(t, v, snapshot),
        E::Literal(l) => {
            let value = constant(l, snapshot)?;
            Box::new(move |_| Some(Ok(value)))
        }
        E::Add(a, b) | E::Subtract(a, b) | E::Multiply(a, b) | E::Divide(a, b) => {
            let op = match e {
                E::Add(..) => Op::Add,
                E::Subtract(..) => Op::Subtract,
                E::Multiply(..) => Op::Multiply,
                _ => Op::Divide,
            };
            let (a, b) = (
                compile(a, t, snapshot, ahead)?,
                compile(b, t, snapshot, ahead)?,
            );
            Box::new(move |row| {
                let (x, y) = match (a(row)?, b(row)?) {
                    (Ok(x), Ok(y)) => (x, y),
                    _ => return Some(Err(())),
                };
                // A decimal or integer divided by zero: an error, as the evaluator's.
                if matches!(op, Op::Divide)
                    && matches!(y, Value::Integer(0) | Value::Decimal(0))
                    && !matches!(x, Value::Double(_) | Value::Float(_))
                {
                    return Some(Err(()));
                }
                arithmetic(op, x, y).map(Ok)
            })
        }
        E::UnaryMinus(a) => {
            let a = compile(a, t, snapshot, ahead)?;
            Box::new(move |row| {
                Some(Ok(match a(row)? {
                    Ok(Value::Integer(i)) => Value::Integer(i.checked_neg()?),
                    Ok(Value::Decimal(d)) => Value::Decimal(d.checked_neg()?),
                    Ok(Value::Double(d)) => Value::Double(-d),
                    Ok(Value::Float(f)) => Value::Float(-f),
                    Ok(_) => return None,
                    Err(()) => return Some(Err(())),
                }))
            })
        }
        // `STRLEN(?v)` of a string, read from its dictionary key (#165). Anything else (an
        // error for a non-string) is left to the evaluator.
        E::FunctionCall(Function::StrLen, args) => {
            let [a] = args.as_slice() else {
                return None;
            };
            let (v, part) = text_part(a)?;
            let c = t.col(v);
            let known = read_ahead(snapshot, t, c, ahead, |s| part.length(s));
            Box::new(move |row| {
                let id = row[c?];
                if id == TermId(0) {
                    return Some(Err(()));
                }
                let n = match known.get(&crate::idtree::mix(id)) {
                    Some(&n) => n,
                    None => string_of(snapshot, id, |s| part.length(s))?,
                };
                Some(Ok(Value::Integer(i64::try_from(n).ok()?)))
            })
        }
        // `xsd:integer(CONTAINS(?v, "x"))` and the other text tests: 1 or 0.
        E::FunctionCall(Function::Custom(f), args)
            if f.as_ref() == xsd::INTEGER
                && args.len() == 1
                && crate::idtree::text_test(&args[0]).is_some() =>
        {
            let [a] = args.as_slice() else { return None };
            let (v, test) = crate::idtree::text_test(a)?;
            let c = t.col(v);
            let known = read_ahead(snapshot, t, c, ahead, |s| test.matches(s, snapshot.stop()));
            Box::new(move |row| {
                let id = row[c?];
                if id == TermId(0) {
                    return Some(Err(()));
                }
                let is = match known.get(&crate::idtree::mix(id)) {
                    Some(&is) => is,
                    None => string_of(snapshot, id, |s| test.matches(s, snapshot.stop()))?,
                };
                Some(Ok(Value::Integer(i64::from(is?))))
            })
        }
        // The dimension, length or area of a geometry (#1692), from the store's parsed one.
        E::FunctionCall(f, args) if of_geometry(f, args).is_some() => {
            let (v, what) = of_geometry(f, args)?;
            let c = t.col(v);
            Box::new(move |row| {
                let Some(g) = geometry(snapshot, row[c?]) else {
                    return Some(Err(()));
                };
                let double = |d: f64| {
                    if d.is_finite() {
                        Ok(Value::Double(d))
                    } else {
                        Err(())
                    }
                };
                Some(match what {
                    Accessor::Dimension => Ok(Value::Integer(g.dimension())),
                    Accessor::MetricLength => g.metric_length().map_or(Err(()), double),
                    Accessor::MetricArea => g.metric_area().map_or(Err(()), double),
                    Accessor::GeometryType | Accessor::IsEmpty => return None,
                })
            })
        }
        // `xsd:float` of a number (#1326), as the evaluator casts: by value, to the nearest
        // float (BSBM BI Q3's `xsd:float(?count) / ?other`).
        E::FunctionCall(Function::Custom(f), args) if f.as_ref() == xsd::FLOAT => {
            let [a] = args.as_slice() else { return None };
            let a = cast_argument(a, t, snapshot, ahead)?;
            Box::new(move |row| match a(row)? {
                Ok(x) => to_float(x).map(|f| Ok(Value::Float(f))),
                Err(()) => Some(Err(())),
            })
        }
        // `xsd:integer` and `xsd:decimal` of a number (#11), as the evaluator casts. A cast to
        // `xsd:double` keeps the lexical form as Jena does, so it is left to the evaluator.
        E::FunctionCall(Function::Custom(f), args)
            if f.as_ref() == xsd::INTEGER || f.as_ref() == xsd::DECIMAL =>
        {
            let [a] = args.as_slice() else { return None };
            let to_integer = f.as_ref() == xsd::INTEGER;
            let a = cast_argument(a, t, snapshot, ahead)?;
            Box::new(move |row| match a(row)? {
                Ok(x) => cast(to_integer, x).map(Ok),
                Err(()) => Some(Err(())),
            })
        }
        E::FunctionCall(f, args) => {
            let [a] = args.as_slice() else { return None };
            let f = match f {
                Function::Abs => Unary::Abs,
                Function::Ceil => Unary::Ceil,
                Function::Floor => Unary::Floor,
                Function::Round => Unary::Round,
                Function::Year => Unary::Year,
                Function::Month => Unary::Month,
                Function::Day => Unary::Day,
                Function::Hours => Unary::Hours,
                Function::Minutes => Unary::Minutes,
                Function::Seconds => Unary::Seconds,
                _ => return None,
            };
            let a = compile(a, t, snapshot, ahead)?;
            Box::new(move |row| match a(row)? {
                Ok(x) => unary(f, x).map(Ok),
                Err(()) => Some(Err(())),
            })
        }
        // `IF` and `COALESCE` (#11): only the branch taken is computed, as in the evaluator, so
        // a branch that gives up only gives up on the rows that take it.
        E::If(c, a, b) => {
            let (c, a, b) = (
                condition(c, t, snapshot, ahead)?,
                compile(a, t, snapshot, ahead)?,
                compile(b, t, snapshot, ahead)?,
            );
            Box::new(move |row| match c(row)? {
                Some(true) => a(row),
                Some(false) => b(row),
                None => Some(Err(())),
            })
        }
        E::Coalesce(list) => {
            let list = list
                .iter()
                .map(|e| compile(e, t, snapshot, ahead))
                .collect::<Option<Vec<_>>>()?;
            Box::new(move |row| {
                for k in &list {
                    if let Ok(v) = k(row)? {
                        return Some(Ok(v));
                    }
                }
                Some(Err(()))
            })
        }
        _ => return None,
    })
}

/// A test of a row inside an expression (the condition of `IF`): `Some(Some(b))` its value,
/// `Some(None)` an error, `None` give up.
pub(crate) type Condition<'k> = Box<dyn Fn(&[TermId]) -> Option<Option<bool>> + Sync + 'k>;

/// Whether `e` has the form [`condition`] compiles, with `leaf` deciding the operands of its
/// comparisons.
pub(crate) fn is_condition(e: &Expression, leaf: &dyn Fn(&Expression) -> bool) -> bool {
    use Expression as E;
    match e {
        E::Equal(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b) => leaf(a) && leaf(b),
        E::Not(a) => is_condition(a, leaf),
        E::And(a, b) | E::Or(a, b) => is_condition(a, leaf) && is_condition(b, leaf),
        E::Bound(_) => true,
        _ => false,
    }
}

/// A condition on numbers and dates: comparisons, `!=` (as `!(a = b)`), `!`, `&&`, `||` with
/// SPARQL's errors, and `BOUND`.
pub(crate) fn condition<'k>(
    e: &Expression,
    t: &Table,
    snapshot: &'k Snapshot,
    ahead: Ahead<'_>,
) -> Option<Condition<'k>> {
    use Expression as E;
    Some(match e {
        E::Equal(a, b)
        | E::Greater(a, b)
        | E::GreaterOrEqual(a, b)
        | E::Less(a, b)
        | E::LessOrEqual(a, b) => {
            let test: fn(Ordering) -> bool = match e {
                E::Equal(..) => Ordering::is_eq,
                E::Greater(..) => Ordering::is_gt,
                E::GreaterOrEqual(..) => Ordering::is_ge,
                E::Less(..) => Ordering::is_lt,
                _ => Ordering::is_le,
            };
            let (a, b) = (
                compile(a, t, snapshot, ahead)?,
                compile(b, t, snapshot, ahead)?,
            );
            Box::new(move |row| {
                let (x, y) = match (a(row)?, b(row)?) {
                    (Ok(x), Ok(y)) => (x, y),
                    _ => return Some(None),
                };
                Some(compare(x, y)?.map(test))
            })
        }
        E::Not(a) => {
            let a = condition(a, t, snapshot, ahead)?;
            Box::new(move |row| Some(a(row)?.map(|b| !b)))
        }
        // An error and false is false, an error or true is true; otherwise an error stays one.
        E::And(a, b) | E::Or(a, b) => {
            let and = matches!(e, E::And(..));
            let (a, b) = (
                condition(a, t, snapshot, ahead)?,
                condition(b, t, snapshot, ahead)?,
            );
            Box::new(move |row| {
                let x = a(row)?;
                if x == Some(!and) {
                    return Some(x);
                }
                let y = b(row)?;
                Some(match (x, y) {
                    (_, Some(v)) if v != and => Some(v),
                    (Some(_), Some(v)) => Some(v),
                    _ => None,
                })
            })
        }
        E::Bound(v) => match t.col(v) {
            Some(c) => Box::new(move |row| Some(Some(row[c] != TermId(0)))),
            None => Box::new(|_| Some(Some(false))),
        },
        _ => return None,
    })
}

/// The part of a string's text whose length `STRLEN` takes: the text itself, or what
/// `STRBEFORE`, `STRAFTER`, `UCASE` or `LCASE` makes of it (#165).
pub(crate) enum TextPart {
    Whole,
    Before(String),
    After(String),
    Upper,
    Lower,
}

impl TextPart {
    /// The length in characters of this part of `text`.
    fn length(&self, text: &str) -> usize {
        match self {
            Self::Whole => text.chars().count(),
            // No match gives the empty string.
            Self::Before(x) => text
                .find(x.as_str())
                .map_or(0, |at| text[..at].chars().count()),
            Self::After(x) => text
                .find(x.as_str())
                .map_or(0, |at| text[at + x.len()..].chars().count()),
            Self::Upper => text.to_uppercase().chars().count(),
            Self::Lower => text.to_lowercase().chars().count(),
        }
    }
}

/// `?v`, `STRBEFORE(?v, "x")`, `STRAFTER(?v, "x")`, `UCASE(?v)` or `LCASE(?v)`: the variable
/// and the part. The second argument is a simple literal, compatible with every string, so
/// each is an error only for a value that is not a string (left to the evaluator).
pub(crate) fn text_part(e: &Expression) -> Option<(&Variable, TextPart)> {
    use Expression as E;
    let simple = |e: &Expression| match e {
        E::Literal(l) if l.language().is_none() && l.datatype() == xsd::STRING => {
            Some(l.value().to_owned())
        }
        _ => None,
    };
    Some(match e {
        E::Variable(v) => (v, TextPart::Whole),
        E::FunctionCall(f, args) => match (f, args.as_slice()) {
            (Function::StrBefore, [E::Variable(v), x]) => (v, TextPart::Before(simple(x)?)),
            (Function::StrAfter, [E::Variable(v), x]) => (v, TextPart::After(simple(x)?)),
            (Function::UCase, [E::Variable(v)]) => (v, TextPart::Upper),
            (Function::LCase, [E::Variable(v)]) => (v, TextPart::Lower),
            _ => return None,
        },
        _ => return None,
    })
}

/// `f` of the value of a string or language-tagged string; `None` for any other term.
fn string_of<T>(snapshot: &Snapshot, id: TermId, f: impl Fn(&str) -> T) -> Option<T> {
    if !matches!(id.kind(), Kind::String | Kind::LangString) {
        return None;
    }
    if let Some(s) = snapshot.reader().string_value(id) {
        return Some(f(s));
    }
    // An inline or ephemeral string.
    match snapshot.term(id).ok()? {
        oxigraph::model::Term::Literal(l) => Some(f(l.value())),
        _ => None,
    }
}

/// `geof:dimension(?g)` and the other functions of one geometry (#1692): the variable and
/// what is asked of it.
pub(crate) fn accessor<'e>(
    f: &Function,
    args: &'e [Expression],
) -> Option<(&'e Variable, Accessor)> {
    match (f, args) {
        (Function::Custom(f), [Expression::Variable(v)]) => Some((v, Accessor::of(f.as_str())?)),
        _ => None,
    }
}

/// [`accessor`], of those whose value is a number.
pub(crate) fn of_geometry<'e>(
    f: &Function,
    args: &'e [Expression],
) -> Option<(&'e Variable, Accessor)> {
    accessor(f, args).filter(|(_, a)| !matches!(a, Accessor::GeometryType | Accessor::IsEmpty))
}

/// Whether `e` measures a geometry: a row then costs a pass over its coordinates.
fn measures(e: &Expression) -> bool {
    let own = matches!(e, Expression::FunctionCall(f, args) if of_geometry(f, args).is_some());
    let mut inside = own;
    crate::udf::expression_children_ref(e, &mut |c| inside = inside || measures(c));
    inside
}

/// [`tripletrail_store::par::chunks`] of `rows` rows for `e`, on several cores from far fewer
/// rows when it measures geometries (#1692): a thousand detailed areas take a while.
pub(crate) fn chunks<T: Send>(
    e: &Expression,
    rows: usize,
    f: impl Fn(std::ops::Range<usize>) -> T + Sync,
) -> Vec<T> {
    if measures(e) {
        tripletrail_store::par::chunks_sized(rows, 1024, 64, f)
    } else {
        tripletrail_store::par::chunks(rows, f)
    }
}

/// The geometry of a term as the functions read it: the one the store keeps parsed, else
/// (made by this query) the literal's. `None` for a term that is no valid geometry.
pub(crate) fn geometry(snapshot: &Snapshot, id: TermId) -> Option<Arc<Geom>> {
    match id.kind() {
        Kind::Geometry => snapshot
            .geometry(id)
            .or_else(|| parse_wkt_literal(&snapshot.term(id).ok()?)),
        Kind::Ephemeral | Kind::Typed => parse_wkt_literal(&snapshot.term(id).ok()?),
        _ => None,
    }
}

/// The value of a stored term: [`of_id`], or a number of the dictionary, read from its key as
/// the evaluator parses it: an `xsd:double` in a form the id doesn't hold (`1.5e0`, `1E3`), an
/// `xsd:integer` or a type derived from it (`"+7"`, `"007"`, `"5"^^xsd:int`, `xsd:long`), and
/// an `xsd:decimal` in a form the id doesn't hold (`"+1.5"`, `".5"`). A double that is not
/// finite (`INF`, `NaN`), a number that is not valid or out of range, or any other datatype
/// (`xsd:float`): `None`. So is a number that only the query knows, by its text.
pub(crate) fn of_stored(snapshot: &Snapshot, id: TermId) -> Option<Value> {
    match id.kind() {
        Kind::Typed => {
            let reader = snapshot.reader();
            let (datatype, value) = reader.typed_value(id)?;
            of_text(datatype, value)
        }
        // A number the query computed whose digits the id doesn't hold: the length of a
        // geometry, say (#1692).
        Kind::Ephemeral => match snapshot.term(id).ok()? {
            oxigraph::model::Term::Literal(l) => of_text(l.datatype().as_str(), l.value()),
            _ => None,
        },
        _ => of_id(id),
    }
}

/// [`of_stored`] of a typed literal's datatype and text.
fn of_text(datatype: &str, value: &str) -> Option<Value> {
    let local = datatype.strip_prefix("http://www.w3.org/2001/XMLSchema#")?;
    match local {
        "double" => {
            let v = f64::from(value.parse::<oxsdatatypes::Double>().ok()?);
            v.is_finite().then_some(Value::Double(v))
        }
        // The evaluator's integers: these datatypes, as `xsd:integer` (#11).
        "integer" | "byte" | "short" | "int" | "long" | "unsignedByte" | "unsignedShort"
        | "unsignedInt" | "unsignedLong" | "positiveInteger" | "negativeInteger"
        | "nonPositiveInteger" | "nonNegativeInteger" => {
            let i = i64::from(value.parse::<oxsdatatypes::Integer>().ok()?);
            // Outside its type's range (`"300"^^xsd:byte`) it is ill-typed, as in the evaluator.
            spareval::in_derived_integer_range(datatype, i).then_some(Value::Integer(i))
        }
        // More than 18 fraction digits are rounded by the evaluator: left to it.
        "decimal" => {
            let v: oxsdatatypes::Decimal = value.parse().ok()?;
            Some(Value::Decimal(i128::from_be_bytes(v.to_be_bytes())))
        }
        _ => None,
    }
}

/// The argument of a cast. A cast of a stored term reads its text (`xsd:decimal("+7")` is
/// `"+7"^^xsd:decimal`, a cast of an `xsd:int` is an error), so a variable is read from the
/// ids alone: a number of the dictionary gives up.
fn cast_argument<'k>(
    a: &Expression,
    t: &Table,
    snapshot: &'k Snapshot,
    ahead: Ahead<'_>,
) -> Option<ValueKernel<'k>> {
    let Expression::Variable(v) = a else {
        return compile(a, t, snapshot, ahead);
    };
    Some(match t.col(v) {
        Some(c) => Box::new(move |row| {
            let id = row[c];
            if id == TermId(0) {
                return Some(Err(()));
            }
            of_id(id).map(Ok)
        }),
        None => Box::new(|_| Some(Err(()))),
    })
}

fn column<'k>(t: &Table, v: &Variable, snapshot: &'k Snapshot) -> ValueKernel<'k> {
    match t.col(v) {
        Some(c) => Box::new(move |row| {
            let id = row[c];
            if id == TermId(0) {
                return Some(Err(()));
            }
            of_stored(snapshot, id).map(Ok)
        }),
        None => Box::new(|_| Some(Err(()))),
    }
}

/// A literal constant: a number by its value, a date through the id the store gives it
/// (inline dates only).
fn constant(l: &Literal, snapshot: &Snapshot) -> Option<Value> {
    let d = l.datatype();
    if d == xsd::INTEGER {
        return l
            .value()
            .parse::<oxsdatatypes::Integer>()
            .ok()
            .map(|i| Value::Integer(i64::from(i)));
    }
    if d == xsd::DECIMAL {
        let v: oxsdatatypes::Decimal = l.value().parse().ok()?;
        return Some(Value::Decimal(i128::from_be_bytes(v.to_be_bytes())));
    }
    if d == xsd::DOUBLE {
        let v: oxsdatatypes::Double = l.value().parse().ok()?;
        let v = f64::from(v);
        return v.is_finite().then_some(Value::Double(v));
    }
    if d != xsd::INTEGER
        && d != xsd::DECIMAL
        && d != xsd::DOUBLE
        && d != xsd::DATE
        && d != xsd::DATE_TIME
    {
        return None;
    }
    of_id(snapshot.term_id(l.as_ref().into())?)
}

#[derive(Clone, Copy)]
enum Op {
    Add,
    Subtract,
    Multiply,
    Divide,
}

#[derive(Clone, Copy)]
enum Unary {
    Abs,
    Ceil,
    Floor,
    Round,
    Year,
    Month,
    Day,
    Hours,
    Minutes,
    /// `xsd:decimal` seconds, with the milliseconds an inline date-time keeps.
    Seconds,
}

/// `x op y` with the evaluator's promotion: integer with integer is an integer, anything
/// with a decimal a decimal, anything with a double a double. Overflow, an inexact product,
/// a double that is not finite and other types give up.
fn arithmetic(op: Op, x: Value, y: Value) -> Option<Value> {
    match (x, y) {
        (Value::Double(_), _) | (_, Value::Double(_)) => {
            let (a, b) = (double(x)?, double(y)?);
            let r = match op {
                Op::Add => a + b,
                Op::Subtract => a - b,
                Op::Multiply => a * b,
                Op::Divide => a / b,
            };
            r.is_finite().then_some(Value::Double(r))
        }
        // A float with a float, a decimal or an integer: a float, computed in single
        // precision as the evaluator's `oxsdatatypes::Float` (#1326).
        (Value::Float(_), _) | (_, Value::Float(_)) => {
            let (a, b) = (to_float(x)?, to_float(y)?);
            let r = match op {
                Op::Add => a + b,
                Op::Subtract => a - b,
                Op::Multiply => a * b,
                Op::Divide => a / b,
            };
            r.is_finite().then_some(Value::Float(r))
        }
        // A quotient of integers or decimals is a decimal, the evaluator's
        // (`spareval::decimal_divide`, as Jena: exact, else 24 fraction digits, which the
        // evaluator writes as a literal of its own and the kernels give up on). By zero is an
        // error, which the caller tells apart.
        (Value::Integer(_) | Value::Decimal(_), Value::Integer(_) | Value::Decimal(_))
            if matches!(op, Op::Divide) =>
        {
            let (a, b) = (decimal(x)?, decimal(y)?);
            let dec = |d: i128| oxsdatatypes::Decimal::from_be_bytes(d.to_be_bytes());
            match spareval::decimal_divide(dec(a), dec(b))? {
                spareval::ExpressionTerm::DecimalLiteral(q) => {
                    Some(Value::Decimal(i128::from_be_bytes(q.to_be_bytes())))
                }
                _ => None,
            }
        }
        (Value::Integer(a), Value::Integer(b)) => Some(Value::Integer(match op {
            Op::Add => a.checked_add(b)?,
            Op::Subtract => a.checked_sub(b)?,
            Op::Multiply => a.checked_mul(b)?,
            Op::Divide => unreachable!(),
        })),
        (Value::Integer(_) | Value::Decimal(_), Value::Integer(_) | Value::Decimal(_)) => {
            let (a, b) = (decimal(x)?, decimal(y)?);
            Some(Value::Decimal(match op {
                Op::Add => a.checked_add(b)?,
                Op::Subtract => a.checked_sub(b)?,
                Op::Multiply => scaled_product(a, b)?,
                Op::Divide => unreachable!(),
            }))
        }
        _ => None,
    }
}

/// `a * b / 10^18` for decimals times 10^18, exact: the product is taken on 256 bits, so
/// large factors don't overflow it. `None` when it doesn't fit, or has more than 18 fraction
/// digits (the evaluator's would be cut).
fn scaled_product(a: i128, b: i128) -> Option<i128> {
    let negative = (a < 0) != (b < 0);
    let (x, y) = (a.unsigned_abs(), b.unsigned_abs());
    let (x0, x1) = (x as u64 as u128, (x >> 64) as u64 as u128);
    let (y0, y1) = (y as u64 as u128, (y >> 64) as u64 as u128);
    // The product in four 64-bit limbs, lowest first.
    let mut limbs = [0u64; 4];
    for (i, xi) in [x0, x1].into_iter().enumerate() {
        let mut carry = 0u128;
        for (j, yj) in [y0, y1].into_iter().enumerate() {
            let t = xi * yj + u128::from(limbs[i + j]) + carry;
            limbs[i + j] = t as u64;
            carry = t >> 64;
        }
        let mut k = i + 2;
        while carry != 0 && k < 4 {
            let t = u128::from(limbs[k]) + carry;
            limbs[k] = t as u64;
            carry = t >> 64;
            k += 1;
        }
    }
    // Divided by 10^18, from the highest limb down.
    let d = ONE as u128;
    let mut quotient = [0u64; 4];
    let mut rest = 0u128;
    for k in (0..4).rev() {
        let current = (rest << 64) | u128::from(limbs[k]);
        quotient[k] = (current / d) as u64;
        rest = current % d;
    }
    if rest != 0 || quotient[2] != 0 || quotient[3] != 0 {
        return None;
    }
    let q = (u128::from(quotient[1]) << 64) | u128::from(quotient[0]);
    let q = i128::try_from(q).ok()?;
    Some(if negative { -q } else { q })
}

/// A number as a double, converted as the evaluator converts it (`oxsdatatypes`).
fn double(v: Value) -> Option<f64> {
    Some(match v {
        Value::Integer(i) => f64::from(oxsdatatypes::Double::from(oxsdatatypes::Integer::from(i))),
        Value::Decimal(d) => f64::from(oxsdatatypes::Double::from(
            oxsdatatypes::Decimal::from_be_bytes(d.to_be_bytes()),
        )),
        Value::Double(d) => d,
        Value::Float(f) => f64::from(f),
        Value::DateTime { .. } => return None,
    })
}

/// A number as a float, converted as the evaluator converts it (`oxsdatatypes`): `None` for
/// a double (the pair is computed as doubles), a date, or a value out of the float's range.
fn to_float(v: Value) -> Option<f32> {
    let f = f32::from(match v {
        Value::Integer(i) => oxsdatatypes::Float::from(oxsdatatypes::Integer::from(i)),
        Value::Decimal(d) => {
            oxsdatatypes::Float::from(oxsdatatypes::Decimal::from_be_bytes(d.to_be_bytes()))
        }
        Value::Float(f) => return Some(f),
        Value::Double(_) | Value::DateTime { .. } => return None,
    });
    f.is_finite().then_some(f)
}

fn decimal(v: Value) -> Option<i128> {
    match v {
        Value::Integer(i) => i128::from(i).checked_mul(ONE),
        Value::Decimal(d) => Some(d),
        _ => None,
    }
}

fn unary(f: Unary, x: Value) -> Option<Value> {
    match (f, x) {
        (Unary::Abs, Value::Integer(i)) => Some(Value::Integer(i.checked_abs()?)),
        (Unary::Abs, Value::Decimal(d)) => Some(Value::Decimal(d.checked_abs()?)),
        (Unary::Ceil | Unary::Floor | Unary::Round, Value::Integer(i)) => Some(Value::Integer(i)),
        (Unary::Ceil, Value::Decimal(d)) => Some(Value::Decimal(
            d.div_euclid(ONE)
                .checked_add(i128::from(d.rem_euclid(ONE) != 0))?
                .checked_mul(ONE)?,
        )),
        (Unary::Floor, Value::Decimal(d)) => {
            Some(Value::Decimal(d.div_euclid(ONE).checked_mul(ONE)?))
        }
        // Halves round up (towards positive infinity), as fn:round.
        (Unary::Round, Value::Decimal(d)) => Some(Value::Decimal(
            d.checked_add(ONE / 2)?.div_euclid(ONE).checked_mul(ONE)?,
        )),
        // As `oxsdatatypes::Double`: halves round up, and a negative that rounds to zero is -0.
        (Unary::Abs, Value::Double(d)) => Some(Value::Double(d.abs())),
        (Unary::Ceil, Value::Double(d)) => Some(Value::Double(d.ceil())),
        (Unary::Floor, Value::Double(d)) => Some(Value::Double(d.floor())),
        (Unary::Round, Value::Double(d)) => Some(Value::Double(f64::from(
            oxsdatatypes::Double::from(d).round(),
        ))),
        (Unary::Year | Unary::Month | Unary::Day, Value::DateTime { instant, tz, .. }) => {
            let local = instant.checked_add(i64::from(tz.unwrap_or(0)) * 60_000)?;
            let (y, m, d) = civil(local.div_euclid(MS_PER_DAY));
            Some(Value::Integer(match f {
                Unary::Year => y,
                Unary::Month => m,
                _ => d,
            }))
        }
        (
            Unary::Hours | Unary::Minutes | Unary::Seconds,
            Value::DateTime {
                date: false,
                instant,
                tz,
            },
        ) => {
            let local = instant.checked_add(i64::from(tz.unwrap_or(0)) * 60_000)?;
            let ms = local.rem_euclid(MS_PER_DAY);
            Some(match f {
                Unary::Hours => Value::Integer(ms / 3_600_000),
                Unary::Minutes => Value::Integer(ms / 60_000 % 60),
                _ => Value::Decimal(i128::from(ms % 60_000) * (ONE / 1_000)),
            })
        }
        _ => None,
    }
}

/// `xsd:integer` (`to_integer`) or `xsd:decimal` of a number, as `spareval` casts: towards
/// zero to an integer, and a double to the shortest decimal that reads back as it (Jena's
/// `BigDecimal.valueOf`). Out of range, or a date: give up.
fn cast(to_integer: bool, x: Value) -> Option<Value> {
    let decimal = match x {
        Value::Integer(i) if to_integer => return Some(Value::Integer(i)),
        Value::Integer(i) => i128::from(i).checked_mul(ONE)?,
        Value::Decimal(d) => d,
        Value::Double(d) if to_integer => {
            let whole = d.trunc();
            // i64::MAX as f64 rounds up to 2^63, which is out of range.
            #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            return (whole >= i64::MIN as f64 && whole < i64::MAX as f64)
                .then_some(Value::Integer(whole as i64));
        }
        Value::Double(d) => {
            let d: oxsdatatypes::Decimal = format!("{d}").parse().ok()?;
            i128::from_be_bytes(d.to_be_bytes())
        }
        // The evaluator casts a float through its own decimal form: left to it.
        Value::Float(_) | Value::DateTime { .. } => return None,
    };
    Some(if to_integer {
        Value::Integer(i64::try_from(decimal / ONE).ok()?)
    } else {
        Value::Decimal(decimal)
    })
}

/// Year, month and day of the day `days` after 1970-01-01 (proleptic Gregorian).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// How `x` compares with `y` for `=`, `<` and the like: `Some(Some(o))` an order,
/// `Some(None)` an error (values that don't compare), `None` give up.
pub(crate) fn compare(x: Value, y: Value) -> Option<Option<Ordering>> {
    match (x, y) {
        // Finite doubles: always ordered (`-0` equals `0`).
        (Value::Double(_), Value::Integer(_) | Value::Decimal(_) | Value::Double(_))
        | (Value::Integer(_) | Value::Decimal(_), Value::Double(_)) => {
            Some(double(x)?.partial_cmp(&double(y)?))
        }
        // A float with a float, a decimal or an integer: as floats, as the evaluator.
        (Value::Float(_), Value::Integer(_) | Value::Decimal(_) | Value::Float(_))
        | (Value::Integer(_) | Value::Decimal(_), Value::Float(_)) => {
            // With `NaN`: the evaluator's to decide.
            Some(Some(to_float(x)?.partial_cmp(&to_float(y)?)?))
        }
        (Value::Integer(a), Value::Integer(b)) => Some(Some(a.cmp(&b))),
        (Value::Integer(_) | Value::Decimal(_), Value::Integer(_) | Value::Decimal(_)) => {
            Some(Some(decimal(x)?.cmp(&decimal(y)?)))
        }
        (
            Value::DateTime {
                date: d1,
                instant: a,
                tz: t1,
            },
            Value::DateTime {
                date: d2,
                instant: b,
                tz: t2,
            },
        ) if d1 == d2 && t1.is_some() == t2.is_some() => Some(Some(a.cmp(&b))),
        _ => None,
    }
}

/// The running `SUM` (and `AVG`) of a group: `None` once it gives up. Integers and decimals
/// add up exactly, as the evaluator does; once a double comes in, the sum is a double: the
/// exact sum of the doubles plus the total of the integers and decimals (itself rounded to a
/// double first), rounded once at the end.
#[derive(Clone, Default)]
pub(crate) struct Sum {
    exact: Exact,
    doubles: Option<Fsum>,
}

#[derive(Clone, Copy)]
enum Exact {
    Integer(i64),
    Decimal(i128),
}

impl Default for Exact {
    fn default() -> Self {
        Exact::Integer(0)
    }
}

impl Sum {
    pub(crate) fn add(&mut self, v: Value) -> Option<()> {
        self.exact = match (self.exact, v) {
            (Exact::Integer(a), Value::Integer(b)) => Exact::Integer(a.checked_add(b)?),
            (Exact::Integer(a), Value::Decimal(b)) => {
                Exact::Decimal(i128::from(a).checked_mul(ONE)?.checked_add(b)?)
            }
            (Exact::Decimal(a), Value::Integer(_) | Value::Decimal(_)) => {
                Exact::Decimal(a.checked_add(decimal(v)?)?)
            }
            (exact, Value::Double(d)) => {
                self.doubles.get_or_insert_with(Fsum::default).add(d)?;
                exact
            }
            _ => return None,
        };
        Some(())
    }

    /// Adds the values `other` summed (a part of the rows summed on another core, #10).
    /// `None` when the total overflows, as [`Sum::add`].
    pub(crate) fn merge(&mut self, other: &Sum) -> Option<()> {
        self.add(match other.exact {
            Exact::Integer(i) => Value::Integer(i),
            Exact::Decimal(d) => Value::Decimal(d),
        })?;
        if let Some(f) = &other.doubles {
            let mine = self.doubles.get_or_insert_with(Fsum::default);
            for &x in &f.partials {
                mine.add(x)?;
            }
            if let Some(x) = f.special {
                mine.add(x)?;
            }
        }
        Some(())
    }

    /// The value of the sum, as a double once a double came in.
    fn total(&self) -> Option<Total> {
        Some(match (&self.doubles, self.exact) {
            (None, Exact::Integer(i)) => Total::Integer(i),
            (None, Exact::Decimal(d)) => Total::Decimal(d),
            (Some(f), exact) => {
                let mut f = f.clone();
                // The integers and decimals as one double, correctly rounded, as the
                // evaluator turns each into a double when it adds it to a double.
                let rest: f64 = match exact {
                    Exact::Integer(i) => i.to_string().parse().ok()?,
                    Exact::Decimal(d) => decimal_lexical(d, Form::Computed).parse().ok()?,
                };
                f.add(rest)?;
                Total::Double(f.value())
            }
        })
    }

    /// The literal the evaluator gives for this sum.
    pub(crate) fn literal(&self) -> Option<Literal> {
        Some(match self.total()? {
            Total::Integer(i) => Literal::from(i),
            Total::Decimal(d) => {
                Literal::new_typed_literal(decimal_lexical(d, Form::Computed), xsd::DECIMAL)
            }
            Total::Double(d) => Literal::from(oxsdatatypes::Double::from(d)),
        })
    }

    /// The literal the evaluator gives for the average of `count` values with this sum: a
    /// double divided, or the decimal quotient of integers and decimals as the evaluator
    /// divides them (`spareval::decimal_divide`, as Jena: exact, else 24 fraction digits).
    pub(crate) fn average(&self, count: usize) -> Option<Literal> {
        if count == 0 {
            return Some(Literal::from(0_i64));
        }
        let dec = |d: i128| oxsdatatypes::Decimal::from_be_bytes(d.to_be_bytes());
        let n = oxsdatatypes::Decimal::from(i64::try_from(count).ok()?);
        let quotient = match self.total()? {
            Total::Double(d) => {
                return Some(Literal::from(oxsdatatypes::Double::from(d / count as f64)));
            }
            Total::Integer(i) => spareval::decimal_divide(oxsdatatypes::Decimal::from(i), n)?,
            Total::Decimal(d) => spareval::decimal_divide(dec(d), n)?,
        };
        match oxigraph::model::Term::from(quotient) {
            oxigraph::model::Term::Literal(l) => Some(l),
            _ => None,
        }
    }
}

enum Total {
    Integer(i64),
    Decimal(i128),
    Double(f64),
}

/// An exact sum of doubles, rounded once at the end (Shewchuk's partials, as Python's
/// `math.fsum`): the result doesn't depend on the order of the additions.
#[derive(Clone, Default)]
struct Fsum {
    /// Non-overlapping partial sums, smallest first; their exact sum is the sum so far.
    partials: Vec<f64>,
    /// The sum of the infinite and NaN values, which make the result one of them.
    special: Option<f64>,
}

impl Fsum {
    /// Adds `x`; `None` when an intermediate sum overflows (the evaluator's order may not).
    fn add(&mut self, mut x: f64) -> Option<()> {
        if !x.is_finite() {
            self.special = Some(self.special.map_or(x, |s| s + x));
            return Some(());
        }
        let mut i = 0;
        for j in 0..self.partials.len() {
            let mut y = self.partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            if !hi.is_finite() {
                return None;
            }
            let lo = y - (hi - x);
            if lo != 0.0 {
                self.partials[i] = lo;
                i += 1;
            }
            x = hi;
        }
        self.partials.truncate(i);
        self.partials.push(x);
        Some(())
    }

    /// The exact sum, correctly rounded (half to even).
    fn value(&self) -> f64 {
        if let Some(s) = self.special {
            return s;
        }
        let p = &self.partials;
        let mut n = p.len();
        let mut hi = 0.0;
        if n > 0 {
            n -= 1;
            hi = p[n];
            let mut lo = 0.0;
            while n > 0 {
                let x = hi;
                n -= 1;
                let y = p[n];
                hi = x + y;
                let yr = hi - x;
                lo = y - yr;
                if lo != 0.0 {
                    break;
                }
            }
            // Half-way between two doubles: round as if the partials below were added.
            if n > 0 && ((lo < 0.0 && p[n - 1] < 0.0) || (lo > 0.0 && p[n - 1] > 0.0)) {
                let y = lo * 2.0;
                let x = hi + y;
                if y == x - hi {
                    hi = x;
                }
            }
        }
        // The evaluator's sum starts at the integer 0: `0 + -0.0` is `0.0`.
        hi + 0.0
    }
}

/// The canonical form of a decimal times 10^18, as the evaluator writes it: no exponent, no
/// trailing fraction zeros, and a whole number as `form` has it.
fn decimal_lexical(d: i128, form: Form) -> String {
    let negative = d < 0;
    let magnitude = d.unsigned_abs();
    let whole = magnitude / ONE.unsigned_abs();
    let fraction = magnitude % ONE.unsigned_abs();
    let mut s = String::new();
    if negative {
        s.push('-');
    }
    s.push_str(&whole.to_string());
    if fraction != 0 {
        let digits = format!("{fraction:018}");
        s.push('.');
        s.push_str(digits.trim_end_matches('0'));
    } else if form == Form::Computed {
        // Jena's form of a whole computed decimal (see `spareval::decimal_lexical`).
        s.push_str(".0");
    }
    s
}

/// A filter kernel for `a op b` on numbers and dates.
pub(crate) fn comparison<'k>(
    e: &Expression,
    t: &Table,
    snapshot: &'k Snapshot,
    ahead: Ahead<'_>,
) -> Option<crate::idtree::Kernel<'k>> {
    use Expression as E;
    let (a, b, test): (_, _, fn(Ordering) -> bool) = match e {
        E::Equal(a, b) => (a, b, Ordering::is_eq),
        E::Greater(a, b) => (a, b, Ordering::is_gt),
        E::GreaterOrEqual(a, b) => (a, b, Ordering::is_ge),
        E::Less(a, b) => (a, b, Ordering::is_lt),
        E::LessOrEqual(a, b) => (a, b, Ordering::is_le),
        _ => return None,
    };
    let (a, b) = (
        compile(a, t, snapshot, ahead)?,
        compile(b, t, snapshot, ahead)?,
    );
    Some(Box::new(move |row| {
        let (x, y) = match (a(row)?, b(row)?) {
            (Ok(x), Ok(y)) => (x, y),
            _ => return Some(None),
        };
        Some(compare(x, y)?.map(test))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_ids_are_the_ids_of_the_literals() {
        let snapshot = tripletrail_store::Store::new().snapshot();
        let dec = |s: &str| {
            let v: oxsdatatypes::Decimal = s.parse().unwrap();
            Value::Decimal(i128::from_be_bytes(v.to_be_bytes()))
        };
        let mut values = vec![
            Value::Integer(0),
            Value::Integer(-7),
            Value::Integer(i64::MAX),
            Value::Integer(1 << 58),
            dec("2.5"),
            dec("-0.000000000000000001"),
            dec("12345678901234567.5"),
            dec("3"),
        ];
        for d in [
            0.0,
            -0.0,
            2.5,
            6887.3684,
            0.1 + 0.2,
            1e-7,
            1e21,
            1e300,
            -123.456,
            f64::NAN,
            f64::INFINITY,
            5e-324,
        ] {
            values.push(Value::Double(d));
        }
        for v in values {
            for form in [Form::Computed, Form::Cast] {
                let stored = literal(v, form).map(|l| snapshot.id_of(l.into()));
                match inline_id(v, form) {
                    Some(id) => assert_eq!(Some(id), stored, "{v:?} {form:?}"),
                    None => assert!(
                        stored.is_none_or(|id| id.kind() == Kind::Ephemeral),
                        "{v:?} is inline: {stored:?}"
                    ),
                }
            }
        }
    }

    #[test]
    fn decimal_products_are_exact() {
        let d = |s: &str| {
            let v: oxsdatatypes::Decimal = s.parse().unwrap();
            i128::from_be_bytes(v.to_be_bytes())
        };
        for (a, b) in [
            ("1057.1", "1.5"),
            ("-1057.1", "1.21"),
            ("123456789012.345", "-98765.4321"),
            ("0.000000001", "0.000000001"),
            ("99999999999999999999", "1.7"),
            ("0", "-5.5"),
        ] {
            let expected: oxsdatatypes::Decimal = a
                .parse::<oxsdatatypes::Decimal>()
                .unwrap()
                .checked_mul(b.parse::<oxsdatatypes::Decimal>().unwrap())
                .unwrap();
            assert_eq!(
                scaled_product(d(a), d(b)),
                Some(i128::from_be_bytes(expected.to_be_bytes())),
                "{a} * {b}"
            );
        }
        // More than 18 fraction digits, or too large: left to the evaluator.
        assert_eq!(scaled_product(d("0.000000001"), d("0.0000000001")), None);
        assert_eq!(
            scaled_product(d("10000000000000000000"), d("100000000000000000000")),
            None
        );
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(-719_162), (1, 1, 1));
    }

    #[test]
    fn decimals_print_as_the_evaluator_does() {
        assert_eq!(decimal_lexical(0, Form::Computed), "0.0");
        assert_eq!(decimal_lexical(5 * ONE, Form::Computed), "5.0");
        assert_eq!(decimal_lexical(-15 * ONE / 10, Form::Computed), "-1.5");
        assert_eq!(decimal_lexical(ONE / 100, Form::Computed), "0.01");
        assert_eq!(decimal_lexical(5 * ONE, Form::Cast), "5");
    }

    #[test]
    fn double_sums_are_exact_and_rounded_once() {
        let sum = |xs: &[f64]| {
            let mut s = Sum::default();
            for &x in xs {
                s.add(Value::Double(x)).unwrap();
            }
            s.literal().unwrap().value().to_owned()
        };
        // Left to right, 0.1 + 0.2 + 0.3 is 0.6000000000000001.
        assert_eq!(sum(&[0.1, 0.2, 0.3]), "0.6");
        assert_eq!(sum(&[0.3, 0.2, 0.1]), "0.6");
        // Left to right, 1e16 + 1 + 1 is 1e16: the ones are lost one by one.
        assert_eq!(sum(&[1e16, 1.0, 1.0]), sum(&[1.0, 1.0, 1e16]));
        assert_eq!(sum(&[1e100, 1.0, -1e100]), "1");
        assert_eq!(sum(&[-0.0]), "0");
        assert_eq!(sum(&[1.5, f64::INFINITY]), "INF");
        assert_eq!(sum(&[f64::INFINITY, f64::NEG_INFINITY]), "NaN");
        assert_eq!(sum(&[f64::NAN, 1.0]), "NaN");
        // Just above half-way between two doubles: up, where left to right gives 1.
        assert_eq!(
            sum(&[1.0, 1.1102230246251565e-16, 1e-300]),
            "1.0000000000000002"
        );
        // An overflow on the way: left to the evaluator.
        let mut s = Sum::default();
        s.add(Value::Double(f64::MAX)).unwrap();
        assert!(s.add(Value::Double(f64::MAX)).is_none());
        // Integers and decimals with doubles: a double.
        let mut s = Sum::default();
        for v in [
            Value::Integer(2),
            Value::Decimal(ONE / 2),
            Value::Double(0.25),
        ] {
            s.add(v).unwrap();
        }
        assert_eq!(s.literal().unwrap().value(), "2.75");
        assert_eq!(s.literal().unwrap().datatype(), xsd::DOUBLE);
        assert_eq!(s.average(2).unwrap().value(), "1.375");
        // An average of integers is the evaluator's decimal division.
        let mut s = Sum::default();
        s.add(Value::Integer(3)).unwrap();
        let a = s.average(2).unwrap();
        assert_eq!((a.value(), a.datatype()), ("1.5", xsd::DECIMAL));
        let mut s = Sum::default();
        s.add(Value::Integer(1)).unwrap();
        assert!(
            s.average(3)
                .unwrap()
                .value()
                .starts_with("0.333333333333333333")
        );
    }

    #[test]
    fn rounding() {
        let d = |x: f64| Value::Decimal((x * 1e18) as i128);
        assert_eq!(unary(Unary::Round, d(2.5)), Some(d(3.0)));
        assert_eq!(unary(Unary::Round, d(-2.5)), Some(d(-2.0)));
        assert_eq!(unary(Unary::Ceil, d(-2.5)), Some(d(-2.0)));
        assert_eq!(unary(Unary::Floor, d(-2.5)), Some(d(-3.0)));
    }
}
