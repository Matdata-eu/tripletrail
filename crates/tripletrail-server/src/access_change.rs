//! What a change through `/$/access` changed, for the audit log (enterprise #262): the `change` of
//! its line. A key is named by its id, never by its value or hash, and a policy file by the
//! SHA-256 of its text.

use crate::access::Change;
use crate::auth::{sha256, to_hex};
use serde_json::{Map, Value, json};

/// The characters kept of a text: an IRI or a label is shorter.
const MAX_TEXT: usize = 1000;

/// The change a request asks for, filled in as it is made. `None` for a request that asks for
/// none, such as a read.
#[derive(Default)]
pub(crate) struct Changed(Option<Map<String, Value>>);

impl Changed {
    /// What `change` says it does, before it is tried: a refused or failed one is logged too.
    pub(crate) fn asked(&mut self, change: &Change) {
        let (kind, fields) = match change {
            Change::Policy { dataset, policy } => (
                "policy",
                json!({ "dataset": dataset, "id": text(&policy["id"]) }),
            ),
            Change::RemovePolicy { dataset, id } => {
                ("removePolicy", json!({ "dataset": dataset, "id": cut(id) }))
            }
            Change::Shape {
                dataset,
                id,
                turtle,
            } => (
                if turtle.is_some() {
                    "shape"
                } else {
                    "removeShape"
                },
                json!({ "dataset": dataset, "id": cut(id) }),
            ),
            Change::Anonymous(on) => ("anonymous", json!({ "anonymous": on })),
            Change::Restore(version) => ("restore", json!({ "version": version })),
            Change::Key(spec) => ("key", key(spec)),
        };
        self.set("kind", kind.into());
        if let Value::Object(fields) = fields {
            for (name, value) in fields {
                self.set(&name, value);
            }
        }
    }

    /// A key taken away: `entry` is what the configuration had for it.
    pub(crate) fn revoked(&mut self, id: &str, entry: &Value) {
        self.set("kind", "revokeKey".into());
        self.set("id", id.into());
        if let Value::Object(fields) = key(entry) {
            for (name, value) in fields {
                self.set(&name, value);
            }
        }
    }

    /// The texts of a policy file before and after.
    pub(crate) fn file(&mut self, before: &str, after: &str) {
        self.set("before", file_state(Some(before)));
        self.set("after", file_state(Some(after)));
    }

    /// The files that a restore wrote: name, text before (`None`: there was none) and after.
    pub(crate) fn files(&mut self, files: &[(String, Option<String>, String)]) {
        let files = files
            .iter()
            .filter(|(_, before, after)| before.as_ref() != Some(after))
            .map(|(name, before, after)| {
                json!({
                    "file": name,
                    "before": file_state(before.as_deref()),
                    "after": file_state(Some(after)),
                })
            })
            .collect::<Vec<_>>();
        self.set("files", files.into());
    }

    /// The proposal that holds the change (`auth.review`), who made it, and what this request
    /// asks with it: `propose`, `approve` or `reject`. The line's outcome says whether it was done.
    pub(crate) fn proposal(&mut self, n: u64, by: Option<&str>, asked: &str) {
        self.set(
            "proposal",
            json!({ "proposal": n, "by": by, "asked": asked }),
        );
    }

    pub(crate) fn set(&mut self, name: &str, value: Value) {
        self.0
            .get_or_insert_default()
            .insert(name.to_owned(), value);
    }

    #[cfg(feature = "enterprise")]
    pub(crate) fn to_json(&self) -> Option<Value> {
        self.0.clone().map(Value::Object)
    }
}

/// What an API key gives, from its spec or its entry in the configuration: only these members,
/// and only as texts, so that nothing else in it reaches the log.
fn key(spec: &Value) -> Value {
    let list = |v: &Value| match v {
        Value::Array(items) => items.iter().map(text).collect(),
        _ => Value::Null,
    };
    json!({
        "agent": text(&spec["agent"]),
        "label": text(&spec["label"]),
        "groups": match list(&spec["groups"]) {
            Value::Null => json!([]),
            groups => groups,
        },
        // `null`: every dataset, and no end.
        "datasets": list(&spec["datasets"]),
        "expires": text(&spec["expires"]),
    })
}

fn text(v: &Value) -> Value {
    v.as_str().map_or(Value::Null, |s| cut(s).into())
}

fn cut(s: &str) -> String {
    s.chars().take(MAX_TEXT).collect()
}

/// A file's SHA-256, and how many statements it has when it is Turtle; `null` without a file.
fn file_state(content: Option<&str>) -> Value {
    let Some(content) = content else {
        return Value::Null;
    };
    let mut out = json!({ "sha256": to_hex(&sha256(content.as_bytes())) });
    let statements = tripletrail::oxigraph::io::RdfParser::from_format(
        tripletrail::oxigraph::io::RdfFormat::Turtle,
    )
    .for_slice(content.as_bytes())
    .collect::<Result<Vec<_>, _>>();
    if let Ok(statements) = statements {
        out["statements"] = statements.len().into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_members_of_a_key_are_kept() {
        let logged = key(&json!({
            "agent": "urn:ann",
            "groups": ["readers", {"password": "s3cret"}],
            "label": {"key": "s3cret"},
            "sha256": "s3cret",
            "password": "s3cret",
        }));
        assert_eq!(
            logged,
            json!({"agent": "urn:ann", "label": null, "groups": ["readers", null],
                   "datasets": null, "expires": null})
        );
    }

    #[test]
    fn a_file_has_its_hash_and_its_statements() {
        let state = file_state(Some("<urn:a> <urn:b> 1, 2 .\n"));
        assert_eq!(state["statements"], 2);
        assert_eq!(state["sha256"].as_str().unwrap().len(), 64);
        // The configuration is JSON: a hash only.
        assert!(file_state(Some("{}")).get("statements").is_none());
        assert_eq!(file_state(None), Value::Null);
    }
}
