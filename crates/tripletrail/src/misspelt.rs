//! Misspelt names in TripleTrail's own namespaces (#723): a function call or a triple
//! pattern's predicate whose IRI is in `tt:` (`http://w3id.org/tripletrail/fn#`) or `st:`
//! (`http://w3id.org/tripletrail/st#`) and that TripleTrail does not define is refused before
//! the query runs, naming the nearest name it does define (`tt:serach` → `tt:search`). Without
//! this, a misspelt property function matched nothing (an empty answer) and a misspelt
//! function failed as an unsupported function. A predicate the data itself uses is left alone.

use spargebra::Query;
use spargebra::algebra::{Expression, Function, GraphPattern, PropertyPathExpression};
use spargebra::term::NamedNodePattern;
use std::collections::BTreeSet;
use std::sync::OnceLock;

/// The namespaces checked, with the prefix the message writes them with.
const NAMESPACES: [(&str, &str); 2] = [
    ("http://w3id.org/tripletrail/fn#", "tt:"),
    ("http://w3id.org/tripletrail/st#", "st:"),
];

/// Every name TripleTrail defines in [`NAMESPACES`]: functions, aggregates, property
/// functions, datatypes and the internal functions its rewrites call.
fn known() -> &'static BTreeSet<String> {
    static KNOWN: OnceLock<BTreeSet<String>> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let names = crate::extension_functions()
            .into_iter()
            .chain(crate::extension_aggregates())
            .chain(crate::propfn::property_functions())
            .chain(crate::xfn::functions().into_iter().map(|(n, _)| n))
            .chain(crate::ttfn::functions().into_iter().map(|(n, _)| n))
            .chain(
                crate::temporal::functions(Default::default())
                    .into_iter()
                    .map(|(n, _)| n),
            )
            .chain(crate::statagg::aggregates().into_iter().map(|(n, _)| n))
            .map(|n| n.into_string());
        let fixed = [
            crate::text::SEARCH,
            crate::text::NEAREST,
            crate::statagg::ARGUMENTS,
            crate::vector::VECTOR,
            crate::temporal::PERIOD,
            crate::owltime::PARTS,
            // A stored network's query, read as data by the pgr SERVICE.
            "http://w3id.org/tripletrail/fn#edgeQuery",
        ];
        names
            .chain(fixed.into_iter().map(str::to_owned))
            .filter(|n| NAMESPACES.iter().any(|(ns, _)| n.starts_with(ns)))
            .collect()
    })
}

/// The namespace of `iri` among [`NAMESPACES`], and its local name.
fn split(iri: &str) -> Option<(&'static str, &'static str, &str)> {
    NAMESPACES
        .iter()
        .find_map(|&(ns, prefix)| iri.strip_prefix(ns).map(|local| (ns, prefix, local)))
}

use tripletrail_store::names::distance;

/// Of `candidates`, the one nearest to `name`: one that differs in case only, or by two edits
/// (insertions, deletions, substitutions) at most; the fewest edits win, then the first in
/// order. None when none is that near. For "did you mean" hints (#723, #724).
pub fn nearest_name<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    candidates
        .into_iter()
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, c)| c)
}

/// The defined name nearest to the local name `local` in namespace `ns` (see
/// [`nearest_name`]).
fn nearest(ns: &str, local: &str) -> Option<String> {
    nearest_name(local, known().iter().filter_map(|n| n.strip_prefix(ns))).map(str::to_owned)
}

/// The warning for a call of `iri`, a function outside [`NAMESPACES`] that none of `known`
/// is (#897): it is evaluated as an error, as in Jena. Names the one of `known` in the same
/// namespace that is nearest, as [`nearest`] does. For a name in `rail:`, whose functions are in
/// `tt:` and `pgr:` now (#1934), the nearest one there.
pub(crate) fn unknown_function<'a>(iri: &str, known: impl Iterator<Item = &'a str>) -> String {
    let split_at = iri.rfind(['#', '/']).map_or(0, |i| i + 1);
    let (ns, local) = iri.split_at(split_at);
    let spaces: &[&str] = if ns == tripletrail_geo::RAIL {
        &[crate::ttfn::MG, tripletrail_pgr::PGR]
    } else if ns.is_empty() {
        &[]
    } else {
        &[ns]
    };
    let near = known
        .filter_map(|n| Some((n, spaces.iter().find_map(|ns| n.strip_prefix(ns))?)))
        .map(|(n, candidate)| (distance(local, candidate), candidate, n))
        .filter(|(d, ..)| *d <= 2)
        .min()
        .map(|(_, _, n)| n);
    match near {
        Some(n) => format!(
            "unknown function <{iri}> evaluated as an error (its value unbound); did you mean <{n}>?"
        ),
        None => format!("unknown function <{iri}> evaluated as an error (its value unbound)"),
    }
}

