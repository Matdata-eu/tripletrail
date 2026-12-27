//! What `measure=` adds up beside the counts of the facets: the lengths of the features' lines
//! (`km`, #591) and the numbers of range facets (`sums`, #2163), per value, per combination of
//! values, for the features without a value and for all of them.
//!
//! The features counted are read from the collection's facet index in one pass per facet,
//! whatever is added up.

use super::{Params, km};
use crate::HttpError;
use crate::facet_index::Index;
use crate::ogc::{Collection, Facet};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The number facets one request adds up, at most.
const MAX_SUMS: usize = 16;

/// The keys that `measure=` names as `sum:{key}`, each once and sorted.
pub(super) fn keys_of(list: &str) -> Vec<String> {
    let keys: BTreeSet<&str> = list
        .split(',')
        .filter_map(|m| m.trim().strip_prefix("sum:"))
        .map(str::trim)
        .collect();
    keys.into_iter().map(str::to_owned).collect()
}

/// Whether the numbers of a facet can be added up: a range of numbers, not of dates or years.
fn adds_up(facet: &Facet) -> bool {
    const DATES: [&str; 6] = [
        "date",
        "dateTime",
        "dateTimeStamp",
        "time",
        "gYear",
        "gYearMonth",
    ];
    let kind = facet
        .datatype
        .as_deref()
        .and_then(|d| d.strip_prefix("http://www.w3.org/2001/XMLSchema#"));
    facet.range && !facet.mixed_dates && !kind.is_some_and(|k| DATES.contains(&k))
}

/// Refuses a `sum:{key}` of a key that none of `collections` can add up, naming those they can.
pub(super) fn check(params: &Params, collections: &[&Collection]) -> Result<(), HttpError> {
    let keys = keys_of(params.get("measure").unwrap_or_default());
    if keys.len() > MAX_SUMS {
        return Err(HttpError::bad_request(format!(
            "measure: more than {MAX_SUMS} sums"
        )));
    }
    let known: BTreeSet<&str> = collections
        .iter()
        .flat_map(|c| &c.facets)
        .filter(|f| adds_up(f))
        .map(|f| f.key.as_str())
        .collect();
    let Some(unknown) = keys.iter().find(|k| !known.contains(k.as_str())) else {
        return Ok(());
    };
    let known: Vec<&str> = known.into_iter().collect();
    Err(HttpError::bad_request(if known.is_empty() {
        format!("measure: sum:{unknown}: the collection has no range facet of numbers")
    } else {
        format!(
            "measure: sum:{unknown} is no range facet of numbers; these are: {}",
            known.join(", ")
        )
    }))
}

/// The numbers of one facet, added up over some features.
#[derive(Clone, Copy, Default)]
struct Sum {
    sum: f64,
    /// The features without a finite number, and the metres of their lines.
    none: (u64, f64),
    /// Those whose number is 0.
    zero: (u64, f64),
}

/// What a request adds up over some features: how many they are, the metres of their lines and
/// the [`Sum`] of each facet of the [`Adding`].
#[derive(Clone)]
pub(crate) struct Tally {
    pub(crate) count: u64,
    metres: f64,
    sums: Vec<Sum>,
}

/// What a request adds up in one collection.
pub(crate) struct Adding {
    /// `measure=length`.
    lengths: bool,
    /// Per `sum:{key}` that the collection has: the key, and the highest finite number of each
    /// feature of its index (NaN without one). None when the index does not hold the facet, or
    /// there is no index: the sum is then unknown.
    sums: Vec<(String, Option<Vec<f64>>)>,
}

impl Adding {
    pub(super) fn new(
        lengths: bool,
        keys: &[String],
        collection: &Collection,
        index: Option<&Index>,
    ) -> Self {
        let sums = collection
            .facets
            .iter()
            .filter(|f| keys.contains(&f.key) && adds_up(f))
            .map(|f| (f.key.clone(), index.and_then(|i| i.highest(&f.key))))
            .collect();
        Self { lengths, sums }
    }

    /// Whether there is something to add up beside the counts.
    pub(super) fn any(&self) -> bool {
        self.lengths || !self.sums.is_empty()
    }

    pub(crate) fn nothing(&self) -> Tally {
        Tally {
            count: 0,
            metres: 0.0,
            sums: vec![Sum::default(); self.sums.len()],
        }
    }

