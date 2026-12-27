//! tripletrail: limits on the size of a query (enterprise #306).
//!
//! The parser and all that reads its result are recursive, and the result gets as deep as the
//! query is nested or long. The parser itself keeps to these limits, so that no caller can leave
//! them out:
//!
//! - [`check_nesting`] looks at the text, before the parser recurses into it.
//! - The grammar counts the members of each chain (`a + b + c`, `{} UNION {} UNION {}`, the
//!   elements of a group) before it makes a tree of them, up to [`MAX_CHAINED`] in one query:
//!   freeing a tree is recursive too.
//! - [`check_query`] and [`check_update`] count the nodes of the parsed algebra.

use crate::algebra::{
    AggregateExpression, Expression, GraphPattern, OrderExpression, PropertyPathExpression,
};
use crate::{GraphUpdateOperation, Query, Update};

/// The deepest nesting of brackets, and the longest run of prefix signs, a query may have.
pub const MAX_NESTING: usize = 1_000;

/// The most algebra nodes a query, or one operation of an update, may have.
pub const MAX_NODES: usize = 10_000;

/// The most algebra nodes the operations of an update may have together. They run one after the
/// other and make no tree deeper, so this only bounds the memory that they take.
pub const MAX_UPDATE_NODES: usize = 50 * MAX_NODES;

/// The most members of chains the parser reads. More than [`MAX_NODES`], as it may read a part of
/// a query more than once.
pub(crate) const MAX_CHAINED: usize = 10 * MAX_NODES;

/// Refuses a query or update text whose brackets nest deeper than [`MAX_NESTING`], or with a
/// longer run of `!`, `-` or `+` signs (each a level of the parser). Strings, IRIs and
/// comments are skipped.
pub fn check_nesting(text: &str) -> Result<(), String> {
    let b = text.as_bytes();
    let (mut depth, mut deepest, mut signs, mut most_signs) = (0usize, 0usize, 0usize, 0usize);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'(' | b'[' | b'{' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            b'#' => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let long = b[i..].starts_with(&[c, c, c]);
                i += if long { 3 } else { 1 };
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == c && (!long || b[i..].starts_with(&[c, c, c])) {
                        i += if long { 2 } else { 0 };
                        break;
                    }
                    if !long && b[i] == b'\n' {
                        break;
                    }
                    i += 1;
                }
            }
            // An IRI: `<` followed by no space up to `>`. A `<` that is a comparison is
            // followed by a space or `=`, or reaches a space before any `>`.
            b'<' => {
                if let Some(end) = iri(&b[i..]) {
                    i += end;
                } else if b.get(i + 1) == Some(&b'<') && iri(&b[i + 1..]).is_none() {
                    // A triple term, `<<`; in `?a <<urn:b>` the first is a comparison.
                    depth += 1;
                    deepest = deepest.max(depth);
                    i += 1;
                }
            }
            b'>' if b.get(i + 1) == Some(&b'>') => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => {}
        }
        if matches!(c, b'!' | b'-' | b'+') && b.get(i + 1) != Some(&b'=') {
            signs += 1;
            most_signs = most_signs.max(signs);
        } else if !c.is_ascii_whitespace() && !matches!(c, b'(') {
            signs = 0;
        }
        i += 1;
    }
    if deepest > MAX_NESTING || most_signs > MAX_NESTING {
        return Err(format!(
            "the query nests {} levels deep, at most {MAX_NESTING} are allowed",
            deepest.max(most_signs)
        ));
    }
    Ok(())
}

/// Where the IRI that `text` starts with ends, if its `<` starts one.
fn iri(text: &[u8]) -> Option<usize> {
    text[1..]
        .iter()
        .position(|&x| x == b'>' || x.is_ascii_whitespace() || x == b'<')
        .map(|n| n + 1)
        .filter(|&n| text[n] == b'>')
}

/// Refuses a query of more than [`MAX_NODES`] algebra nodes.
pub fn check_query(query: &Query) -> Result<(), String> {
    let pattern = match query {
        Query::Select { pattern, .. }
        | Query::Construct { pattern, .. }
        | Query::Describe { pattern, .. }
        | Query::Ask { pattern, .. } => pattern,
    };
    limit(Nodes::default().pattern(pattern).count())
}

