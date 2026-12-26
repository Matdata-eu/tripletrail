//! Values for a query's or an update's variables, given apart from its text (#1522): the
//! `substitutions` of [`crate::QueryOptions`] and [`crate::UpdateOptions`], and the SPARQL
//! Protocol's `$name` request parameters.
//!
//! Each variable is replaced by its value in the parsed algebra, where the query reads it:
//! in its triple patterns, `GRAPH`, expressions, `VALUES` and the templates of an update.
//! A value never becomes query text, so no value can change what the query does. A
//! sub-select that does not select the variable has a variable of its own by that name, and
//! is left alone. Where the query selects the variable, it is bound to its value in the
//! results. A caller may ask for the value in every sub-select too, as RDF4J gives it (#2285);
//! one that binds the variable itself without selecting it keeps its own. The variables are
//! replaced before the rewrites and the checks of graph access
//! run, so they see the values.
//!
//! The values are IRIs and literals. A variable the query does not use, a blank node or a
//! triple term as a value, and a variable the query binds itself (`BIND … AS`, an aggregate's
//! `AS`) are refused.

use crate::Error;
use oxigraph::model::{Literal, NamedNode, Term, Variable};
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use spargebra::term::{
    GraphNamePattern, GroundQuadPattern, GroundTerm, GroundTermPattern, GroundTriplePattern,
    NamedNodePattern, QuadPattern, TermPattern, TriplePattern,
};
use spargebra::{GraphUpdateOperation, Query, Update};

/// A variable's value: an IRI or a literal.
#[derive(Clone)]
enum Value {
    Iri(NamedNode),
    Literal(Literal),
}

impl Value {
    fn of(variable: &Variable, term: &Term) -> Result<Self, Error> {
        match term {
            Term::NamedNode(n) => Ok(Self::Iri(n.clone())),
            Term::Literal(l) => Ok(Self::Literal(l.clone())),
            Term::BlankNode(_) => Err(Error::Request(format!(
                "${}: a blank node is not a value here (its label means nothing to the \
                 server); give an IRI or a literal",
                variable.as_str()
            ))),
            #[allow(unreachable_patterns)]
            _ => Err(Error::Request(format!(
                "${}: give an IRI or a literal",
                variable.as_str()
            ))),
        }
    }

    fn term(&self) -> TermPattern {
        match self {
            Self::Iri(n) => TermPattern::NamedNode(n.clone()),
            Self::Literal(l) => TermPattern::Literal(l.clone()),
        }
    }

    fn ground(&self) -> GroundTermPattern {
        match self {
            Self::Iri(n) => GroundTermPattern::NamedNode(n.clone()),
            Self::Literal(l) => GroundTermPattern::Literal(l.clone()),
        }
    }

    fn ground_term(&self) -> GroundTerm {
        match self {
            Self::Iri(n) => GroundTerm::NamedNode(n.clone()),
            Self::Literal(l) => GroundTerm::Literal(l.clone()),
        }
    }

    fn expression(&self) -> Expression {
        match self {
            Self::Iri(n) => Expression::NamedNode(n.clone()),
            Self::Literal(l) => Expression::Literal(l.clone()),
        }
    }

    fn iri(&self) -> Option<&NamedNode> {
        match self {
            Self::Iri(n) => Some(n),
            Self::Literal(_) => None,
        }
    }
}

/// Replaces one variable by its value, noting whether the query used it.
struct Binder {
    variable: Variable,
    value: Value,
    found: bool,
    /// "query" or "update", for messages.
    what: &'static str,
    /// Whether the pattern just rewritten binds the variable itself (a `GROUP BY` key), so
    /// a `SELECT` above it needs no `BIND` of its own.
    grouped: bool,
    /// Whether a sub-select that does not select the variable takes the value too.
    everywhere: bool,
}