    /// Adds the feature at `position`, whose lines are `metres` long, to `to`.
    pub(crate) fn add(&self, to: &mut Tally, position: u32, metres: f64) {
        to.count += 1;
        to.metres += metres;
        for ((_, numbers), sum) in self.sums.iter().zip(&mut to.sums) {
            let Some(numbers) = numbers else { continue };
            let n = numbers.get(position as usize).copied().unwrap_or(f64::NAN);
            let apart = if n.is_nan() {
                &mut sum.none
            } else if n == 0.0 {
                &mut sum.zero
            } else {
                sum.sum += n;
                continue;
            };
            apart.0 += 1;
            apart.1 += metres;
        }
    }

    /// Writes the measures into `out`, beside its count; each null when `tally` is unknown.
    pub(super) fn write(&self, out: &mut Value, tally: Option<&Tally>) {
        if self.lengths {
            out["km"] = tally.map_or(Value::Null, |t| km(t.metres));
        }
        if self.sums.is_empty() {
            return;
        }
        let apart = |(count, metres): (u64, f64)| {
            let mut out = json!({ "count": count });
            if self.lengths {
                out["km"] = km(metres);
            }
            out
        };
        let sums: Map<String, Value> = self
            .sums
            .iter()
            .enumerate()
            .map(|(i, (key, numbers))| {
                let sum = numbers.as_ref().and(tally).map(|t| t.sums[i]);
                let sum = sum.map_or(Value::Null, |s| {
                    json!({ "sum": rounded(s.sum), "none": apart(s.none), "zero": apart(s.zero) })
                });
                (key.clone(), sum)
            })
            .collect();
        out["sums"] = sums.into();
    }
}

/// `n` to 12 significant digits, so that 0.1 + 0.2 is 0.3.
fn rounded(n: f64) -> f64 {
    format!("{n:.11e}").parse().unwrap_or(n)
}

/// The keys of the sums whose facet has another unit in one of the collections `each` than in
/// another: their numbers don't add up.
pub(super) fn mixed_units(each: &[Value]) -> HashSet<String> {
    let mut units: BTreeMap<&str, HashSet<Option<&str>>> = BTreeMap::new();
    for collection in each {
        let facets = collection["facets"].as_array();
        for key in collection["sums"]
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
        {
            let facet = facets.and_then(|fs| fs.iter().find(|f| f["key"] == key.as_str()));
            units
                .entry(key)
                .or_default()
                .insert(facet.and_then(|f| f["unit"].as_str()));
        }
    }
    units
        .into_iter()
        .filter(|(_, units)| units.len() > 1)
        .map(|(key, _)| key.to_owned())
        .collect()
}

/// Adds up the `sums` of `parts`, of several collections, into `out`. A part without the facet
/// has none and is left out; an unknown one, or one of `mixed`, makes the whole null.
pub(super) fn share<'a>(
    out: &mut Value,
    parts: impl Iterator<Item = &'a Value>,
    mixed: &HashSet<String>,
) {
    let mut by_key: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for part in parts {
        for (key, sum) in part["sums"].as_object().into_iter().flatten() {
            by_key.entry(key).or_default().push(sum);
        }
    }
    if by_key.is_empty() {
        return;
    }
    let sums: Map<String, Value> = by_key
        .into_iter()
        .map(|(key, sums)| {
            let known = !mixed.contains(key) && sums.iter().all(|s| s.is_object());
            let sum = known.then(|| {
                let apart = |which: &str| {
                    let each = || sums.iter().map(|s| &s[which]);
                    let count: u64 = each().filter_map(|a| a["count"].as_u64()).sum();
                    let mut out = json!({ "count": count });
                    if each().any(|a| a.get("km").is_some()) {
                        out["km"] = super::sum_km(each().map(|a| &a["km"]));
                    }
                    out
                };
                let sum: Option<f64> = sums.iter().map(|s| s["sum"].as_f64()).sum();
                json!({ "sum": sum.map(rounded), "none": apart("none"), "zero": apart("zero") })
            });
            (key.to_owned(), sum.unwrap_or(Value::Null))
        })
        .collect();
    out["sums"] = sums.into();
}
