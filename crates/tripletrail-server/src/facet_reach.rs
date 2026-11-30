//! Which features a write could have changed the facet value of, for a facet whose pattern
//! (a computed `tts:select`, or a path) reads predicates that the write changed (#508).
//!
//! The pattern's triple patterns, its `EXISTS` included, form a tree from the feature `?f`:
//! each variable is reached from `?f` by one way. A feature whose value changed has, in the
//! data before the write or after it, a solution with a quad on that tree that the write
//! added or removed. Take the first such quad on the way from `?f`: the quads before it did
//! not change, so they are there in both, and its end towards `?f` is reached from `?f` now
//! by the way there. [`reaches`] lists each such way with the step that follows it; the
//! caller looks up the written quads of that step's predicate and asks which features reach
//! their near ends. A class node that many features share is then only followed when a quad
//! hanging off it changed, not whenever a quad pointing to it did.
//!
//! Patterns where that does not hold give `None` and the facet is read again whole: a
//! variable reached by more than one way (a cycle, or a `UNION` or `OPTIONAL` that binds it
//! twice), a triple pattern not connected to `?f`, a variable predicate or graph, a path that
//! repeats or negates, a subquery or `SERVICE`.

use std::collections::{HashMap, HashSet};

use spargebra::algebra::{Expression, GraphPattern, PropertyPathExpression};
use spargebra::term::{NamedNodePattern, TermPattern};

/// A way through the data: single steps in sequence and alternatives.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Way {
    /// A predicate, followed backwards when `true`.
    Step(String, bool),
    Then(Box<Way>, Box<Way>),
    Or(Box<Way>, Box<Way>),
}

impl Way {
    fn of(p: &PropertyPathExpression) -> Option<Self> {
        Some(match p {
            PropertyPathExpression::NamedNode(n) => Way::Step(n.as_str().to_owned(), false),
            PropertyPathExpression::Reverse(p) => Way::of(p)?.back(),
            PropertyPathExpression::Sequence(a, b) => {
                Way::Then(Box::new(Way::of(a)?), Box::new(Way::of(b)?))
            }
            PropertyPathExpression::Alternative(a, b) => {
                Way::Or(Box::new(Way::of(a)?), Box::new(Way::of(b)?))
            }
            _ => return None,
        })
    }

    /// The same way, walked from its end.
    fn back(self) -> Self {
        match self {
            Way::Step(p, back) => Way::Step(p, !back),
            Way::Then(a, b) => Way::Then(Box::new(b.back()), Box::new(a.back())),
            Way::Or(a, b) => Way::Or(Box::new(a.back()), Box::new(b.back())),
        }
    }

    fn then(before: Option<&Way>, after: Way) -> Way {
        match before {
            Some(b) => Way::Then(Box::new(b.clone()), Box::new(after)),
            None => after,
        }
    }

    /// Each step that can be the way's n-th, with the way before it (`None` for the first).
    fn steps(&self, out: &mut Vec<(Option<Way>, String, bool)>) {
        match self {
            Way::Step(p, back) => out.push((None, p.clone(), *back)),
            Way::Or(a, b) => {
                a.steps(out);
                b.steps(out);
            }
            Way::Then(a, b) => {
                a.steps(out);
                let mut rest = Vec::new();
                b.steps(&mut rest);
                for (before, p, back) in rest {
                    let before = match before {
                        Some(w) => Way::Then(a.clone(), Box::new(w)),
                        None => (**a).clone(),
                    };
                    out.push((Some(before), p, back));
                }
            }
        }
    }
}

impl std::fmt::Display for Way {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Way::Step(p, false) => write!(f, "<{p}>"),
            Way::Step(p, true) => write!(f, "^<{p}>"),
            Way::Then(a, b) => write!(f, "({a})/({b})"),
            Way::Or(a, b) => write!(f, "({a})|({b})"),
        }
    }
}

/// One place where a changed quad can hang off a solution's tree: the way from `?f` to its
/// near end (`None`: `?f` itself), its predicate, whether it is followed backwards (the near
/// end is then the quad's object), and the term at its far end when the pattern fixes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reach {
    pub(crate) way: Option<String>,
    pub(crate) predicate: String,
    pub(crate) backwards: bool,
    pub(crate) far: Option<String>,
}

#[derive(Clone, Debug)]
enum End {
    Var(String),
    /// A fixed term, as N-Triples.
    Term(String),
}

struct Edge {
    s: End,
    way: Way,
    o: End,
    /// The parts it is in (an `EXISTS`, a `UNION` branch, the right of an `OPTIONAL` or a
    /// `MINUS`), outermost first: a solution that matches it matches the edges of every
    /// part this starts with.
    within: Vec<usize>,
}

#[derive(Default)]
struct Walk {
    edges: Vec<Edge>,
    scopes: usize,
    parts: usize,
    within: Vec<usize>,
}