/// Refuses an update with an operation of more than [`MAX_NODES`] algebra nodes, or with more
/// than [`MAX_UPDATE_NODES`] in all. The templates of `DELETE` and `INSERT` are lists, read in a
/// loop: they count for the whole only.
pub fn check_update(update: &Update) -> Result<(), String> {
    let mut all = 0;
    for (i, op) in update.operations.iter().enumerate() {
        if let GraphUpdateOperation::DeleteInsert {
            delete,
            insert,
            pattern,
            ..
        } = op
        {
            let n = Nodes::default().pattern(pattern).count();
            if n > MAX_NODES {
                return Err(format!(
                    "operation {} of the update is too large: more than {MAX_NODES} patterns and \
                     expressions. {ADVICE}, or DELETE DATA to remove triples that are known",
                    i + 1
                ));
            }
            all += n + delete.len() + insert.len();
            if all > MAX_UPDATE_NODES {
                return Err(format!(
                    "the update is too large: its operations have more than {MAX_UPDATE_NODES} \
                     patterns and expressions together. Send them in several requests"
                ));
            }
        }
    }
    Ok(())
}

/// What a user can do about a query with too many patterns or expressions.
pub(crate) const ADVICE: &str = "Use VALUES or IN instead of many UNION or ||";

fn limit(n: usize) -> Result<(), String> {
    if n > MAX_NODES {
        return Err(format!(
            "the query is too large: more than {MAX_NODES} patterns and expressions. {ADVICE}"
        ));
    }
    Ok(())
}

/// Counts nodes with a stack of its own instead of recursion.
#[derive(Default)]
struct Nodes<'a> {
    todo: Vec<Node<'a>>,
}