/// The message for the undefined `iri`, used as `what` (a function, a property function).
fn message(iri: &str, what: &str) -> Option<String> {
    let (ns, prefix, local) = split(iri)?;
    if known().contains(iri) {
        return None;
    }
    Some(match nearest(ns, local) {
        Some(n) => format!(
            "TripleTrail has no {what} {prefix}{local} (<{iri}>); did you mean {prefix}{n}?"
        ),
        None => format!(
            "TripleTrail has no {what} {prefix}{local} (<{iri}>); see the functions reference for the names it defines"
        ),
    })
}

/// Refuses `query` when it calls a function or uses a predicate in TripleTrail's namespaces
/// that TripleTrail does not define: the message names the nearest defined one. `defined`
/// says whether a function is the caller's own (a user-defined function), and `in_data`
/// whether the data uses a predicate.
pub(crate) fn check(
    query: &Query,
    defined: &dyn Fn(&str) -> bool,
    in_data: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    let pattern = match query {
        Query::Select { pattern, .. }
        | Query::Ask { pattern, .. }
        | Query::Describe { pattern, .. }
        | Query::Construct { pattern, .. } => pattern,
    };
    // Such a call has no value, as a call with an argument of the wrong kind: the answer says so
    // (#2440), or the log when nobody asks what there is to say.
    let notes = tripletrail_geo::mixed_crs_notes();
    check_pattern(pattern, defined, in_data, &|message| match &notes {
        Some(notes) => notes.note_query(format!("The {message}: such a call has no value.")),
        None => log(message),
    })
}

/// Says once for each query or update what is wrong with it, as for an unknown function (#2242).
fn log(message: &str) {
    tripletrail_geo::messages::warning(format_args!("tripletrail: {message}"));
}

