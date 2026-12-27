//! Why a query has no results (#724): an opt-in explanation, asked for after a query answered
//! nothing. Each triple pattern, the joins of a pattern group and each `FILTER` are tried
//! again on their own as small probe queries (`LIMIT`), and what they find is told as hints:
//! a predicate that is not in the data (with the nearest one that is), or only in another
//! graph; a literal written as another type or language than the data's; subject and object
//! swapped; two patterns that match apart but not together; a filter condition that is never
//! true.
//!
//! Two groups that each match but not together across a join (a group and a `GRAPH { … }`
//! block, or a sub-select) get no hint yet; paths and `VALUES` are left alone, and so is a
//! `SERVICE` but for the routing one: that says itself why it had no rows (its edges, or a
//! start or an end that is not in the network), and its edges query is then tried like the rest.
//!
//! A probe that only adds detail (the nearest predicate, a literal of another type, examples)
//! and fails or runs out of time leaves that detail out; the finding stays.
//!
//! The probes are SPARQL queries run by the caller's own `run`, so they see what the caller's
//! queries see (graph grants, row rules, the time budget) and nothing more. Nothing here runs
//! unless asked: a query pays nothing.

use oxigraph::model::{Literal, Term};
use spargebra::algebra::{Expression, GraphPattern};
use spargebra::term::{NamedNodePattern, TermPattern, TriplePattern, Variable};
use spargebra::{Query, SparqlParser};
use std::sync::Arc;
use tripletrail_geo::{EmptyCall, MixedCrs, noting_mixed_crs};

/// One finding about why the query has no results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// What was found: `predicate-unknown`, `predicate-other-graph`, `literal-type`,
    /// `literal-language`, `object-not-found`, `swapped`, `join-empty` or
    /// `filter-never-true`; of a routing call `edges-empty`, `start-not-in-network`,
    /// `end-not-in-network`, `via-not-in-network` or `no-way-between`.
    pub kind: &'static str,
    /// The part of the query it is about: a triple pattern, the patterns of a join, or a
    /// filter condition, in SPARQL.
    pub pattern: String,
    /// The finding, in a sentence.
    pub message: String,
    /// What to write instead, when there is one (a predicate, a literal).
    pub suggestion: Option<String>,
    /// A few values from the data that show it.
    pub examples: Vec<String>,
}

/// What [`explain`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Explanation {
    /// Whether the query does have results (nothing to explain).
    pub has_results: bool,
    pub hints: Vec<Hint>,
}

/// Runs a SELECT query as the caller: its rows, the values in the order of its projection.
pub type Run<'a> = dyn FnMut(&str) -> Result<Vec<Vec<Option<Term>>>, String> + 'a;

/// How many values a probe reads to show as examples.
const EXAMPLES: usize = 3;
/// How many predicates are read to find the nearest to an unknown one.
const PREDICATES: usize = 10_000;
/// How many patterns of one group are joined one by one to find where the join empties.
const JOINED: usize = 16;

/// Explains why `query` (a SELECT, ASK, CONSTRUCT or DESCRIBE, with `base`) has no
/// results, with `run` for its probes.
pub fn explain(query: &str, base: Option<&str>, run: &mut Run<'_>) -> Result<Explanation, String> {
    let mut parser = SparqlParser::new();
    if let Some(base) = base {
        parser = parser.with_base_iri(base).map_err(|e| e.to_string())?;
    }
    let query = parser.parse_query(query).map_err(|e| e.to_string())?;
    let (Query::Select {
        dataset,
        pattern,
        base_iri,
    }
    | Query::Ask {
        dataset,
        pattern,
        base_iri,
    }
    | Query::Construct {
        dataset,
        pattern,
        base_iri,
        ..
    }
    | Query::Describe {
        dataset,
        pattern,
        base_iri,
    }) = query;
    let mut probes = Probes {
        dataset,
        base_iri: base_iri.map(|i| i.into_inner()),
        run,
        empty_calls: Vec::new(),
    };
    let notes = Arc::new(MixedCrs::asking_why_empty());
    if noting_mixed_crs(Some(Arc::clone(&notes)), || probes.any(&pattern))? {
        return Ok(Explanation {
            has_results: true,
            hints: Vec::new(),
        });
    }
    probes.empty_calls = notes.empty_calls();
    let mut hints = Vec::new();
    probes.walk(&pattern, None, &mut hints)?;
    Ok(Explanation {
        has_results: false,
        hints,
    })
}