enum Node<'a> {
    Pattern(&'a GraphPattern),
    Expression(&'a Expression),
    Path(&'a PropertyPathExpression),
}

impl<'a> Nodes<'a> {
    fn pattern(mut self, p: &'a GraphPattern) -> Self {
        self.todo.push(Node::Pattern(p));
        self
    }

    fn count(mut self) -> usize {
        let mut n = 0;
        while let Some(node) = self.todo.pop() {
            n += 1;
            // Stop early: a query far over the limit need not be counted to the end.
            if n > MAX_NODES {
                return n;
            }
            match node {
                Node::Pattern(p) => self.children(p, &mut n),
                Node::Expression(e) => self.expression(e),
                Node::Path(p) => match p {
                    PropertyPathExpression::NamedNode(_)
                    | PropertyPathExpression::NegatedPropertySet(_) => {}
                    PropertyPathExpression::Reverse(a)
                    | PropertyPathExpression::ZeroOrMore(a)
                    | PropertyPathExpression::OneOrMore(a)
                    | PropertyPathExpression::ZeroOrOne(a)
                    | PropertyPathExpression::Bounded { path: a, .. } => {
                        self.todo.push(Node::Path(a))
                    }
                    PropertyPathExpression::Sequence(a, b)
                    | PropertyPathExpression::Alternative(a, b) => {
                        self.todo.push(Node::Path(a));
                        self.todo.push(Node::Path(b));
                    }
                },
            }
        }
        n
    }

    fn children(&mut self, p: &'a GraphPattern, n: &mut usize) {
        let todo = &mut self.todo;
        match p {
            // Each triple pattern becomes a join of its own.
            GraphPattern::Bgp { patterns } => *n += patterns.len(),
            GraphPattern::Path { path, .. } => todo.push(Node::Path(path)),
            GraphPattern::Join { left, right }
            | GraphPattern::Union { left, right }
            | GraphPattern::Minus { left, right } => {
                todo.push(Node::Pattern(left));
                todo.push(Node::Pattern(right));
            }
            #[cfg(feature = "sep-0006")]
            GraphPattern::Lateral { left, right } => {
                todo.push(Node::Pattern(left));
                todo.push(Node::Pattern(right));
            }
            GraphPattern::LeftJoin {
                left,
                right,
                expression,
            } => {
                todo.push(Node::Pattern(left));
                todo.push(Node::Pattern(right));
                if let Some(e) = expression {
                    todo.push(Node::Expression(e));
                }
            }
            GraphPattern::Filter { expr, inner } => {
                todo.push(Node::Expression(expr));
                todo.push(Node::Pattern(inner));
            }
            GraphPattern::Extend {
                inner, expression, ..
            } => {
                todo.push(Node::Expression(expression));
                todo.push(Node::Pattern(inner));
            }
            GraphPattern::OrderBy { inner, expression } => {
                todo.push(Node::Pattern(inner));
                for e in expression {
                    let (OrderExpression::Asc(e) | OrderExpression::Desc(e)) = e;
                    todo.push(Node::Expression(e));
                }
            }
            GraphPattern::Group {
                inner, aggregates, ..
            } => {
                todo.push(Node::Pattern(inner));
                for (_, a) in aggregates {
                    if let AggregateExpression::FunctionCall { expr, .. } = a {
                        todo.push(Node::Expression(expr));
                    }
                }
            }
            GraphPattern::Graph { inner, .. }
            | GraphPattern::Project { inner, .. }
            | GraphPattern::Distinct { inner }
            | GraphPattern::Reduced { inner }
            | GraphPattern::Slice { inner, .. }
            | GraphPattern::Service { inner, .. } => todo.push(Node::Pattern(inner)),
            GraphPattern::Values { .. } => {}
        }
    }

    fn expression(&mut self, e: &'a Expression) {
        let todo = &mut self.todo;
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
                todo.push(Node::Expression(a));
                todo.push(Node::Expression(b));
            }
            Expression::UnaryPlus(a) | Expression::UnaryMinus(a) | Expression::Not(a) => {
                todo.push(Node::Expression(a))
            }
            Expression::In(a, list) => {
                todo.push(Node::Expression(a));
                // A list of constants is read in a loop; anything else is an expression.
                todo.extend(
                    list.iter()
                        .filter(|e| !matches!(e, Expression::NamedNode(_) | Expression::Literal(_)))
                        .map(Node::Expression),
                );
            }
            Expression::Exists(p) => todo.push(Node::Pattern(p)),
            Expression::If(a, b, c) => {
                todo.push(Node::Expression(a));
                todo.push(Node::Expression(b));
                todo.push(Node::Expression(c));
            }
            Expression::Coalesce(args) | Expression::FunctionCall(_, args) => {
                todo.extend(args.iter().map(Node::Expression))
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nodes(q: &str) -> usize {
        let q = crate::SparqlParser::new().parse_query(q).unwrap();
        let Query::Select { pattern, .. } = &q else {
            panic!()
        };
        Nodes::default().pattern(pattern).count()
    }

    #[test]
    fn nesting_skips_strings_iris_and_comments() {
        let deep = |n| format!("ASK {{ FILTER({}true{}) }}", "(".repeat(n), ")".repeat(n));
        assert!(check_nesting(&deep(900)).is_ok());
        assert!(check_nesting(&deep(1001)).is_err());
        let signs = |n| format!("ASK {{ FILTER({}true) }}", "! ".repeat(n));
        assert!(check_nesting(&signs(900)).is_ok());
        assert!(check_nesting(&signs(1001)).is_err());
        // `-` in a negative number list and `!=` are no levels.
        let list = format!("ASK {{ FILTER(?x IN ({})) }}", vec!["-1"; 5000].join(", "));
        assert!(check_nesting(&list).is_ok());
        let ne = format!("ASK {{ FILTER({}) }}", vec!["?x != 1"; 2000].join(" && "));
        assert!(check_nesting(&ne).is_ok());
        let quoted = "(".repeat(5000);
        for text in [
            format!("ASK {{ FILTER(?x = \"{quoted}\") }}"),
            format!("ASK {{ FILTER(?x = '''{quoted}\n''') }}"),
            format!("ASK {{ ?s ?p <urn:{quoted}> }}"),
            format!("# {quoted}\nASK {{}}"),
        ] {
            assert!(check_nesting(&text).is_ok(), "{}", &text[..40]);
        }
        // Triple terms, and comparisons with an IRI, which open none.
        let terms = |n| format!("ASK {{ {}?s ?p ?o{} ?p ?o }}", "<< ".repeat(n), " >> ?p ?o".repeat(n));
        assert!(check_nesting(&terms(900)).is_ok());
        assert!(check_nesting(&terms(1001)).is_err());
        let less = vec!["?x<<urn:a>"; 2000].join(" && ");
        assert!(check_nesting(&format!("ASK {{ FILTER({less}) }}")).is_ok());
        // A comparison is no IRI: the bracket after it still counts.
        assert!(check_nesting(&format!("ASK {{ FILTER(?a < ?b && {}) }}", deep(1001))).is_err());
    }

    #[test]
    fn nodes_count_patterns_and_expressions_but_not_values() {
        // The projection, the BGP and its two triple patterns.
        assert_eq!(nodes("SELECT * { ?s ?p ?o . ?o ?q ?r }"), 4);
        // LATERAL and its two sides with a triple pattern each.
        assert_eq!(nodes("SELECT * { ?s ?p ?o LATERAL { ?o ?q ?r } }"), 6);
        assert_eq!(nodes("SELECT * { ?s ?p ?o FILTER(?o > 1 && ?o < 9) }"), 11);
        let values = (0..20_000)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(nodes(&format!("SELECT * {{ VALUES ?x {{ {values} }} }}")) < 5);
        let list = values.replace(' ', ",");
        assert!(nodes(&format!("SELECT * {{ ?s ?p ?x FILTER(?x IN ({list})) }}")) < 10);
        let union = vec!["{ ?s ?p ?o }"; 6000].join(" UNION ");
        for text in [format!("ASK {{ {union} }}"), format!("ASK {{ {} }}", "?s ?p ?o .".repeat(10_001))] {
            let error = crate::SparqlParser::new().parse_query(&text).unwrap_err();
            assert!(error.is_too_large(), "{error}");
        }
    }

    #[test]
    fn the_parser_keeps_to_the_limits() {
        let n = 200_000;
        let deep = |open: &str, close: &str| format!("{}1{}", open.repeat(n), close.repeat(n));
        let group = |element: &str| format!("ASK {{ {} }}", element.repeat(n));
        let filter = |e: String| format!("ASK {{ FILTER({e}) }}");
        for text in [
            filter(deep("(", ")")),
            filter(deep("!", "")),
            filter(deep("", "+1")),
            filter(deep("", "*1")),
            filter(deep("", "||1")),
            filter(deep("", "&&1")),
            // The first member of each chain holds the next one.
            filter(deep("", "+1").replace("1+1+1+1+1", "(1+1+1+1)+1")),
            group("FILTER(1)"),
            group("OPTIONAL{}"),
            group("MINUS{}"),
            group("{?s ?p ?o}"),
            group("?s <a:a>* ?o ."),
            format!("ASK {{ {{}}{} }}", "UNION{}".repeat(n)),
            format!("ASK {{ ?s <a:a>{} ?o }}", "/<a:a>".repeat(n)),
            format!("ASK {{ ?s <a:a>{} ?o }}", "|<a:a>".repeat(n)),
            (0..n).fold("ASK {".to_owned(), |t, i| t + &format!("BIND(1 AS ?v{i})")) + "}",
            (0..n).fold("SELECT".to_owned(), |t, i| t + &format!("(1 AS ?v{i})")) + "{}",
            (0..n).fold("SELECT*{}GROUP BY".to_owned(), |t, i| t + &format!("(1 AS ?v{i})")),
        ] {
            // What follows is wrong: what was read until there is freed.
            for text in [text.clone(), text + " nonsense"] {
                let error = crate::SparqlParser::new().parse_query(&text).unwrap_err();
                assert!(error.is_too_large(), "{}: {error}", &text[..60]);
            }
        }
        let update = format!("DELETE WHERE {{ {} }}", "GRAPH <a:a> {?s ?p ?o}".repeat(n));
        let error = crate::SparqlParser::new().parse_update(&update).unwrap_err();
        assert!(error.is_too_large(), "{error}");
        let data = format!("INSERT DATA {{ {} }}", "<a:a> <a:b> 1 .".repeat(200_000));
        assert!(crate::SparqlParser::new().parse_update(&data).is_ok());
    }

    #[test]
    fn the_operations_of_an_update_count_one_by_one() {
        let parse = |update: &str| crate::SparqlParser::new().parse_update(update);
        let set = "DELETE { <a:a> <a:b> ?o } INSERT { <a:a> <a:b> 1 } \
                   WHERE { OPTIONAL { <a:a> <a:b> ?o } } ;";
        assert_eq!(parse(&set.repeat(20_000)).unwrap().operations.len(), 20_000);
        // Together they take memory, so there is an end to that too.
        let error = parse(&set.repeat(100_000)).unwrap_err();
        assert!(error.is_too_large());
        assert!(error.to_string().contains("several requests"), "{error}");
        // A template is a list.
        let template = "<a:a> <a:b> ?o .".repeat(20_000);
        assert!(parse(&format!("INSERT {{ {template} }} WHERE {{ ?s ?p ?o }}")).is_ok());
        // One operation that is too large, after many small ones.
        let large = "{ ?s ?p ?o } UNION ".repeat(6_000);
        let error = parse(&format!(
            "{} DELETE {{ ?s ?p ?o }} WHERE {{ {large} {{}} }}",
            set.repeat(3)
        ))
        .unwrap_err();
        assert!(error.is_too_large());
        assert!(error.to_string().contains("operation 4 of"), "{error}");
        let data = "INSERT DATA { <a:a> <a:b> 1 } ;".repeat(1_000);
        assert!(crate::SparqlParser::new().parse_update(&data).is_ok());
    }
}