/// The names of a scope: those it shares with the scope around it, and its own (suffixed).
#[derive(Clone)]
struct Scope {
    shared: HashMap<String, String>,
    id: usize,
}

impl Scope {
    fn name(&self, var: &str) -> String {
        self.shared
            .get(var)
            .cloned()
            .unwrap_or_else(|| format!("{var}~{}", self.id))
    }
}

impl Walk {
    fn end(&self, t: &TermPattern, scope: &Scope) -> Option<End> {
        Some(match t {
            TermPattern::Variable(v) => End::Var(scope.name(v.as_str())),
            TermPattern::BlankNode(b) => End::Var(scope.name(&format!("_:{}", b.as_str()))),
            TermPattern::NamedNode(n) => End::Term(n.to_string()),
            TermPattern::Literal(l) => End::Term(l.to_string()),
            #[allow(unreachable_patterns)]
            _ => return None,
        })
    }

    /// The variables a group binds or names, its `EXISTS` left out: an `EXISTS` within it
    /// shares them.
    fn names(g: &GraphPattern, out: &mut HashSet<String>) {
        let term = |t: &TermPattern, out: &mut HashSet<String>| match t {
            TermPattern::Variable(v) => {
                out.insert(v.as_str().to_owned());
            }
            TermPattern::BlankNode(b) => {
                out.insert(format!("_:{}", b.as_str()));
            }
            _ => {}
        };
        match g {
            GraphPattern::Bgp { patterns } => {
                for t in patterns {
                    term(&t.subject, out);
                    term(&t.object, out);
                }
            }
            GraphPattern::Path {
                subject, object, ..
            } => {
                term(subject, out);
                term(object, out);
            }
            GraphPattern::Join { left, right }
            | GraphPattern::Union { left, right }
            | GraphPattern::Minus { left, right }
            | GraphPattern::LeftJoin { left, right, .. } => {
                Self::names(left, out);
                Self::names(right, out);
            }
            GraphPattern::Filter { inner, .. } | GraphPattern::Graph { inner, .. } => {
                Self::names(inner, out)
            }
            GraphPattern::Extend {
                inner, variable, ..
            } => {
                out.insert(variable.as_str().to_owned());
                Self::names(inner, out);
            }
            GraphPattern::Values { variables, .. } => {
                out.extend(variables.iter().map(|v| v.as_str().to_owned()));
            }
            _ => {}
        }
    }

    /// The scope of an `EXISTS` in a group that names `around`.
    fn inner(&mut self, scope: &Scope, around: &HashSet<String>) -> Scope {
        let mut shared = scope.shared.clone();
        for v in around {
            shared.insert(v.clone(), scope.name(v));
        }
        self.scopes += 1;
        Scope {
            shared,
            id: self.scopes,
        }
    }

