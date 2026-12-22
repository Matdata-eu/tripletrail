//! Policy terms only TripleTrail's engine enforces, not the sparql-guard proxy (enterprise#120):
//! the write terms, which the proxy loads and ignores. The list is `ui/native-terms.json`,
//! shared with the Access page, which marks them "TripleTrail only"; the server gives it to the
//! page with the shapes (`nativeTerms`).

use serde_json::Value;
use std::sync::LazyLock;

// A test checks that it parses and lists terms.
static LIST: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../ui/native-terms.json")).unwrap_or_default()
});

/// Every native-only term, as `{term, label, reason}`.
pub(crate) fn all() -> &'static Value {
    &LIST["terms"]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::SG;

    #[test]
    fn the_write_terms_are_native_only() {
        let labels: Vec<&str> = all()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["label"].as_str().unwrap())
            .collect();
        assert_eq!(
            labels,
            [
                "sg:editableIf",
                "sg:writeAllGraphs",
                "sg:writeGraph",
                "sg:appendAllGraphs",
                "sg:appendGraph"
            ]
        );
        // Every entry has its IRI, its label and its reason, as the page shows them.
        for t in all().as_array().unwrap() {
            let term = t["term"].as_str().unwrap();
            let local = term.strip_prefix(SG).unwrap();
            assert_eq!(t["label"], format!("sg:{local}"), "{t}");
            assert!(t["reason"].as_str().unwrap().len() > 40, "{t}");
        }
    }
}