struct Probes<'a, 'b> {
    dataset: Option<spargebra::algebra::QueryDataset>,
    base_iri: Option<String>,
    run: &'a mut Run<'b>,
    /// Why routing calls of the query had no rows, until a hint tells it.
    empty_calls: Vec<EmptyCall>,
}

impl Probes<'_, '_> {
    /// The rows of `pattern` projected on `variables`, at most `limit`.
    fn rows(
        &mut self,
        pattern: &GraphPattern,
        variables: &[Variable],
        limit: usize,
    ) -> Result<Vec<Vec<Option<Term>>>, String> {
        let query = Query::Select {
            dataset: self.dataset.clone(),
            pattern: GraphPattern::Slice {
                inner: Box::new(GraphPattern::Distinct {
                    inner: Box::new(GraphPattern::Project {
                        inner: Box::new(pattern.clone()),
                        variables: variables.to_vec(),
                    }),
                }),
                start: 0,
                length: Some(limit),
            },
            base_iri: self
                .base_iri
                .as_deref()
                .and_then(|i| oxiri::Iri::parse(i.to_owned()).ok()),
        };
        (self.run)(&query.to_string())
    }

    /// Whether `pattern` has a row.
    fn any(&mut self, pattern: &GraphPattern) -> Result<bool, String> {
        Ok(!self.rows(pattern, &[], 1)?.is_empty())
    }

    /// The hints of `pattern`, read in the graph `graph` (`None`: the query's default graph).
    fn walk(
        &mut self,
        pattern: &GraphPattern,
        graph: Option<&NamedNodePattern>,
        hints: &mut Vec<Hint>,
    ) -> Result<(), String> {
        use GraphPattern as P;
        match pattern {
            P::Bgp { patterns } => self.group(patterns, graph, hints),
            P::Join { left, right } | P::Lateral { left, right } => {
                self.walk(left, graph, hints)?;
                self.walk(right, graph, hints)
            }
            // The optional and subtracted sides never empty an answer.
            P::LeftJoin { left, .. } | P::Minus { left, .. } => self.walk(left, graph, hints),
            P::Union { left, right } => {
                self.walk(left, graph, hints)?;
                self.walk(right, graph, hints)
            }
            P::Graph { name, inner } => self.walk(inner, Some(name), hints),
            P::Filter { expr, inner } => {
                let before = hints.len();
                self.walk(inner, graph, hints)?;
                if hints.len() == before {
                    self.filter(expr, inner, graph, hints)?;
                }
                Ok(())
            }
            P::Extend { inner, .. }
            | P::OrderBy { inner, .. }
            | P::Project { inner, .. }
            | P::Distinct { inner }
            | P::Reduced { inner }
            | P::Slice { inner, .. }
            | P::Group { inner, .. } => self.walk(inner, graph, hints),
            P::Service { name, inner, .. } => {
                if matches!(name, NamedNodePattern::NamedNode(n) if n.as_str() == crate::PGR_SERVICE)
                {
                    self.routing(inner, hints)?;
                }
                Ok(())
            }
            P::Path { .. } | P::Values { .. } => Ok(()),
        }
    }