/// `query` with each variable of `substitutions` replaced by its value.
pub(crate) fn bind_query(
    query: &mut Query,
    substitutions: &[(Variable, Term)],
    everywhere: bool,
) -> Result<(), Error> {
    check_repeats(substitutions)?;
    for (variable, term) in substitutions {
        let mut b = Binder::new(variable, term, "query", everywhere)?;
        match query {
            Query::Select { pattern, .. }
            | Query::Describe { pattern, .. }
            | Query::Ask { pattern, .. } => {
                *pattern = b.top(std::mem::replace(pattern, empty()))?;
            }
            Query::Construct {
                template, pattern, ..
            } => {
                *template = std::mem::take(template)
                    .into_iter()
                    .filter_map(|t| b.triple(t))
                    .collect();
                *pattern = b.top(std::mem::replace(pattern, empty()))?;
            }
        }
        b.used()?;
    }
    Ok(())
}

/// `update` with each variable of `substitutions` replaced by its value, in the templates
/// and the `WHERE` of its `DELETE`/`INSERT` operations.
pub(crate) fn bind_update(
    update: &mut Update,
    substitutions: &[(Variable, Term)],
    everywhere: bool,
) -> Result<(), Error> {
    check_repeats(substitutions)?;
    for (variable, term) in substitutions {
        let b = bind_in_update(update, variable, term, everywhere)?;
        b.used()?;
    }
    Ok(())
}

/// Leaves in `substitutions` the values of variables that `update` has, checking them.
pub(crate) fn keep_used(
    update: &Update,
    substitutions: &mut Vec<(Variable, Term)>,
    everywhere: bool,
) -> Result<(), Error> {
    check_repeats(substitutions)?;
    let mut bound = update.clone();
    let mut kept = Vec::new();
    for (variable, term) in substitutions.drain(..) {
        if bind_in_update(&mut bound, &variable, &term, everywhere)?.found {
            kept.push((variable, term));
        }
    }
    *substitutions = kept;
    Ok(())
}

fn bind_in_update(
    update: &mut Update,
    variable: &Variable,
    term: &Term,
    everywhere: bool,
) -> Result<Binder, Error> {
    let mut b = Binder::new(variable, term, "update", everywhere)?;
    for operation in &mut update.operations {
        if let GraphUpdateOperation::DeleteInsert {
            delete,
            insert,
            pattern,
            ..
        } = operation
        {
            *delete = std::mem::take(delete)
                .into_iter()
                .filter_map(|q| b.ground_quad(q))
                .collect();
            *insert = std::mem::take(insert)
                .into_iter()
                .filter_map(|q| b.quad(q))
                .collect();
            **pattern = b.top(std::mem::replace(&mut **pattern, empty()))?;
        }
    }
    Ok(b)
}

fn check_repeats(substitutions: &[(Variable, Term)]) -> Result<(), Error> {
    for (i, (v, _)) in substitutions.iter().enumerate() {
        if substitutions[..i].iter().any(|(w, _)| w == v) {
            return Err(Error::Request(format!(
                "${}: one value per variable",
                v.as_str()
            )));
        }
    }
    Ok(())
}

/// A pattern without solutions.
fn empty() -> GraphPattern {
    GraphPattern::Values {
        variables: Vec::new(),
        bindings: Vec::new(),
    }
}

impl Binder {
    fn new(
        variable: &Variable,
        term: &Term,
        what: &'static str,
        everywhere: bool,
    ) -> Result<Self, Error> {
        Ok(Self {
            value: Value::of(variable, term)?,
            variable: variable.clone(),
            found: false,
            what,
            grouped: false,
            everywhere,
        })
    }

    fn used(&self) -> Result<(), Error> {
        if self.found {
            Ok(())
        } else {
            Err(Error::Request(format!(
                "${0}: the {1} has no ?{0}",
                self.variable.as_str(),
                self.what
            )))
        }
    }

    fn is(&mut self, v: &Variable) -> bool {
        let is = *v == self.variable;
        self.found |= is;
        is
    }

    fn binds_itself(&self) -> Error {
        Error::Request(format!(
            "${0}: the {1} binds ?{0} itself (BIND or AS), so it can't be given a value",
            self.variable.as_str(),
            self.what
        ))
    }

