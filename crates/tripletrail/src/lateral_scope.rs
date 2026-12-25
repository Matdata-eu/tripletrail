//! Outer variables that a sub-select under `LATERAL` uses and does not project (#1997). Such a
//! variable has no value in the sub-select, so a `BIND` or an `ORDER BY` with it does nothing
//! and the query answers other rows than its writer means. The answer stays; this says so.

use spargebra::Query;
use spargebra::algebra::{AggregateExpression, Expression, GraphPattern, OrderExpression};
use spargebra::term::{NamedNodePattern, TermPattern, Variable};
use std::collections::BTreeSet;

type Names<'a> = BTreeSet<&'a str>;

/// What to tell the user about `query`, on one line of ASCII; `None` when there is nothing.
pub(crate) fn warning(query: &Query) -> Option<String> {
    let (Query::Select { pattern, .. }
    | Query::Ask { pattern, .. }
    | Query::Describe { pattern, .. }
    | Query::Construct { pattern, .. }) = query;
    let mut missing = Names::new();
    look(pattern, &Names::new(), &mut missing);
    if missing.is_empty() {
        return None;
    }
    let names: Vec<String> = missing.into_iter().map(ascii).collect();
    let list = names.join(", ");
    let (it, them) = if names.len() == 1 {
        ("it has", "it")
    } else {
        ("they have", "them")
    };
    Some(format!(
        "A sub-select under LATERAL uses {list} of the pattern before it without selecting {them}, \
         so {it} no value there. Add {them} to the SELECT of the sub-select: SELECT {} ...",
        names.join(" ")
    ))
}

/// `?name`, with the characters a header can't hold as SPARQL's `\u` escapes.
fn ascii(name: &str) -> String {
    let mut out = "?".to_owned();
    for c in name.chars() {
        match u32::from(c) {
            _ if c.is_ascii() => out.push(c),
            n if n <= 0xFFFF => out.push_str(&format!("\\u{n:04X}")),
            n => out.push_str(&format!("\\U{n:08X}")),
        }
    }
    out
}

/// Looks for `LATERAL` in `p`; `outer` are the variables a `LATERAL` around `p` gives it.
fn look<'a>(p: &'a GraphPattern, outer: &Names<'a>, missing: &mut Names<'a>) {
    use GraphPattern as G;
    match p {
        G::Lateral { left, right } => {
            look(left, outer, missing);
            let mut visible = outer.clone();
            left.on_in_scope_variable(|v| {
                visible.insert(v.as_str());
            });
            if let Some((inner, projected)) = sub_select(right) {
                let mut uses = Uses::default();
                uses.pattern(inner);
                missing.extend(
                    uses.read
                        .into_iter()
                        .filter(|v| visible.contains(v) && !uses.bound.contains(v))
                        .filter(|v| !projected.iter().any(|p| p.as_str() == *v)),
                );
            }
            look(right, &visible, missing);
        }
        G::Project { inner, variables } => {
            let seen = variables
                .iter()
                .map(Variable::as_str)
                .filter(|v| outer.contains(v))
                .collect();
            look(inner, &seen, missing);
        }
        G::Bgp { .. } | G::Path { .. } | G::Values { .. } | G::Service { .. } => {}
        G::Join { left, right } | G::Union { left, right } | G::Minus { left, right } => {
            look(left, outer, missing);
            look(right, outer, missing);
        }
        G::LeftJoin {
            left,
            right,
            expression,
        } => {
            look(left, outer, missing);
            look(right, outer, missing);
            if let Some(e) = expression {
                look_exists(e, missing);
            }
        }
        G::Filter { expr, inner } => {
            look(inner, outer, missing);
            look_exists(expr, missing);
        }
        G::Extend {
            inner, expression, ..
        } => {
            look(inner, outer, missing);
            look_exists(expression, missing);
        }
        G::Graph { inner, .. }
        | G::OrderBy { inner, .. }
        | G::Group { inner, .. }
        | G::Distinct { inner }
        | G::Reduced { inner }
        | G::Slice { inner, .. } => look(inner, outer, missing),
    }
}