    /// What the query's routing calls said of having no rows, once for all of them, and what
    /// empties the edges query of `call`.
    fn routing(&mut self, call: &GraphPattern, hints: &mut Vec<Hint>) -> Result<(), String> {
        for reason in std::mem::take(&mut self.empty_calls) {
            hints.push(Hint {
                kind: reason.kind,
                pattern: reason.about,
                message: reason.message,
                suggestion: None,
                examples: reason.examples,
            });
        }
        let mut edges = Vec::new();
        edge_queries(call, &mut edges);
        for query in edges {
            if !self.any(query)? {
                self.walk(query, None, hints)?;
            }
        }
        Ok(())
    }

    /// `patterns` in `graph`, as a pattern of its own.
    fn in_graph(patterns: Vec<TriplePattern>, graph: Option<&NamedNodePattern>) -> GraphPattern {
        let bgp = GraphPattern::Bgp { patterns };
        match graph {
            Some(name) => GraphPattern::Graph {
                name: name.clone(),
                inner: Box::new(bgp),
            },
            None => bgp,
        }
    }

    /// A group of triple patterns: each one on its own, then joined one by one.
    fn group(
        &mut self,
        patterns: &[TriplePattern],
        graph: Option<&NamedNodePattern>,
        hints: &mut Vec<Hint>,
    ) -> Result<(), String> {
        // A pattern without matches is the cause: the join step would blame the patterns
        // around it.
        let mut unmatched = false;
        for triple in patterns {
            if !self.any(&Self::in_graph(vec![triple.clone()], graph))? {
                unmatched = true;
                self.triple(triple, graph, hints)?;
            }
        }
        if unmatched {
            return Ok(());
        }
        for k in 2..=patterns.len().min(JOINED) {
            if self.any(&Self::in_graph(patterns[..k].to_vec(), graph))? {
                continue;
            }
            let last = &patterns[k - 1];
            let earlier = &patterns[..k - 1];
            let shared: Vec<Variable> = variables(std::slice::from_ref(last))
                .into_iter()
                .filter(|v| variables(earlier).contains(v))
                .collect();
            let mut examples = Vec::new();
            for v in &shared {
                for (side, part) in [("before", earlier), ("in it", std::slice::from_ref(last))] {
                    let rows = self
                        .rows(
                            &Self::in_graph(part.to_vec(), graph),
                            std::slice::from_ref(v),
                            EXAMPLES,
                        )
                        .unwrap_or_default();
                    let values: Vec<String> = rows
                        .iter()
                        .filter_map(|r| r[0].as_ref())
                        .map(Term::to_string)
                        .collect();
                    if let Some(kind) = rows.iter().find_map(|r| r[0].as_ref()).map(kind_of) {
                        examples.push(format!("{v} {side}: {kind}, such as {}", values.join(", ")));
                    }
                }
            }
            let names: Vec<String> = shared.iter().map(ToString::to_string).collect();
            hints.push(Hint {
                kind: "join-empty",
                pattern: patterns[..k]
                    .iter()
                    .map(|t| format!("{t} ."))
                    .collect::<Vec<_>>()
                    .join(" "),
                message: if names.is_empty() {
                    format!(
                        "{last} matches, and the patterns before it match, but not together: \
                         they share no variable"
                    )
                } else {
                    format!(
                        "{last} matches, and the patterns before it match, but no value of {} \
                         is on both sides",
                        names.join(", ")
                    )
                },
                suggestion: None,
                examples,
            });
            break;
        }
        Ok(())
    }