/// [`check`] for the `WHERE` patterns of an update's operations: a misspelt property function
/// there matched nothing, so the update wrote nothing, silently. Its templates are the data it
/// writes, and are left alone; a predicate an earlier operation of the same request writes
/// counts as data.
pub(crate) fn check_update(
    update: &spargebra::Update,
    defined: &dyn Fn(&str) -> bool,
    in_data: &dyn Fn(&str) -> bool,
) -> Result<(), String> {
    use spargebra::GraphUpdateOperation as Op;
    // What the operations before one write: their predicates are data by the time it runs.
    let mut written = std::collections::HashSet::new();
    for operation in &update.operations {
        match operation {
            Op::InsertData { data } => {
                written.extend(data.iter().map(|q| q.predicate.as_str().to_owned()));
            }
            Op::DeleteInsert {
                insert, pattern, ..
            } => {
                let in_data = |iri: &str| written.contains(iri) || in_data(iri);
                check_pattern(pattern, defined, &in_data, &log)?;
                written.extend(insert.iter().filter_map(|q| match &q.predicate {
                    NamedNodePattern::NamedNode(n) => Some(n.as_str().to_owned()),
                    NamedNodePattern::Variable(_) => None,
                }));
            }
            // A load may write any predicate: the operations after it are not checked.
            Op::Load { .. } => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

fn check_pattern(
    pattern: &GraphPattern,
    defined: &dyn Fn(&str) -> bool,
    in_data: &dyn Fn(&str) -> bool,
    say: &dyn Fn(&str),
) -> Result<(), String> {
    let mut found = None;
    let mut wrong_counts = BTreeSet::new();
    walk(pattern, &mut |iri, used| {
        if found.is_some() || defined(iri) {
            return;
        }
        if let Use::Call(count) = used {
            wrong_counts.extend(crate::argument_counts::wrong(iri, count));
        }
        let predicate = matches!(used, Use::Predicate);
        let what = if predicate {
            "property function"
        } else {
            "function"
        };
        if let Some(m) = message(iri, what)
            && !(predicate && in_data(iri))
        {
            found = Some(m);
        }
    });
    wrong_counts.iter().for_each(|message| say(message));
    found.map_or(Ok(()), Err)
}

/// How a query uses an IRI.
#[derive(Clone, Copy)]
enum Use {
    Predicate,
    Aggregate,
    /// A function, with this number of arguments.
    Call(usize),
}

/// Calls `f` with each function, aggregate and predicate IRI of `p`.
fn walk(p: &GraphPattern, f: &mut dyn FnMut(&str, Use)) {
    use GraphPattern as G;
    match p {
        G::Bgp { patterns } => {
            for t in patterns {
                if let NamedNodePattern::NamedNode(n) = &t.predicate {
                    f(n.as_str(), Use::Predicate);
                }
            }
        }
        G::Path { path, .. } => path_names(path, f),
        G::Values { .. } => {}
        G::Join { left, right }
        | G::Lateral { left, right }
        | G::Union { left, right }
        | G::Minus { left, right } => {
            walk(left, f);
            walk(right, f);
        }
        G::LeftJoin {
            left,
            right,
            expression,
        } => {
            walk(left, f);
            walk(right, f);
            if let Some(e) = expression {
                expression_names(e, f);
            }
        }
        G::Filter { expr, inner } => {
            walk(inner, f);
            expression_names(expr, f);
        }
        G::Extend {
            inner, expression, ..
        } => {
            walk(inner, f);
            expression_names(expression, f);
        }
        G::OrderBy { inner, expression } => {
            walk(inner, f);
            for o in expression {
                match o {
                    spargebra::algebra::OrderExpression::Asc(e)
                    | spargebra::algebra::OrderExpression::Desc(e) => expression_names(e, f),
                }
            }
        }
        G::Group {
            inner, aggregates, ..
        } => {
            walk(inner, f);
            for (_, a) in aggregates {
                if let spargebra::algebra::AggregateExpression::FunctionCall {
                    name, expr, ..
                } = a
                {
                    if let spargebra::algebra::AggregateFunction::Custom(n) = name {
                        f(n.as_str(), Use::Aggregate);
                    }
                    expression_names(expr, f);
                }
            }
        }
        G::Graph { inner, .. }
        | G::Project { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. } => walk(inner, f),
        // A SERVICE's patterns are in its own vocabulary (`st:function` for the
        // set-returning `ST_*` service, say), or another endpoint's.
        G::Service { .. } => {}
    }
}

fn path_names(path: &PropertyPathExpression, f: &mut dyn FnMut(&str, Use)) {
    use PropertyPathExpression as P;
    match path {
        P::NamedNode(n) => f(n.as_str(), Use::Predicate),
        P::Reverse(p) | P::ZeroOrMore(p) | P::OneOrMore(p) | P::ZeroOrOne(p) => path_names(p, f),
        P::Bounded { path, .. } => path_names(path, f),
        P::Sequence(a, b) | P::Alternative(a, b) => {
            path_names(a, f);
            path_names(b, f);
        }
        P::NegatedPropertySet(_) => {}
    }
}

fn expression_names(e: &Expression, f: &mut dyn FnMut(&str, Use)) {
    match e {
        Expression::FunctionCall(Function::Custom(n), arguments) => {
            f(n.as_str(), Use::Call(arguments.len()));
        }
        Expression::Exists(p) => walk(p, f),
        _ => {}
    }
    crate::udf::expression_children_ref(e, &mut |c| expression_names(c, f));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_function_s_warning_names_the_nearest_in_its_namespace() {
        let geof = "http://www.opengis.net/def/function/geosparql/";
        let known = [format!("{geof}sfIntersects"), format!("{geof}sfWithin")];
        let names = || known.iter().map(String::as_str);
        assert_eq!(
            unknown_function(&format!("{geof}sfIntersect"), names()),
            format!(
                "unknown function <{geof}sfIntersect> evaluated as an error (its value \
                 unbound); did you mean <{geof}sfIntersects>?"
            )
        );
        // Our own names moved from rail: to tt: (#1934).
        let own = [
            "http://w3id.org/tripletrail/rail#locate",
            "http://w3id.org/tripletrail/fn#locate",
        ];
        assert!(
            unknown_function("http://w3id.org/tripletrail/rail#locat", own.into_iter())
                .ends_with("did you mean <http://w3id.org/tripletrail/fn#locate>?")
        );
        // Another namespace's name is not offered, however near.
        assert_eq!(
            unknown_function("http://example.com/fn#sfIntersect", names()),
            "unknown function <http://example.com/fn#sfIntersect> evaluated as an error (its \
             value unbound)"
        );
    }

    #[test]
    fn the_nearest_name_differs_in_case_or_by_two_edits() {
        let tt = NAMESPACES[0].0;
        assert_eq!(nearest(tt, "serach").as_deref(), Some("search"));
        assert_eq!(nearest(tt, "cosin").as_deref(), Some("cosine"));
        assert_eq!(nearest(tt, "SEARCH").as_deref(), Some("search"));
        assert_eq!(nearest(tt, "somethingelse"), None);
        assert!(message(&format!("{tt}search"), "property function").is_none());
        let names = ["name", "label", "comment"];
        assert_eq!(nearest_name("nmae", names), Some("name"));
        assert_eq!(nearest_name("LABEL", names), Some("label"));
        assert_eq!(nearest_name("description", names), None);
    }
}