    fn expression(
        &mut self,
        e: &Expression,
        scope: &Scope,
        around: &HashSet<String>,
    ) -> Option<()> {
        match e {
            Expression::NamedNode(_)
            | Expression::Literal(_)
            | Expression::Variable(_)
            | Expression::Bound(_) => {}
            Expression::Or(a, b)
            | Expression::And(a, b)
            | Expression::Equal(a, b)
            | Expression::SameTerm(a, b)
            | Expression::Greater(a, b)
            | Expression::GreaterOrEqual(a, b)
            | Expression::Less(a, b)
            | Expression::LessOrEqual(a, b)
            | Expression::Add(a, b)
            | Expression::Subtract(a, b)
            | Expression::Multiply(a, b)
            | Expression::Divide(a, b) => {
                self.expression(a, scope, around)?;
                self.expression(b, scope, around)?;
            }
            Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                self.expression(a, scope, around)?
            }
            Expression::In(a, more) => {
                self.expression(a, scope, around)?;
                for m in more {
                    self.expression(m, scope, around)?;
                }
            }
            Expression::If(a, b, c) => {
                self.expression(a, scope, around)?;
                self.expression(b, scope, around)?;
                self.expression(c, scope, around)?;
            }
            Expression::Coalesce(more) | Expression::FunctionCall(_, more) => {
                for m in more {
                    self.expression(m, scope, around)?;
                }
            }
            Expression::Exists(p) => {
                let inner = self.inner(scope, around);
                self.part(|w| w.graph(p, &inner))?;
            }
        }
        Some(())
    }

    fn part(&mut self, walk: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        self.parts += 1;
        self.within.push(self.parts);
        let done = walk(self);
        self.within.pop();
        done
    }

    fn graph(&mut self, g: &GraphPattern, scope: &Scope) -> Option<()> {
        match g {
            GraphPattern::Bgp { patterns } => {
                for t in patterns {
                    let NamedNodePattern::NamedNode(p) = &t.predicate else {
                        return None;
                    };
                    let edge = Edge {
                        s: self.end(&t.subject, scope)?,
                        way: Way::Step(p.as_str().to_owned(), false),
                        o: self.end(&t.object, scope)?,
                        within: self.within.clone(),
                    };
                    self.edges.push(edge);
                }
            }
            GraphPattern::Path {
                subject,
                path,
                object,
            } => {
                let edge = Edge {
                    s: self.end(subject, scope)?,
                    way: Way::of(path)?,
                    o: self.end(object, scope)?,
                    within: self.within.clone(),
                };
                self.edges.push(edge);
            }
            GraphPattern::Join { left, right } => {
                self.graph(left, scope)?;
                self.graph(right, scope)?;
            }
            GraphPattern::Minus { left, right } => {
                self.graph(left, scope)?;
                self.part(|w| w.graph(right, scope))?;
            }
            // A solution comes from one branch: each names its variables apart, but for those
            // shared from around (the feature, and those an `EXISTS` is given). A variable
            // also named beside the `UNION` is then two, which only loosens the pattern.
            GraphPattern::Union { left, right } => {
                for branch in [left, right] {
                    self.scopes += 1;
                    let apart = Scope {
                        shared: scope.shared.clone(),
                        id: self.scopes,
                    };
                    self.part(|w| w.graph(branch, &apart))?;
                }
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                self.graph(left, scope)?;
                self.part(|w| w.graph(right, scope))?;
                if let Some(e) = expression {
                    let mut around = HashSet::new();
                    Self::names(g, &mut around);
                    self.expression(e, scope, &around)?;
                }
            }
            GraphPattern::Filter { expr, inner } => {
                self.graph(inner, scope)?;
                let mut around = HashSet::new();
                Self::names(inner, &mut around);
                self.expression(expr, scope, &around)?;
            }
            GraphPattern::Extend {
                inner, expression, ..
            } => {
                self.graph(inner, scope)?;
                let mut around = HashSet::new();
                Self::names(inner, &mut around);
                self.expression(expression, scope, &around)?;
            }
            GraphPattern::Graph { name, inner } => {
                if !matches!(name, NamedNodePattern::NamedNode(_)) {
                    return None;
                }
                self.graph(inner, scope)?;
            }
            GraphPattern::Values { .. } => {}
            _ => return None,
        }
        Some(())
    }
}

