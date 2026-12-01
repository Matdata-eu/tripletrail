//! SHACL pre-binding of `$this` in a SPARQL constraint (#668): the focus node is bound in every
//! part of the query, nested groups, `UNION` branches, `OPTIONAL`, sub-selects and
//! `FILTER (NOT) EXISTS` included, not only where the outer pattern binds it.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{GraphNameRef, NamedNode};

const DATA: &str = r#"
<http://ex/a> a <http://ex/C> .
<http://ex/b> a <http://ex/C> ; <http://ex/p> <http://ex/x> .
<http://ex/c> a <http://ex/C> ; <http://ex/p> <http://ex/x>, <http://ex/y> .
"#;

/// The focus nodes the constraint `select` (a `SELECT $this WHERE …` over `ex:`) reports, sorted.
fn focus_nodes(select: &str) -> Result<Vec<String>, String> {
    let shapes = NamedNode::new_unchecked("urn:shapes");
    let e = Engine::new().unwrap();
    e.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let ttl = format!(
        r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://ex/> .
ex:S a sh:NodeShape ; sh:targetClass ex:C ; sh:sparql ex:Q .
ex:Q a sh:SPARQLConstraint ; sh:message "failed" ; sh:select """
PREFIX ex: <http://ex/>
{select}""" ."#
    );
    e.load_into(shapes.clone(), RdfFormat::Turtle, ttl.as_bytes())
        .unwrap();
    let mut found = Vec::new();
    e.validate_results(&shapes, GraphNameRef::DefaultGraph, &mut |r| {
        found.push(r.focus_node.to_string())
    })
    .map_err(|e| e.to_string())?;
    found.sort();
    found.dedup();
    Ok(found)
}

const A: &str = "<http://ex/a>";
const B: &str = "<http://ex/b>";
const C: &str = "<http://ex/c>";

#[test]
fn this_is_bound_in_a_union_branch_that_only_filters() {
    // The issue's query: no `ex:p`, or two different ones.
    assert_eq!(
        focus_nodes(
            "SELECT $this WHERE { $this a ex:C . \
             { FILTER NOT EXISTS { $this ex:p ?any } } UNION { $this ex:p ?a, ?b . FILTER(?a != ?b) } }"
        )
        .unwrap(),
        [A, C]
    );
}

#[test]
fn this_is_bound_in_nested_groups() {
    let cases: &[(&str, &[&str])] = &[
        // A group that only filters, joined after the outer pattern.
        (
            "SELECT $this WHERE { $this a ex:C . { FILTER NOT EXISTS { $this ex:p ?any } } }",
            &[A],
        ),
        // `FILTER EXISTS` inside a `UNION` branch.
        (
            "SELECT $this WHERE { $this a ex:C . \
             { FILTER EXISTS { $this ex:p ex:y } } UNION { FILTER(false) } }",
            &[C],
        ),
        // `OPTIONAL` whose pattern only filters on `$this`.
        (
            "SELECT $this WHERE { $this a ex:C . \
             OPTIONAL { FILTER EXISTS { $this ex:p ?any } BIND(true AS ?has) } \
             FILTER(!BOUND(?has)) }",
            &[A],
        ),
        // A sub-select returning `$this`, with `$this` only in a nested group of it.
        (
            "SELECT $this WHERE { $this a ex:C . \
             { SELECT $this WHERE { { FILTER NOT EXISTS { $this ex:p ?any } } } } }",
            &[A],
        ),
        // Deeper: a union in a group in a group.
        (
            "SELECT $this WHERE { $this a ex:C . \
             { { { FILTER(false) } UNION { FILTER NOT EXISTS { $this ex:p ex:y } } } } }",
            &[A, B],
        ),
    ];
    for (select, expected) in cases {
        assert_eq!(focus_nodes(select).unwrap(), *expected, "{select}");
    }
}

#[test]
fn minus_stays_refused_with_pre_bound_variables() {
    // SHACL 5.2.1 does not allow `MINUS` in a query with pre-bound variables.
    let e =
        focus_nodes("SELECT $this WHERE { $this a ex:C . MINUS { $this ex:p ?any } }").unwrap_err();
    assert!(e.contains("MINUS"), "{e}");
}