    /// The query's own pattern: its outermost `SELECT` is the variable's scope, whether it
    /// selects the variable or not.
    fn top(&mut self, p: GraphPattern) -> Result<GraphPattern, Error> {
        Ok(match p {
            GraphPattern::Project { inner, variables } => self.project(*inner, variables)?,
            GraphPattern::Distinct { inner } => GraphPattern::Distinct {
                inner: Box::new(self.top(*inner)?),
            },
            GraphPattern::Reduced { inner } => GraphPattern::Reduced {
                inner: Box::new(self.top(*inner)?),
            },
            GraphPattern::Slice {
                inner,
                start,
                length,
            } => GraphPattern::Slice {
                inner: Box::new(self.top(*inner)?),
                start,
                length,
            },
            GraphPattern::OrderBy { inner, expression } => GraphPattern::OrderBy {
                inner: Box::new(self.top(*inner)?),
                expression: self.order(expression)?,
            },
            other => self.pattern(other)?,
        })
    }

    /// A `SELECT` of `variables` from `inner`, in the variable's scope: a selected variable
    /// keeps its value in the results.
    fn project(
        &mut self,
        inner: GraphPattern,
        variables: Vec<Variable>,
    ) -> Result<GraphPattern, Error> {
        let outer = std::mem::take(&mut self.grouped);
        let mut inner = self.pattern(inner)?;
        let grouped = std::mem::replace(&mut self.grouped, outer);
        if variables.iter().any(|v| self.is(v)) && !grouped {
            inner = GraphPattern::Extend {
                inner: Box::new(inner),
                variable: self.variable.clone(),
                expression: self.value.expression(),
            };
        }
        Ok(GraphPattern::Project {
            inner: Box::new(inner),
            variables,
        })
    }

    fn pattern(&mut self, p: GraphPattern) -> Result<GraphPattern, Error> {
        Ok(match p {
            GraphPattern::Bgp { patterns } => {
                let mut out = Vec::with_capacity(patterns.len());
                for t in patterns {
                    match self.triple(t) {
                        Some(t) => out.push(t),
                        // A literal as a predicate matches nothing.
                        None => return Ok(empty()),
                    }
                }
                GraphPattern::Bgp { patterns: out }
            }
            GraphPattern::Path {
                subject,
                path,
                object,
            } => match (self.term(subject), self.term(object)) {
                (Some(subject), Some(object)) => GraphPattern::Path {
                    subject,
                    path,
                    object,
                },
                _ => empty(),
            },
            GraphPattern::Join { left, right } => GraphPattern::Join {
                left: self.boxed(*left)?,
                right: self.boxed(*right)?,
            },
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => GraphPattern::LeftJoin {
                left: self.boxed(*left)?,
                right: self.boxed(*right)?,
                expression: expression.map(|e| self.expression(e)).transpose()?,
            },
            GraphPattern::Lateral { left, right } => GraphPattern::Lateral {
                left: self.boxed(*left)?,
                right: self.boxed(*right)?,
            },
            GraphPattern::Filter { expr, inner } => GraphPattern::Filter {
                inner: self.boxed(*inner)?,
                expr: self.expression(expr)?,
            },
            GraphPattern::Union { left, right } => GraphPattern::Union {
                left: self.boxed(*left)?,
                right: self.boxed(*right)?,
            },
            GraphPattern::Minus { left, right } => GraphPattern::Minus {
                left: self.boxed(*left)?,
                right: self.boxed(*right)?,
            },
            GraphPattern::Graph { name, inner } => {
                let inner = self.boxed(*inner)?;
                match self.named_node(name) {
                    Some(name) => GraphPattern::Graph { name, inner },
                    None => empty(),
                }
            }
            GraphPattern::Service {
                name,
                inner,
                silent,
            } => {
                let inner = self.boxed(*inner)?;
                match self.named_node(name) {
                    Some(name) => GraphPattern::Service {
                        name,
                        inner,
                        silent,
                    },
                    None => empty(),
                }
            }
            GraphPattern::Extend {
                inner,
                variable,
                expression,
            } => {
                if variable == self.variable {
                    return Err(self.binds_itself());
                }
                GraphPattern::Extend {
                    inner: self.boxed(*inner)?,
                    variable,
                    expression: self.expression(expression)?,
                }
            }
            GraphPattern::Values {
                variables,
                bindings,
            } => match variables.iter().position(|v| *v == self.variable) {
                None => GraphPattern::Values {
                    variables,
                    bindings,
                },
                Some(at) => {
                    self.found = true;
                    let value = self.value.ground_term();
                    let mut variables = variables;
                    variables.remove(at);
                    let bindings = bindings
                        .into_iter()
                        .filter(|row| row[at].as_ref().is_none_or(|t| *t == value))
                        .map(|mut row| {
                            row.remove(at);
                            row
                        })
                        .collect();
                    GraphPattern::Values {
                        variables,
                        bindings,
                    }
                }
            },
            GraphPattern::OrderBy { inner, expression } => GraphPattern::OrderBy {
                inner: self.boxed(*inner)?,
                expression: self.order(expression)?,
            },
            // A sub-select: the variable is the query's only if it selects it.
            GraphPattern::Project { inner, variables } => {
                if variables.contains(&self.variable) {
                    self.project(*inner, variables)?
                } else if self.everywhere {
                    let (found, grouped) = (self.found, self.grouped);
                    match self.project((*inner).clone(), variables.clone()) {
                        Ok(bound) => bound,
                        // It binds a variable of its own by that name.
                        Err(_) => {
                            (self.found, self.grouped) = (found, grouped);
                            GraphPattern::Project { inner, variables }
                        }
                    }
                } else {
                    GraphPattern::Project { inner, variables }
                }
            }
            GraphPattern::Distinct { inner } => GraphPattern::Distinct {
                inner: self.boxed(*inner)?,
            },
            GraphPattern::Reduced { inner } => GraphPattern::Reduced {
                inner: self.boxed(*inner)?,
            },
            GraphPattern::Slice {
                inner,
                start,
                length,
            } => GraphPattern::Slice {
                inner: self.boxed(*inner)?,
                start,
                length,
            },
            GraphPattern::Group {
                inner,
                variables,
                aggregates,
            } => {
                if aggregates.iter().any(|(v, _)| *v == self.variable) {
                    return Err(self.binds_itself());
                }
                let mut inner = self.boxed(*inner)?;
                // A key given a value keeps its place, so that no rows still make no group
                // (a group without keys over no rows is one group). The value is bound
                // under the group, where the pattern no longer binds it.
                if variables.iter().any(|v| self.is(v)) {
                    inner = Box::new(GraphPattern::Extend {
                        inner,
                        variable: self.variable.clone(),
                        expression: self.value.expression(),
                    });
                    self.grouped = true;
                }
                let mut out = Vec::with_capacity(aggregates.len());
                for (v, a) in aggregates {
                    out.push((v, self.aggregate(a)?));
                }
                GraphPattern::Group {
                    inner,
                    variables,
                    aggregates: out,
                }
            }
        })
    }