/// The places where a changed quad can hang off the solutions of `pattern` (SPARQL, in a
/// `WHERE`) for the feature variable `f` (see the module): `None` when they cannot be known.
pub(crate) fn reaches(pattern: &str, f: &str) -> Option<Vec<Reach>> {
    let query = spargebra::SparqlParser::new()
        .parse_query(&format!("SELECT * WHERE {{ {pattern} }}"))
        .ok()?;
    let spargebra::Query::Select { pattern, .. } = query else {
        return None;
    };
    let pattern = match pattern {
        GraphPattern::Project { inner, .. } => *inner,
        p => p,
    };
    let mut walk = Walk::default();
    // The feature is bound around the pattern (by the collection's members), so every
    // `EXISTS` shares it.
    let root = f.trim_start_matches(['?', '$']).to_owned();
    let top = Scope {
        shared: HashMap::from([(root.clone(), root.clone())]),
        id: 0,
    };
    walk.graph(&pattern, &top)?;
    // From `?f`, each edge once: the way to each variable, and the steps off it. An edge is
    // followed from a variable reached through edges that every solution matching it
    // matches too (those of the parts it is in), the outermost parts' edges first.
    let mut way_to: HashMap<String, (Option<Way>, Vec<usize>)> =
        HashMap::from([(root.clone(), (None, Vec::new()))]);
    let mut used = vec![false; walk.edges.len()];
    let mut out: Vec<Reach> = Vec::new();
    loop {
        let next = walk
            .edges
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .filter_map(|(i, e)| {
                let from = |end: &End| match end {
                    End::Var(v) => way_to
                        .get(v)
                        .filter(|(_, within)| e.within.starts_with(within))
                        .map(|_| v.clone()),
                    End::Term(_) => None,
                };
                if let Some(v) = from(&e.s) {
                    Some((i, v, e.way.clone(), &e.o))
                } else {
                    from(&e.o).map(|v| (i, v, e.way.clone().back(), &e.s))
                }
            })
            .min_by_key(|(i, ..)| walk.edges[*i].within.len());
        let Some((i, v, way, far)) = next else {
            break;
        };
        used[i] = true;
        let here = way_to[&v].0.clone();
        let mut steps = Vec::new();
        way.steps(&mut steps);
        let single = matches!(way, Way::Step(..));
        for (before, predicate, backwards) in steps {
            let to = match before {
                Some(b) => Some(Way::then(here.as_ref(), b)),
                None => here.clone(),
            };
            out.push(Reach {
                way: to.map(|w| w.to_string()),
                predicate,
                backwards,
                far: match far {
                    End::Term(t) if single => Some(t.clone()),
                    _ => None,
                },
            });
        }
        if let End::Var(w) = far {
            if way_to.contains_key(w) {
                // Reached by a second way.
                return None;
            }
            let within = walk.edges[i].within.clone();
            way_to.insert(w.clone(), (Some(Way::then(here.as_ref(), way)), within));
        }
    }
    if used.iter().any(|u| !u) {
        return None;
    }
    out.sort_by(|a, b| {
        (&a.way, &a.predicate, a.backwards, &a.far).cmp(&(
            &b.way,
            &b.predicate,
            b.backwards,
            &b.far,
        ))
    });
    out.dedup();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::{Reach, reaches};

    fn reach(way: Option<&str>, predicate: &str, backwards: bool, far: Option<&str>) -> Reach {
        Reach {
            way: way.map(str::to_owned),
            predicate: predicate.to_owned(),
            backwards,
            far: far.map(str::to_owned),
        }
    }

    #[test]
    fn a_computed_facet_is_followed_from_the_feature_into_its_exists() {
        // The shape of RINF's computed facets: parts of the feature, of a class, with a
        // value through a path; the same names again in a second EXISTS.
        let pattern = "BIND(IF(EXISTS { ?part (<x:isPartOf>|^<x:hasPart>) ?f . ?part a <x:Track> . \
             FILTER(EXISTS { ?part (<x:tent>/<x:level>|<x:level>) ?a FILTER(?a = <x:core>) }) }, <x:yes>, \
             IF(EXISTS { ?part <x:isPartOf> ?f . ?part <x:speed> ?a }, <x:no>, ?none)) AS ?v)";
        let got = reaches(pattern, "?f").expect("a tree");
        let part = "(^<x:isPartOf>)|(<x:hasPart>)";
        let want = vec![
            reach(None, "x:hasPart", false, None),
            reach(None, "x:isPartOf", true, None),
            reach(None, "x:isPartOf", true, None),
            reach(
                Some(part),
                "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                false,
                Some("<x:Track>"),
            ),
            reach(Some(part), "x:level", false, None),
            reach(Some(part), "x:tent", false, None),
            reach(
                Some(&format!("({part})/(<x:tent>)")),
                "x:level",
                false,
                None,
            ),
            reach(Some("^<x:isPartOf>"), "x:speed", false, None),
        ];
        let mut want = want;
        want.sort_by(|a, b| {
            (&a.way, &a.predicate, a.backwards, &a.far).cmp(&(
                &b.way,
                &b.predicate,
                b.backwards,
                &b.far,
            ))
        });
        want.dedup();
        assert_eq!(got, want);
    }

    #[test]
    fn a_variable_reached_twice_or_a_repeating_path_is_not_followed() {
        assert!(reaches("?f <x:a> ?x . ?f <x:b> ?x BIND(?x AS ?v)", "?f").is_none());
        assert!(reaches("{ ?f <x:a> ?x } UNION { ?f <x:b> ?x } ?x <x:c> ?v", "?f").is_none());
        assert!(reaches("?f <x:a>+ ?v", "?f").is_none());
        assert!(reaches("?f ?p ?v", "?f").is_none());
        assert!(reaches("?f <x:a> ?v . ?g <x:b> ?h", "?f").is_none());
        assert!(
            reaches(
                "{ SELECT ?f (COUNT(*) AS ?v) WHERE { ?f <x:a> ?t } GROUP BY ?f }",
                "?f"
            )
            .is_none()
        );
        // A variable that only an OPTIONAL reaches, used beside it.
        assert!(reaches("?f <x:p> ?y OPTIONAL { ?y <x:r> ?z } ?z <x:q> ?v", "?f").is_none());
        // A path facet.
        assert_eq!(
            reaches(" ?f <x:a>/^<x:b> ?v .", "?f").unwrap(),
            vec![
                reach(None, "x:a", false, None),
                reach(Some("<x:a>"), "x:b", true, None)
            ]
        );
    }

    #[test]
    fn each_branch_of_a_union_is_followed_apart() {
        let got = reaches(
            "{ ?p <x:isPartOf> ?f . ?p a <x:A> } UNION { ?p <x:isPartOf> ?f . ?p <x:kind> ?v }",
            "?f",
        )
        .unwrap();
        let rdf_type = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
        assert_eq!(
            got,
            vec![
                reach(None, "x:isPartOf", true, None),
                reach(Some("^<x:isPartOf>"), rdf_type, false, Some("<x:A>")),
                reach(Some("^<x:isPartOf>"), "x:kind", false, None),
            ]
        );
    }
}
