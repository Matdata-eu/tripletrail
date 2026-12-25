//! What the OpenAPI definitions of the REST API and OGC API Features say of credentials (#1734):
//! the security schemes, which operations need them under the server's settings, and the `401`.
//! A server that asks nobody for credentials says nothing.

use crate::State;
use serde_json::{Value, json};

/// Whether an operation takes credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Need {
    /// The server does not look at them.
    None,
    /// Open to anyone; a key may give more, and one the server does not know is a `401`.
    Optional,
    Required,
}

/// What a dataset's reads and writes ask for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Security {
    reads: Need,
    writes: Need,
    /// Users sign in with passwords too.
    basic: bool,
}

impl Security {
    /// Of the dataset with these names (the one asked for and its own).
    pub(crate) fn of(state: &State, names: &[&str]) -> Self {
        let Some(auth) = &state.auth else {
            return Self {
                reads: Need::None,
                writes: if state.options.update_token.is_some() {
                    Need::Required
                } else {
                    Need::None
                },
                basic: false,
            };
        };
        let open = auth.anonymous_access(names);
        let need = |open: bool| if open { Need::Optional } else { Need::Required };
        Self {
            reads: need(open.read || open.partial),
            writes: need(open.write || open.limited_write()),
            basic: auth.has_users(),
        }
    }

    /// Adds the schemes, each operation's `security` and its `401` to an OpenAPI definition;
    /// `problem` is the schema of an error.
    pub(crate) fn describe(self, definition: &mut Value, problem: &Value) {
        if self.reads == Need::None && self.writes == Need::None {
            return;
        }
        let mut schemes = json!({ "bearerAuth": {
            "type": "http",
            "scheme": "bearer",
            "description": "A token or API key of the server",
        } });
        if self.basic {
            schemes["basicAuth"] = json!({ "type": "http", "scheme": "basic" });
        }
        definition["components"]["securitySchemes"] = schemes;
        let refused = json!({
            "description": "Credentials are missing, or the server does not know them",
            "content": { "application/problem+json": { "schema": problem } },
        });
        let operations = definition["paths"]
            .as_object_mut()
            .into_iter()
            .flat_map(|paths| paths.values_mut())
            .filter_map(Value::as_object_mut)
            .flatten();
        for (method, operation) in operations {
            let need = if method == "get" {
                self.reads
            } else {
                self.writes
            };
            if need == Need::None {
                continue;
            }
            let mut any = vec![json!({ "bearerAuth": [] })];
            if self.basic {
                any.push(json!({ "basicAuth": [] }));
            }
            if need == Need::Optional {
                any.push(json!({}));
            }
            operation["security"] = any.into();
            operation["responses"]["401"] = refused.clone();
        }
    }
}