    fn boxed(&mut self, p: GraphPattern) -> Result<Box<GraphPattern>, Error> {
        Ok(Box::new(self.pattern(p)?))
    }

    fn boxed_expression(&mut self, e: Expression) -> Result<Box<Expression>, Error> {
        Ok(Box::new(self.expression(e)?))
    }

    fn order(&mut self, order: Vec<OrderExpression>) -> Result<Vec<OrderExpression>, Error> {
        order
            .into_iter()
            .map(|o| {
                Ok(match o {
                    OrderExpression::Asc(e) => OrderExpression::Asc(self.expression(e)?),
                    OrderExpression::Desc(e) => OrderExpression::Desc(self.expression(e)?),
                })
            })
            .collect()
    }

    fn aggregate(&mut self, a: AggregateExpression) -> Result<AggregateExpression, Error> {
        Ok(match a {
            AggregateExpression::FunctionCall {
                name,
                expr,
                distinct,
            } => AggregateExpression::FunctionCall {
                name,
                expr: self.expression(expr)?,
                distinct,
            },
            other => other,
        })
    }

    fn expression(&mut self, e: Expression) -> Result<Expression, Error> {
        Ok(match e {
            Expression::Variable(v) if self.is(&v) => self.value.expression(),
            Expression::Bound(v) if self.is(&v) => Expression::Literal(Literal::from(true)),
            Expression::Or(l, r) => {
                Expression::Or(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::And(l, r) => {
                Expression::And(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Equal(l, r) => {
                Expression::Equal(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::SameTerm(l, r) => {
                Expression::SameTerm(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Greater(l, r) => {
                Expression::Greater(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::GreaterOrEqual(l, r) => {
                Expression::GreaterOrEqual(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Less(l, r) => {
                Expression::Less(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::LessOrEqual(l, r) => {
                Expression::LessOrEqual(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Add(l, r) => {
                Expression::Add(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Subtract(l, r) => {
                Expression::Subtract(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Multiply(l, r) => {
                Expression::Multiply(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::Divide(l, r) => {
                Expression::Divide(self.boxed_expression(*l)?, self.boxed_expression(*r)?)
            }
            Expression::UnaryPlus(e) => Expression::UnaryPlus(self.boxed_expression(*e)?),
            Expression::UnaryMinus(e) => Expression::UnaryMinus(self.boxed_expression(*e)?),
            Expression::Not(e) => Expression::Not(self.boxed_expression(*e)?),
            Expression::If(c, t, f) => Expression::If(
                self.boxed_expression(*c)?,
                self.boxed_expression(*t)?,
                self.boxed_expression(*f)?,
            ),
            Expression::In(e, list) => {
                Expression::In(self.boxed_expression(*e)?, self.expressions(list)?)
            }
            Expression::Coalesce(list) => Expression::Coalesce(self.expressions(list)?),
            Expression::FunctionCall(f, args) => {
                Expression::FunctionCall(f, self.expressions(args)?)
            }
            Expression::Exists(p) => Expression::Exists(Box::new(self.pattern(*p)?)),
            other => other,
        })
    }

    fn expressions(&mut self, list: Vec<Expression>) -> Result<Vec<Expression>, Error> {
        list.into_iter().map(|e| self.expression(e)).collect()
    }

    /// The term, or None when the value can't stand there (a literal in a triple term's
    /// predicate).
    fn term(&mut self, t: TermPattern) -> Option<TermPattern> {
        Some(match t {
            TermPattern::Variable(v) if self.is(&v) => self.value.term(),
            TermPattern::Triple(t) => TermPattern::Triple(Box::new(self.triple(*t)?)),
            other => other,
        })
    }

    fn named_node(&mut self, p: NamedNodePattern) -> Option<NamedNodePattern> {
        match p {
            NamedNodePattern::Variable(v) if self.is(&v) => {
                self.value.iri().cloned().map(NamedNodePattern::NamedNode)
            }
            other => Some(other),
        }
    }

    fn graph_name(&mut self, g: GraphNamePattern) -> Option<GraphNamePattern> {
        match g {
            GraphNamePattern::Variable(v) if self.is(&v) => {
                self.value.iri().cloned().map(GraphNamePattern::NamedNode)
            }
            other => Some(other),
        }
    }

    /// The triple, or None when it can't match (a literal as its predicate).
    fn triple(&mut self, t: TriplePattern) -> Option<TriplePattern> {
        Some(TriplePattern {
            subject: self.term(t.subject)?,
            predicate: self.named_node(t.predicate)?,
            object: self.term(t.object)?,
        })
    }

    fn quad(&mut self, q: QuadPattern) -> Option<QuadPattern> {
        Some(QuadPattern {
            subject: self.term(q.subject)?,
            predicate: self.named_node(q.predicate)?,
            object: self.term(q.object)?,
            graph_name: self.graph_name(q.graph_name)?,
        })
    }

    fn ground(&mut self, t: GroundTermPattern) -> Option<GroundTermPattern> {
        Some(match t {
            GroundTermPattern::Variable(v) if self.is(&v) => self.value.ground(),
            GroundTermPattern::Triple(t) => {
                GroundTermPattern::Triple(Box::new(GroundTriplePattern {
                    subject: self.ground(t.subject)?,
                    predicate: self.named_node(t.predicate)?,
                    object: self.ground(t.object)?,
                }))
            }
            other => other,
        })
    }

    fn ground_quad(&mut self, q: GroundQuadPattern) -> Option<GroundQuadPattern> {
        Some(GroundQuadPattern {
            subject: self.ground(q.subject)?,
            predicate: self.named_node(q.predicate)?,
            object: self.ground(q.object)?,
            graph_name: self.graph_name(q.graph_name)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spargebra::SparqlParser;

    fn bound(query: &str, name: &str, value: Term) -> Result<String, Error> {
        let mut q = SparqlParser::new().parse_query(query).unwrap();
        bind_query(&mut q, &[(Variable::new_unchecked(name), value)], false)?;
        Ok(q.to_string())
    }

    fn lit(s: &str) -> Term {
        Term::Literal(Literal::new_simple_literal(s))
    }

    #[test]
    fn a_value_stays_a_literal_whatever_it_holds() {
        let out = bound(
            "SELECT (COUNT(*) AS ?n) WHERE { ?s <http://e/name> ?name }",
            "name",
            lit("} ; DROP ALL ; #\"\\\n"),
        )
        .unwrap();
        // The value is one literal of the pattern, its text escaped.
        assert!(SparqlParser::new().parse_query(&out).is_ok(), "{out}");
        assert!(out.contains(r#""} ; DROP ALL ; #\"\\\n""#), "{out}");
        assert!(!out.contains("?name"), "{out}");
    }

    #[test]
    fn a_sub_select_of_its_own_variable_is_left_alone() {
        let out = bound(
            "SELECT ?s WHERE { ?s ?p ?o { SELECT ?s WHERE { ?s ?q ?o } } }",
            "o",
            lit("x"),
        )
        .unwrap();
        assert_eq!(out.matches("?o").count(), 1, "{out}");
        assert!(
            bound(
                "SELECT ?s WHERE { { SELECT ?s WHERE { ?s ?q ?o } } }",
                "o",
                lit("x")
            )
            .is_err()
        );
    }

    /// As RDF4J binds (#2285).
    #[test]
    fn a_value_reaches_every_sub_select_when_asked() {
        let bound = |query: &str| {
            let mut q = SparqlParser::new().parse_query(query).unwrap();
            let value = [(Variable::new_unchecked("o"), lit("x"))];
            bind_query(&mut q, &value, true).map(|()| q.to_string())
        };
        let out = bound(
            "SELECT ?s { ?s ?p ?o { SELECT ?s { ?s ?q ?o { SELECT DISTINCT ?s { ?s ?r ?v \
             FILTER(?v = ?o) } LIMIT 5 } } } }",
        )
        .unwrap();
        assert!(
            !out.contains("?o") && out.matches("\"x\"").count() == 3,
            "{out}"
        );
        // A sub-select that computes a ?o of its own keeps it; the others take the value.
        let out = bound(
            "SELECT ?s { { SELECT ?s { ?s ?q ?v BIND(?v AS ?o) } } { SELECT ?s { ?s ?r ?o } } }",
        )
        .unwrap();
        assert!(
            out.contains("AS ?o") && out.matches("\"x\"").count() == 1,
            "{out}"
        );
        assert!(bound("SELECT ?s { { SELECT ?s { ?s ?q ?v BIND(?v AS ?o) } } }").is_err());
    }

    #[test]
    fn unused_bound_by_the_query_and_blank_nodes_are_refused() {
        let blank = Term::BlankNode(oxigraph::model::BlankNode::default());
        for (q, name, value) in [
            ("SELECT * WHERE { ?s ?p ?o }", "x", lit("a")),
            ("SELECT * WHERE { ?s ?p ?o BIND(1 AS ?x) }", "x", lit("a")),
            ("SELECT (COUNT(*) AS ?x) WHERE { ?s ?p ?o }", "x", lit("a")),
            ("SELECT * WHERE { ?s ?p ?o }", "o", blank),
        ] {
            assert!(
                matches!(bound(q, name, value), Err(Error::Request(_))),
                "{q}"
            );
        }
        let mut update = SparqlParser::new()
            .parse_update("INSERT { ?s ?p ?x } WHERE { ?s ?p ?o BIND(1 AS ?x) }")
            .unwrap();
        let Err(Error::Request(message)) = bind_update(
            &mut update,
            &[(Variable::new_unchecked("x"), lit("a"))],
            false,
        ) else {
            panic!()
        };
        assert!(message.contains("the update binds ?x"), "{message}");
    }
}
