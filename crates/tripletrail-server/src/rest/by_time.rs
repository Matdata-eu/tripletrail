//! Conditions on dates in a search: `before`, `after`, `from`, `until` and `on` (#2214, #2215).

use oxsdatatypes::{DateTime, DayTimeDuration};
use std::str::FromStr;
use tripletrail::oxigraph::model::vocab::xsd;
use tripletrail::oxigraph::model::{Literal, NamedNodeRef};
use tripletrail::temporal::{PERIOD, period_of};

/// TripleTrail's functions.
const TT: &str = "http://w3id.org/tripletrail/fn#";

/// The operators this module writes.
pub(super) const OPERATORS: [&str; 5] = ["before", "after", "from", "until", "on"];

/// What a date `v` sorts by: when it starts.
pub(super) fn start(v: &str) -> String {
    format!("<{TT}periodStart>({v})")
}

fn end(v: &str) -> String {
    format!("<{TT}periodEnd>({v})")
}

/// The test of a date `v` against `value`: by when they are, whatever the UTC offset each is
/// written with, one without an offset at the dataset's `--time-offset`. A day, month or year is
/// its whole span, so `before` and `after` leave it out, and `from` and `until` take it in. A
/// text that is no date is compared as text.
pub(super) fn filter(op: &str, v: &str, value: &str) -> String {
    let text = super::search::literal(value);
    let as_text = match op {
        "before" => format!("STR({v}) < {text}"),
        "after" => format!("STR({v}) > {text}"),
        "from" => format!("STR({v}) >= {text}"),
        "until" => format!("(STR({v}) <= {text} || STRSTARTS(STR({v}), {text}))"),
        _ => format!("STRSTARTS(STR({v}), {text})"),
    };
    let Some((at, span)) = moment(value) else {
        return as_text;
    };
    let test = match op {
        "before" => format!("{} <= {}", end(v), start(&at)),
        "after" => format!("{} >= {}", start(v), end(&at)),
        "from" => format!("{} >= {}", start(v), start(&at)),
        "until" => format!("{} <= {}", end(v), end(&at)),
        _ => format!("<{TT}periodContains>({span}, {v})"),
    };
    format!("COALESCE({test}, {as_text})")
}

/// `text` as a literal of `datatype`, when it is a period of time.
fn typed(text: &str, datatype: NamedNodeRef<'_>) -> Option<String> {
    let literal = Literal::new_typed_literal(text, datatype);
    period_of(&literal.clone().into(), 0).map(|_| literal.to_string())
}

/// A date as typed, in SPARQL: the moment, day, month or year it names, and the span that `on`
/// means, which for a time is the hour, minute or second it is written to. `None` when it is no
/// date.
fn moment(value: &str) -> Option<(String, String)> {
    let Some((day, time)) = value.split_once(['T', ' ']) else {
        let date = [xsd::DATE, xsd::G_YEAR_MONTH, xsd::G_YEAR]
            .into_iter()
            .find_map(|d| typed(value, d))?;
        return Some((date.clone(), date));
    };
    let (clock, zone) = time.split_at(time.find(['Z', '+', '-']).unwrap_or(time.len()));
    let zone = match (zone.get(..3), zone.get(3..)) {
        (Some(h), Some(m)) if zone.len() == 5 => format!("{h}:{m}"),
        _ => zone.to_owned(),
    };
    let (clock, seconds) = match clock.len() {
        2 => (format!("{clock}:00:00"), 3600),
        5 => (format!("{clock}:00"), 60),
        _ => (clock.to_owned(), i64::from(!clock.contains('.'))),
    };
    let from = format!("{day}T{clock}{zone}");
    let at = typed(&from, xsd::DATE_TIME)?;
    if seconds == 0 {
        return Some((at.clone(), at));
    }
    let to = DateTime::from_str(&from)
        .ok()?
        .checked_add_day_time_duration(DayTimeDuration::new(seconds))?;
    let span = typed(&format!("{from}/{to}"), NamedNodeRef::new_unchecked(PERIOD))?;
    Some((at, span))
}