fn look_exists<'a>(e: &'a Expression, missing: &mut Names<'a>) {
    if let Expression::Exists(p) = e {
        look(p, &Names::new(), missing);
    }
    crate::udf::expression_children_ref(e, &mut |c| look_exists(c, missing));
}

/// The pattern and the variables of the sub-select that `p` is.
fn sub_select(p: &GraphPattern) -> Option<(&GraphPattern, &[Variable])> {
    match p {
        GraphPattern::Project { inner, variables } => Some((inner, variables)),
        GraphPattern::Distinct { inner }
        | GraphPattern::Reduced { inner }
        | GraphPattern::Slice { inner, .. } => sub_select(inner),
        _ => None,
    }
}

/// The variables a sub-select reads in its expressions, and those that something in it binds.
/// A sub-select inside it has a scope of its own: only what it projects counts.
#[derive(Default)]
struct Uses<'a> {
    read: Names<'a>,
    bound: Names<'a>,
}

impl<'a> Uses<'a> {
    fn pattern(&mut self, p: &'a GraphPattern) {
        use GraphPattern as G;
        match p {
            G::Bgp { patterns } => {
                for t in patterns {
                    self.term(&t.subject);
                    self.name(&t.predicate);
                    self.term(&t.object);
                }
            }
            G::Path {
                subject, object, ..
            } => {
                self.term(subject);
                self.term(object);
            }
            G::Values { variables, .. } | G::Project { variables, .. } => {
                self.bound.extend(variables.iter().map(Variable::as_str));
            }
            G::Join { left, right }
            | G::Lateral { left, right }
            | G::Union { left, right }
            | G::Minus { left, right } => {
                self.pattern(left);
                self.pattern(right);
            }
            G::LeftJoin {
                left,
                right,
                expression,
            } => {
                self.pattern(left);
                self.pattern(right);
                if let Some(e) = expression {
                    self.expression(e);
                }
            }
            G::Filter { expr, inner } => {
                self.pattern(inner);
                self.expression(expr);
            }
            G::Extend {
                inner,
                variable,
                expression,
            } => {
                self.pattern(inner);
                self.expression(expression);
                self.bound.insert(variable.as_str());
            }
            G::OrderBy { inner, expression } => {
                self.pattern(inner);
                for o in expression {
                    let (OrderExpression::Asc(e) | OrderExpression::Desc(e)) = o;
                    self.expression(e);
                }
            }
            G::Group {
                inner, aggregates, ..
            } => {
                self.pattern(inner);
                for (variable, aggregate) in aggregates {
                    self.bound.insert(variable.as_str());
                    if let AggregateExpression::FunctionCall { expr, .. } = aggregate {
                        self.expression(expr);
                    }
                }
            }
            G::Graph { name, inner } => {
                self.name(name);
                self.pattern(inner);
            }
            G::Service { inner, .. }
            | G::Distinct { inner }
            | G::Reduced { inner }
            | G::Slice { inner, .. } => self.pattern(inner),
        }
    }

    fn name(&mut self, n: &'a NamedNodePattern) {
        if let NamedNodePattern::Variable(v) = n {
            self.bound.insert(v.as_str());
        }
    }

    fn term(&mut self, t: &'a TermPattern) {
        match t {
            TermPattern::Variable(v) => {
                self.bound.insert(v.as_str());
            }
            #[allow(unreachable_patterns, reason = "only with RDF 1.2")]
            TermPattern::Triple(t) => {
                self.term(&t.subject);
                self.name(&t.predicate);
                self.term(&t.object);
            }
            _ => {}
        }
    }

    fn expression(&mut self, e: &'a Expression) {
        match e {
            Expression::Variable(v) | Expression::Bound(v) => {
                self.read.insert(v.as_str());
            }
            Expression::Exists(p) => self.pattern(p),
            _ => {}
        }
        crate::udf::expression_children_ref(e, &mut |c| self.expression(c));
    }
}