    /// One triple pattern without matches.
    fn triple(
        &mut self,
        triple: &TriplePattern,
        graph: Option<&NamedNodePattern>,
        hints: &mut Vec<Hint>,
    ) -> Result<(), String> {
        let (s, o) = (Variable::new_unchecked("s"), Variable::new_unchecked("o"));
        let NamedNodePattern::NamedNode(p) = &triple.predicate else {
            hints.push(Hint {
                kind: "object-not-found",
                pattern: triple.to_string(),
                message: format!("{triple} has no match: no triple of the data has these terms"),
                suggestion: None,
                examples: Vec::new(),
            });
            return Ok(());
        };
        let any_use = TriplePattern {
            subject: s.clone().into(),
            predicate: p.clone().into(),
            object: o.clone().into(),
        };
        if !self.any(&Self::in_graph(vec![any_use.clone()], graph))? {
            return self.unknown_predicate(triple, p, graph, hints);
        }
        // The predicate is used: the subject or the object is what doesn't match.
        if let TermPattern::Literal(literal) = &triple.object {
            let same_text = GraphPattern::Filter {
                expr: Expression::Equal(
                    Box::new(Expression::FunctionCall(
                        spargebra::algebra::Function::Str,
                        vec![Expression::Variable(o.clone())],
                    )),
                    Box::new(Expression::Literal(Literal::new_simple_literal(
                        literal.value(),
                    ))),
                ),
                inner: Box::new(Self::in_graph(
                    vec![TriplePattern {
                        object: o.clone().into(),
                        ..triple.clone()
                    }],
                    graph,
                )),
            };
            let found: Vec<Term> = self
                .rows(&same_text, std::slice::from_ref(&o), EXAMPLES)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|mut r| r.pop().flatten())
                .collect();
            if let Some(Term::Literal(other)) = found.first() {
                let language = other.language().is_some() || literal.language().is_some();
                hints.push(Hint {
                    kind: if language {
                        "literal-language"
                    } else {
                        "literal-type"
                    },
                    pattern: triple.to_string(),
                    message: format!(
                        "The data has {other} where the query has {literal}: the same text, \
                         but {}",
                        if language {
                            "another language tag"
                        } else {
                            "another datatype"
                        }
                    ),
                    suggestion: Some(other.to_string()),
                    examples: found.iter().map(Term::to_string).collect(),
                });
                return Ok(());
            }
        }
        // Subject and object swapped: the pattern matches the other way round.
        if !matches!(triple.object, TermPattern::Literal(_)) {
            let swapped = TriplePattern {
                subject: triple.object.clone(),
                predicate: triple.predicate.clone(),
                object: triple.subject.clone(),
            };
            if self.any(&Self::in_graph(vec![swapped.clone()], graph))? {
                hints.push(Hint {
                    kind: "swapped",
                    pattern: triple.to_string(),
                    message: format!(
                        "{triple} has no match, but {swapped} has: are the subject and the \
                         object swapped?"
                    ),
                    suggestion: Some(swapped.to_string()),
                    examples: Vec::new(),
                });
                return Ok(());
            }
        }
        // What the predicate's values look like there.
        let mut sample = triple.clone();
        let shown = if matches!(triple.object, TermPattern::Variable(_)) {
            sample.subject = s.clone().into();
            s
        } else {
            sample.object = o.clone().into();
            o
        };
        let examples: Vec<String> = self
            .rows(&Self::in_graph(vec![sample], graph), &[shown], EXAMPLES)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut r| r.pop().flatten())
            .map(|t| t.to_string())
            .collect();
        hints.push(Hint {
            kind: "object-not-found",
            pattern: triple.to_string(),
            message: if examples.is_empty() {
                format!("{p} is in the data, but not with this subject")
            } else {
                format!("{p} is in the data, but not with these terms; the examples are its values")
            },
            suggestion: None,
            examples,
        });
        Ok(())
    }

    /// A predicate with no triple where the pattern reads: in another graph, or another
    /// namespace or spelling.
    fn unknown_predicate(
        &mut self,
        triple: &TriplePattern,
        p: &oxigraph::model::NamedNode,
        graph: Option<&NamedNodePattern>,
        hints: &mut Vec<Hint>,
    ) -> Result<(), String> {
        let (s, o, g) = (
            Variable::new_unchecked("s"),
            Variable::new_unchecked("o"),
            Variable::new_unchecked("g"),
        );
        let any_use = TriplePattern {
            subject: s.clone().into(),
            predicate: p.clone().into(),
            object: o.clone().into(),
        };
        if graph.is_none() {
            let elsewhere = Self::in_graph(vec![any_use], Some(&g.clone().into()));
            let graphs: Vec<String> = self
                .rows(&elsewhere, &[g], EXAMPLES)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|mut r| r.pop().flatten())
                .map(|t| t.to_string())
                .collect();
            if !graphs.is_empty() {
                hints.push(Hint {
                    kind: "predicate-other-graph",
                    pattern: triple.to_string(),
                    message: format!(
                        "{p} is only in named graphs, which the query doesn't read: add \
                         GRAPH ?g {{ … }} or FROM"
                    ),
                    suggestion: None,
                    examples: graphs,
                });
                return Ok(());
            }
        }
        let q = Variable::new_unchecked("q");
        let used = TriplePattern {
            subject: s.into(),
            predicate: q.clone().into(),
            object: o.into(),
        };
        let predicates: Vec<String> = self
            .rows(&Self::in_graph(vec![used], graph), &[q], PREDICATES)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut r| match r.pop().flatten() {
                Some(Term::NamedNode(n)) => Some(n.into_string()),
                _ => None,
            })
            .collect();
        let near = nearest_predicate(p.as_str(), predicates.iter().map(String::as_str));
        hints.push(Hint {
            kind: "predicate-unknown",
            pattern: triple.to_string(),
            message: match near {
                Some(n) => format!("{p} is not in the data: did you mean <{n}>?"),
                None => format!("{p} is not in the data"),
            },
            suggestion: near.map(|n| format!("<{n}>")),
            examples: Vec::new(),
        });
        Ok(())
    }

    /// A filter whose inner pattern has rows: which of its `&&` conditions are never true.
    fn filter(
        &mut self,
        expr: &Expression,
        inner: &GraphPattern,
        graph: Option<&NamedNodePattern>,
        hints: &mut Vec<Hint>,
    ) -> Result<(), String> {
        let inner = match graph {
            Some(name) => GraphPattern::Graph {
                name: name.clone(),
                inner: Box::new(inner.clone()),
            },
            None => inner.clone(),
        };
        if !self.any(&inner)? {
            return Ok(());
        }
        // A HAVING condition reads its aggregates through generated variables: shown as the
        // aggregates they stand for.
        let mut aggregates = Vec::new();
        aggregates_of(&inner, &mut aggregates);
        let shown = |e: &Expression| {
            aggregates
                .iter()
                .fold(e.to_string(), |text, (v, a)| text.replace(v, a))
        };
        let clause = if aggregates.is_empty() {
            "FILTER"
        } else {
            "HAVING"
        };
        let mut conditions = Vec::new();
        conjuncts(expr, &mut conditions);
        let mut never = Vec::new();
        for condition in &conditions {
            let alone = GraphPattern::Filter {
                expr: (*condition).clone(),
                inner: Box::new(inner.clone()),
            };
            if !self.any(&alone)? {
                never.push(shown(condition));
            }
        }
        let together = never.is_empty();
        if together {
            never.push(shown(expr));
        }
        for condition in never {
            hints.push(Hint {
                kind: "filter-never-true",
                message: if together {
                    format!(
                        "The patterns have rows, and each condition of {clause} {condition} is \
                         true for some, but never all together"
                    )
                } else {
                    format!("The patterns have rows, but {clause} {condition} is true for none")
                },
                pattern: format!("{clause} {condition}"),
                suggestion: None,
                examples: Vec::new(),
            });
        }
        Ok(())
    }
}

