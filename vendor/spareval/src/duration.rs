//! tripletrail (#2221): durations added up, averaged, and multiplied or divided, as
//! `op:multiply-dayTimeDuration`, `op:divide-dayTimeDuration`,
//! `op:divide-dayTimeDuration-by-dayTimeDuration`, those of `xsd:yearMonthDuration`, `fn:sum` and
//! `fn:avg` of XPath do. An `xsd:duration` takes part when it has months or seconds, not both.

use crate::dataset::{ExpressionTerm, decimal_divide};
use crate::expression::big_to_decimal;
use oxsdatatypes::{DayTimeDuration, Decimal, Double, Duration, YearMonthDuration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Any,
    YearMonth,
    DayTime,
}

/// A duration as months and seconds, of which the signs may differ while it is a sum.
#[derive(Clone, Copy)]
pub(crate) struct Parts {
    kind: Kind,
    months: i64,
    seconds: Decimal,
}

impl Parts {
    pub(crate) fn of(term: &ExpressionTerm) -> Option<Self> {
        let (kind, duration) = match term {
            ExpressionTerm::DurationLiteral(d) => (Kind::Any, *d),
            ExpressionTerm::YearMonthDurationLiteral(d) => (Kind::YearMonth, (*d).into()),
            ExpressionTerm::DayTimeDurationLiteral(d) => (Kind::DayTime, (*d).into()),
            _ => return None,
        };
        // The months, then the seconds.
        let bytes = duration.to_be_bytes();
        Some(Self {
            kind,
            months: i64::from_be_bytes(bytes[..8].try_into().ok()?),
            seconds: Decimal::from_be_bytes(bytes[8..].try_into().ok()?),
        })
    }

    pub(crate) fn plus(self, other: Self) -> Option<Self> {
        Some(Self {
            kind: if self.kind == other.kind {
                self.kind
            } else {
                Kind::Any
            },
            months: self.months.checked_add(other.months)?,
            seconds: self.seconds.checked_add(other.seconds)?,
        })
    }

    /// The literal, or `None` when the months and the seconds have different signs.
    pub(crate) fn term(self) -> Option<ExpressionTerm> {
        Some(match self.kind {
            Kind::Any => {
                ExpressionTerm::DurationLiteral(Duration::new(self.months, self.seconds).ok()?)
            }
            Kind::YearMonth => {
                ExpressionTerm::YearMonthDurationLiteral(YearMonthDuration::new(self.months))
            }
            Kind::DayTime => {
                ExpressionTerm::DayTimeDurationLiteral(DayTimeDuration::new(self.seconds))
            }
        })
    }

    fn both(&self) -> bool {
        self.months != 0 && self.seconds != Decimal::default()
    }

    /// Times `by`, or divided by it. Months are rounded, halves up.
    fn scaled(self, by: Number, divide: bool) -> Option<Self> {
        if self.both() {
            return None;
        }
        let apply = |v: Decimal| match by {
            Number::Exact(n) if divide && n == Decimal::default() => None,
            // `checked_div` gives nothing for some quotients of 0.
            Number::Exact(_) if divide && v == Decimal::default() => Some(v),
            Number::Exact(n) if divide => v.checked_div(n),
            Number::Exact(n) => v
                .checked_mul(n)
                // More digits than a decimal holds.
                .or_else(|| rounded(f64::from(Double::from(v)) * f64::from(Double::from(n)))),
            Number::Double(n) if n.is_nan() || divide && n == 0.0 => None,
            Number::Double(n) => {
                let v = f64::from(Double::from(v));
                rounded(if divide { v / n } else { v * n })
            }
        };
        let months = apply(Decimal::from(self.months))?.checked_round()?;
        Some(Self {
            kind: self.kind,
            months: i64::from(oxsdatatypes::Integer::try_from(months).ok()?),
            seconds: apply(self.seconds)?,
        })
    }

    pub(crate) fn average(self, count: i64) -> Option<Self> {
        self.scaled(Number::Exact(Decimal::from(count)), true)
    }
}

/// A computed number as a decimal, with the digits that tell it apart from other doubles.
fn rounded(v: f64) -> Option<Decimal> {
    if !v.is_finite() {
        return None;
    }
    let exact = || Decimal::try_from(Double::from(v)).ok();
    v.to_string().parse().ok().or_else(exact)
}

#[derive(Clone, Copy)]
enum Number {
    Exact(Decimal),
    Double(f64),
}

impl Number {
    fn of(term: &ExpressionTerm) -> Option<Self> {
        Some(match term {
            ExpressionTerm::IntegerLiteral(v) => Self::Exact(Decimal::from(*v)),
            ExpressionTerm::BigIntegerLiteral(v) => Self::Exact(big_to_decimal(*v)?),
            ExpressionTerm::DecimalLiteral(v) => Self::Exact(*v),
            ExpressionTerm::FloatLiteral(v) => Self::Double(Double::from(*v).into()),
            ExpressionTerm::DoubleLiteral(v) => Self::Double((*v).into()),
            _ => return None,
        })
    }
}

/// `a * b` when one is a duration and the other a number.
pub(crate) fn multiply(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<ExpressionTerm> {
    let (duration, number) = match Parts::of(a) {
        Some(d) => (d, Number::of(b)?),
        None => (Parts::of(b)?, Number::of(a)?),
    };
    duration.scaled(number, false)?.term()
}

/// `a / b` when `a` is a duration: a duration for a number `b`, a decimal for a duration.
pub(crate) fn divide(a: &ExpressionTerm, b: &ExpressionTerm) -> Option<ExpressionTerm> {
    let a = Parts::of(a)?;
    let Some(b) = Parts::of(b) else {
        return a.scaled(Number::of(b)?, true)?.term();
    };
    let of = |kind| a.kind == kind || b.kind == kind;
    if of(Kind::YearMonth) && of(Kind::DayTime) || a.both() || b.both() {
        return None;
    }
    if a.months == 0 && b.months == 0 {
        decimal_divide(a.seconds, b.seconds)
    } else if a.seconds == Decimal::default() && b.seconds == Decimal::default() {
        decimal_divide(Decimal::from(a.months), Decimal::from(b.months))
    } else {
        None
    }
}