#[cfg(test)]
mod tests {
    use spargebra::SparqlParser;

    fn warning(query: &str) -> Option<String> {
        super::warning(
            &SparqlParser::new()
                .parse_query(query)
                .unwrap_or_else(|e| panic!("{query}: {e}")),
        )
    }

    #[test]
    fn an_outer_variable_that_is_not_selected_is_named() {
        for query in [
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s ?d { ?s <p:at> ?sw BIND(ABS(?w - ?sw) AS ?d) } ORDER BY ?d LIMIT 1 } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT DISTINCT ?s (?w + ?sw AS ?d) { ?s <p:at> ?sw } } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?sw } ORDER BY ABS(?w - ?sw) LIMIT 1 } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?sw FILTER(?sw < ?w) } } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT * { ?s <p:at> ?sw FILTER(?sw < ?w) } } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT (SUM(?sw * ?w) AS ?n) { ?s <p:at> ?sw } } }",
            "ASK { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?sw FILTER EXISTS { ?s <p:q> ?q FILTER(?q > ?w) } } } }",
            "ASK { ?o <p:at> ?w OPTIONAL { ?o <p:x> ?x LATERAL { SELECT ?s { ?s <p:at> ?sw FILTER(?x > ?sw) } } } }",
        ] {
            let text = warning(query).unwrap_or_else(|| panic!("no warning: {query}"));
            assert!(text.contains("LATERAL uses ?"), "{text}");
        }
        assert_eq!(
            warning("SELECT * { ?o <p:at> ?w ; <p:z> ?z LATERAL { SELECT ?s { ?s <p:at> ?a FILTER(?a < ?w && ?a > ?z) } } }").unwrap(),
            "A sub-select under LATERAL uses ?w, ?z of the pattern before it without selecting them, so \
             they have no value there. Add them to the SELECT of the sub-select: SELECT ?w ?z ..."
        );
    }

    #[test]
    fn a_variable_from_two_laterals_up_must_be_selected_at_each() {
        let query = |select: &str| {
            format!(
                "SELECT * {{ ?o <p:at> ?w LATERAL {{ SELECT ?w ?s ?d {{ ?s <p:at> ?a
                 LATERAL {{ SELECT {select} {{ ?s <p:z> ?z BIND(?w + ?z AS ?d) }} }} }} }} }}"
            )
        };
        assert!(warning(&query("?s ?d")).unwrap().contains("uses ?w of"));
        assert_eq!(warning(&query("?w ?s ?d")), None);
    }

    #[test]
    fn other_queries_give_none() {
        for query in [
            // Selected.
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?w ?s { ?s <p:at> ?a FILTER(?a < ?w) } } }",
            // Bound in the sub-select itself.
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?w FILTER(?w > 1) } } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?a BIND(1 AS ?w) FILTER(?w > ?a) } } }",
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { VALUES ?w { 1 } ?s <p:at> ?a FILTER(?w > ?a) } } }",
            // Not of the outer pattern.
            "SELECT * { ?o <p:at> ?w LATERAL { SELECT ?s { ?s <p:at> ?a FILTER(?typo > ?a) } } }",
            // No sub-select, and no LATERAL.
            "SELECT * { ?o <p:at> ?w LATERAL { ?s <p:at> ?a FILTER(?a < ?w) } }",
            "SELECT * { ?o <p:at> ?w { SELECT ?s { ?s <p:at> ?a FILTER(?a < ?w) } } }",
        ] {
            assert_eq!(warning(query), None, "{query}");
        }
    }

    #[test]
    fn the_text_is_ascii() {
        let text = warning("SELECT * { ?o <p:at> ?größe LATERAL { SELECT ?s { ?s <p:at> ?a FILTER(?a < ?größe) } } }").unwrap();
        assert!(
            text.is_ascii() && text.contains("?gr\\u00F6\\u00DFe"),
            "{text}"
        );
    }
}