/// The aggregates of the groups in `pattern`, as (generated variable, aggregate) texts.
fn aggregates_of(pattern: &GraphPattern, out: &mut Vec<(String, String)>) {
    use GraphPattern as P;
    match pattern {
        P::Group { aggregates, .. } => {
            out.extend(
                aggregates
                    .iter()
                    .map(|(v, a)| (v.to_string(), a.to_string())),
            );
        }
        P::Extend { inner, .. }
        | P::Filter { inner, .. }
        | P::Graph { inner, .. }
        | P::Project { inner, .. }
        | P::Distinct { inner } => aggregates_of(inner, out),
        _ => {}
    }
}

/// The sub-selects of a routing call that give edges.
fn edge_queries<'a>(call: &'a GraphPattern, out: &mut Vec<&'a GraphPattern>) {
    match call {
        GraphPattern::Join { left, right } => {
            edge_queries(left, out);
            edge_queries(right, out);
        }
        GraphPattern::Project { variables, .. }
            if ["source", "target"]
                .iter()
                .all(|n| variables.iter().any(|v| v.as_str() == *n)) =>
        {
            out.push(call);
        }
        _ => {}
    }
}

/// The `&&` conditions of `expr`.
fn conjuncts<'a>(expr: &'a Expression, out: &mut Vec<&'a Expression>) {
    match expr {
        Expression::And(a, b) => {
            conjuncts(a, out);
            conjuncts(b, out);
        }
        e => out.push(e),
    }
}

