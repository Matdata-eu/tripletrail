//! Policy terms only TripleTrail's engine enforces, not the sparql-guard proxy (enterprise#120):
//! write terms and transitive paths. The list is `ui/native-terms.json`, shared with the
//! Access page, which marks them "TripleTrail only"; the server gives it to the page and says
//! which of them each shape uses.

use serde_json::Value;
use std::sync::LazyLock;
use tripletrail::oxigraph::model::{Term, Triple};

// A test checks that it parses and lists terms.
static LIST: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../ui/native-terms.json")).unwrap_or_default()
});

/// Every native-only term, as `{term, label, reason}`.
pub(crate) fn all() -> &'static Value {
    &LIST["terms"]
}

/// The native-only terms `triples` use, as predicates or objects, each once, in the list's order.
pub(crate) fn used(triples: &[Triple]) -> Vec<Value> {
    let iris: Vec<&str> = triples
        .iter()
        .flat_map(|t| {
            let object = match &t.object {
                Term::NamedNode(n) => Some(n.as_str()),
                _ => None,
            };
            [Some(t.predicate.as_str()), object]
        })
        .flatten()
        .collect();
    all()
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| iris.iter().any(|i| t["term"] == *i))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::io::{RdfFormat, RdfParser};

    fn triples(turtle: &str) -> Vec<Triple> {
        RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(turtle.as_bytes())
            .map(|t| Triple::from(t.unwrap()))
            .collect()
    }

    #[test]
    fn write_terms_and_transitive_paths_are_native_only() {
        let labels = |turtle: &str| -> Vec<String> {
            used(&triples(turtle))
                .iter()
                .map(|t| t["label"].as_str().unwrap().to_owned())
                .collect()
        };
        let head = "@prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix ex: <http://e/> .";
        assert_eq!(
            labels(&format!(
                "{head} ex:S a sh:NodeShape ; sh:targetClass ex:C ;
                   sh:property [ sh:path [ sh:zeroOrMorePath ex:partOf ] ; sh:hasValue ex:a ] ."
            )),
            ["sh:zeroOrMorePath"]
        );
        assert_eq!(
            labels(&format!(
                "{head} ex:P a sg:Policy ; sg:agent sg:Anyone ; sg:writeAllGraphs true ;
                   sg:editableIf ex:S ; sg:visibleIf ex:S ."
            )),
            ["sg:editableIf", "sg:writeAllGraphs"]
        );
        assert_eq!(
            labels(&format!(
                "{head} ex:P sg:visibleIf ex:S ; sg:readAllGraphs true ."
            )),
            Vec::<String>::new()
        );
        // Every entry has its label and its reason, as the page shows them.
        assert_eq!(all().as_array().unwrap().len(), 5);
        for t in all().as_array().unwrap() {
            assert!(t["term"].as_str().unwrap().starts_with("http"), "{t}");
            assert!(t["label"].as_str().unwrap().contains(':'), "{t}");
            assert!(t["reason"].as_str().unwrap().len() > 40, "{t}");
        }
    }

    /// The read-only examples of sparql-guard's docs (the shapes of `sg:visibleIf` and
    /// `sg:hideProperties` rules) use no native-only term; the write rules would.
    #[test]
    fn sparql_guards_read_only_examples_use_no_native_only_term() {
        let fixture: Value =
            serde_json::from_str(include_str!("../ui/test/policy-examples.json")).unwrap();
        for e in fixture["examples"].as_array().unwrap() {
            assert_eq!(
                used(&triples(e["turtle"].as_str().unwrap())),
                Vec::<Value>::new(),
                "{}",
                e["name"]
            );
        }
    }
}