/// The variables of `patterns`, each once.
fn variables(patterns: &[TriplePattern]) -> Vec<Variable> {
    let mut out = Vec::new();
    for t in patterns {
        for v in [&t.subject, &t.object]
            .into_iter()
            .filter_map(|p| match p {
                TermPattern::Variable(v) => Some(v.clone()),
                _ => None,
            })
            .chain(match &t.predicate {
                NamedNodePattern::Variable(v) => Some(v.clone()),
                NamedNodePattern::NamedNode(_) => None,
            })
        {
            if !out.contains(&v) {
                out.push(v);
            }
        }
    }
    out
}

/// What a term is, for a join's examples: an IRI, a blank node, or a literal of its type.
fn kind_of(term: &Term) -> String {
    match term {
        Term::NamedNode(_) => "IRIs".to_owned(),
        Term::BlankNode(_) => "blank nodes".to_owned(),
        Term::Literal(l) => match l.language() {
            Some(language) => {
                format!(
                    "text in @{}",
                    crate::language::format_language_tag(language)
                )
            }
            None => format!("literals of <{}>", l.datatype().as_str()),
        },
        #[allow(unreachable_patterns)]
        _ => "triple terms".to_owned(),
    }
}

/// The predicate of `candidates` nearest to `iri`: the same local name in another namespace
/// or case, else one at most two edits from it in the same namespace.
// TODO(#724): use `tripletrail::nearest_name` once #723's follow-up makes it public.
fn nearest_predicate<'a>(iri: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let split = |i: &str| {
        let at = i.rfind(['#', '/']).map_or(0, |a| a + 1);
        (i[..at].to_owned(), i[at..].to_lowercase())
    };
    let (namespace, local) = split(iri);
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        let (ns, l) = split(candidate);
        let distance = if l == local {
            0
        } else if ns == namespace {
            edits(&l, &local)
        } else {
            continue;
        };
        if distance <= 2 && best.is_none_or(|(d, c)| (distance, candidate) < (d, c)) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, c)| c)
}

/// The Levenshtein distance between `a` and `b`.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(previous + usize::from(ca != *cb));
            previous = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_nearest_predicate_is_the_same_name_or_two_edits_away() {
        let data = [
            "http://schema.org/name",
            "https://example.org/rail#code",
            "https://example.org/rail#maxSpeed",
        ];
        let near = |iri| super::nearest_predicate(iri, data.into_iter());
        assert_eq!(
            near("http://xmlns.com/foaf/0.1/name"),
            Some("http://schema.org/name")
        );
        assert_eq!(
            near("https://example.org/rail#MaxSpeed"),
            Some("https://example.org/rail#maxSpeed")
        );
        assert_eq!(
            near("https://example.org/rail#cdoe"),
            Some("https://example.org/rail#code")
        );
        assert_eq!(near("https://example.org/rail#length"), None);
    }
}
