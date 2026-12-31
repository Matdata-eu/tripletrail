//! The access admin API (#205), under `/$/access`, for server admins (`tripletrail:admin`):
//!
//! - `GET /$/access`: who may read and write each dataset, from which policy files, the API
//!   keys (without their hashes) and the groups in use;
//! - `GET /$/access/datasets/{name}/graphs`: the dataset's named graphs with their triple
//!   counts and labels (`dct:title`, `rdfs:label`), for the graph access matrix;
//! - `PUT /$/access/datasets/{name}/policies` (a policy as JSON) writes one `sg:Policy` into the
//!   dataset's Turtle policy file, and `DELETE …/policies?id=IRI` removes one. The rest of the
//!   file, comments and other policies included, stays as it was ([`crate::policy_edit`]);
//! - `POST /$/access/keys` creates an API key (shown once; only its hash is stored), with
//!   `warnings` for groups and datasets nothing knows (#2422), and
//!   `DELETE /$/access/keys/{id}` revokes one (not the last admin's, and the caller's own only
//!   with `?confirm=self`, #2103);
//! - `PUT /$/access/anonymous` (`{"anonymous": true}`) turns anonymous access on or off;
//! - `GET /$/access/history` lists the versions of the access files, one per change made
//!   here, `GET /$/access/history/{n}` shows one with the version before it, and
//!   `POST /$/access/history/{n}/restore` puts it back ([`crate::access_history`]);
//! - with `auth.review` (#207, TripleTrail Enterprise), those changes (all but a key that is
//!   not an admin's, and revoking a key) wait for a second admin: `GET /$/access/proposals`
//!   lists them, `POST /$/access/proposals/{n}/approve` makes one and `…/reject` drops it
//!   ([`crate::access_review`]).

use crate::access_change::Changed;
use crate::access_history;
use crate::access_review;
use crate::admin::Registry;
use crate::auth::Caller;
use crate::policy_edit::{self, PolicySpec};
use crate::{HttpError, Params, Reply, State, json_reply, shape_copies};
use serde_json::{Value, json};
use std::sync::Arc;
use tiny_http::{Method, Request};
use tripletrail::geo::sync::RwLockUnpoisoned;
use tripletrail::oxigraph::model::{Graph, NamedNode, Triple};
use tripletrail::oxigraph::sparql::QueryResults;

pub(crate) fn route(
    state: &Arc<State>,
    request: &mut Request,
    rest: &[&str],
    params: &Params,
    caller: Option<&Caller>,
    viewing_as: bool,
    changed: &mut Changed,
) -> Result<Reply, HttpError> {
    let auth = state.auth.as_ref().ok_or_else(|| {
        HttpError(
            404,
            "Access control is not configured: start the server with --auth-config".to_owned(),
        )
    })?;
    if let Some(caller) = caller.filter(|c| !c.is_admin()) {
        return Err(crate::auth::refuse(
            caller,
            "The access pages need the group tripletrail:admin, not limited to datasets",
        ));
    }
    let method = request.method().clone();
    // Checking a shape while it is typed changes nothing.
    let changes = matches!(method, Method::Put | Method::Post | Method::Delete)
        && !matches!(rest, ["datasets", _, "check"]);
    // Viewing as someone else is for looking (#207): a change made, proposed or decided
    // under another agent's name would forge who made it, and let one admin approve alone.
    if changes && viewing_as {
        return Err(HttpError(
            403,
            "Access changes are made as yourself: leave X-TripleTrail-View-As out".to_owned(),
        ));
    }
    if changes {
        // Before the first change, the files as they were found.
        access_history::start(auth)?;
    }
    route_one(state, request, rest, params, auth, caller, changed)
}

/// A change of the access files made through these pages: applied at once, or, with
/// `auth.review` (#207), proposed and applied when a second admin approves it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Change {
    /// A policy (as JSON, see [`PolicySpec`]) written into a dataset's policy file.
    Policy { dataset: String, policy: Value },
    /// A policy removed, by its IRI.
    RemovePolicy { dataset: String, id: String },
    /// A shape of a row rule (enterprise#8) written into a dataset's policy file from its
    /// Turtle, or removed (`turtle` `None`).
    Shape {
        dataset: String,
        id: String,
        turtle: Option<String>,
    },
    /// Anonymous access turned on or off.
    Anonymous(bool),
    /// A version of the access history put back.
    Restore(u64),
    /// An API key (its spec: agent, groups...) created.
    Key(Value),
}

impl Change {
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Change::Policy { dataset, policy } => {
                json!({"kind": "policy", "dataset": dataset, "policy": policy})
            }
            Change::RemovePolicy { dataset, id } => {
                json!({"kind": "removePolicy", "dataset": dataset, "id": id})
            }
            Change::Shape {
                dataset,
                id,
                turtle,
            } => json!({"kind": "shape", "dataset": dataset, "id": id, "turtle": turtle}),
            Change::Anonymous(on) => json!({"kind": "anonymous", "anonymous": on}),
            Change::Restore(v) => json!({"kind": "restore", "version": v}),
            Change::Key(spec) => json!({"kind": "key", "key": spec}),
        }
    }

    pub(crate) fn from_json(v: &Value) -> Option<Change> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        Some(match v.get("kind")?.as_str()? {
            "policy" => Change::Policy {
                dataset: text("dataset")?,
                policy: v.get("policy")?.clone(),
            },
            "removePolicy" => Change::RemovePolicy {
                dataset: text("dataset")?,
                id: text("id")?,
            },
            "shape" => Change::Shape {
                dataset: text("dataset")?,
                id: text("id")?,
                turtle: text("turtle"),
            },
            "anonymous" => Change::Anonymous(v.get("anonymous")?.as_bool()?),
            "restore" => Change::Restore(v.get("version")?.as_u64()?),
            "key" => Change::Key(v.get("key")?.clone()),
            _ => return None,
        })
    }

    /// What the change does, for the history and the proposals.
    pub(crate) fn describe(&self) -> String {
        match self {
            Change::Policy { dataset, policy } => format!(
                "Policy {} of {dataset} written",
                policy["id"].as_str().unwrap_or("?")
            ),
            Change::RemovePolicy { dataset, id } => format!("Policy {id} of {dataset} removed"),
            Change::Shape {
                dataset,
                id,
                turtle: Some(_),
            } => format!("Shape {id} of {dataset} written"),
            Change::Shape { dataset, id, .. } => format!("Shape {id} of {dataset} removed"),
            Change::Anonymous(on) => {
                format!("Anonymous access {}", if *on { "on" } else { "off" })
            }
            Change::Restore(v) => format!("Restored version {v}"),
            Change::Key(spec) => format!(
                "API key for {} created",
                spec["agent"].as_str().unwrap_or("?")
            ),
        }
    }

    /// Whether `auth.review` holds the change for a second admin: every change but a key
    /// that does not make its holder an admin (such a key cannot approve anything).
    fn reviewed(&self) -> bool {
        match self {
            Change::Key(spec) => spec["groups"]
                .as_array()
                .is_some_and(|g| g.iter().any(|g| g.as_str() == Some(crate::auth::ADMIN))),
            _ => true,
        }
    }
}

/// Makes `change`, by `by`. `approved`: the proposal it comes from (its number and who
/// proposed it), which the access history says too.
pub(crate) fn apply(
    state: &Arc<State>,
    auth: &crate::auth::Auth,
    change: &Change,
    by: Option<&str>,
    approved: Option<(u64, Option<&str>)>,
    changed: &mut Changed,
) -> Result<(u16, Value), HttpError> {
    let note = |text: String| match approved {
        None => text,
        Some((n, proposer)) => format!(
            "{text} (proposal {n} by {}, approved)",
            proposer.unwrap_or("anonymous")
        ),
    };
    let record = |text: &str| access_history::record(auth, by, &note(text.to_owned()));
    let history = change.describe();
    let history = history.as_str();
    known_dataset(state, auth, change)?;
    match change {
        Change::Policy { dataset, policy } => {
            let spec = PolicySpec::from_json(policy).map_err(HttpError::bad_request)?;
            auth.edit_policy(dataset, &spec.id.clone(), |text| {
                let after = policy_edit::write(text, &spec)?;
                crate::row_policies::check_change(&state.options, text, &after)?;
                changed.file(text, &after);
                Ok(after)
            })
            .map_err(refused)?;
            record(history)?;
            Ok((200, json!({ "policy": spec.to_json() })))
        }
        Change::RemovePolicy { dataset, id } => {
            auth.edit_policy(dataset, id, |text| {
                let after = policy_edit::remove(text, id)?;
                crate::row_policies::check_change(&state.options, text, &after)?;
                changed.file(text, &after);
                Ok(after)
            })
            .map_err(refused)?;
            record(history)?;
            Ok((204, Value::Null))
        }
        Change::Shape {
            dataset,
            id,
            turtle,
        } => {
            auth.edit_policy(dataset, id, |text| {
                let after = match turtle {
                    Some(turtle) => policy_edit::write_shape(text, id, turtle)?,
                    None => policy_edit::remove_shape(text, id)?,
                };
                crate::row_policies::check_change(&state.options, text, &after)?;
                changed.file(text, &after);
                Ok(after)
            })
            .map_err(refused)?;
            record(history)?;
            Ok(match turtle {
                Some(_) => (200, json!({ "shape": id })),
                None => (204, Value::Null),
            })
        }
        Change::Key(spec) => {
            let (key, id) = auth.create_key(spec)?;
            changed.set("id", id.as_str().into());
            let label = spec["label"].as_str().unwrap_or("");
            record(&format!("API key {id} {label} created").replace("  ", " "))?;
            let mut made = json!({ "id": id, "key": key });
            let known = {
                let registry = state.registry.read_unpoisoned();
                let mut names = datasets(&registry);
                names.extend(registry.opening.keys().cloned());
                names
            };
            let warnings = auth.key_warnings(spec, &known);
            if !warnings.is_empty() {
                made["warnings"] = json!(warnings);
            }
            Ok((201, made))
        }
        Change::Anonymous(on) => {
            auth.set_anonymous(*on)?;
            record(history)?;
            Ok((200, json!({ "anonymous": on })))
        }
        Change::Restore(v) => {
            let files =
                access_history::restore(auth, *v, by, &state.options, &note(history.to_owned()))?;
            changed.files(&files);
            Ok((200, json!({ "restored": v })))
        }
    }
}

/// A change names a dataset that is attached or configured: a typo must not create a
/// policy file (and with it, turn policies on and close every other dataset). Checked when
/// a change is proposed and again when it is made.
fn known_dataset(
    state: &Arc<State>,
    auth: &crate::auth::Auth,
    change: &Change,
) -> Result<(), HttpError> {
    if let Change::Policy { dataset, .. }
    | Change::RemovePolicy { dataset, .. }
    | Change::Shape { dataset, .. } = change
        && !datasets(&state.registry.read_unpoisoned())
            .iter()
            .any(|d| d == dataset)
        && !auth.configures(dataset)
    {
        return Err(HttpError(404, format!("No dataset {dataset}")));
    }
    Ok(())
}

fn body_json(request: &mut Request, max: usize) -> Result<Value, HttpError> {
    let body = crate::read_body(request, Some(max))?;
    serde_json::from_str(&body)
        .map_err(|e| HttpError::bad_request(format!("The body is not JSON: {e}")))
}

fn route_one(
    state: &Arc<State>,
    request: &mut Request,
    rest: &[&str],
    params: &Params,
    auth: &crate::auth::Auth,
    caller: Option<&Caller>,
    changed: &mut Changed,
) -> Result<Reply, HttpError> {
    let method = request.method().clone();
    let by = caller.and_then(|c| c.agent.as_deref());
    let own = crate::auth::own_key_id(caller, &|name| {
        let mut headers = request.headers().iter();
        let found = headers.find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))?;
        Some(found.value.as_str().to_owned())
    });
    let change = match rest {
        [] if matches!(method, Method::Get | Method::Head) => {
            let names = datasets(&state.registry.read_unpoisoned());
            return Ok(json_reply(200, &auth.overview(&names, own.as_deref())));
        }
        ["datasets", name, "graphs"] if matches!(method, Method::Get | Method::Head) => {
            return graphs(state, name);
        }
        ["datasets", name, "explain"] if matches!(method, Method::Get | Method::Head) => {
            let token = crate::request_header(request, EXPLAIN_TOKEN).map(str::to_owned);
            return explain(state, params, auth, name, token.as_deref());
        }
        ["datasets", name, "policies"] if method == Method::Put => {
            let policy = body_json(request, 1 << 20)?;
            // Checked now, so that a proposal holds a policy that can be written.
            PolicySpec::from_json(&policy).map_err(HttpError::bad_request)?;
            Change::Policy {
                dataset: (*name).to_owned(),
                policy,
            }
        }
        ["datasets", name, "policies"] if method == Method::Delete => Change::RemovePolicy {
            dataset: (*name).to_owned(),
            id: params
                .get("id")
                .ok_or_else(|| HttpError::bad_request("id (the policy's IRI) is missing"))?
                .to_owned(),
        },
        ["datasets", name, "shapes"] if matches!(method, Method::Get | Method::Head) => {
            return shapes(state, auth, name, params);
        }
        ["datasets", name, "shapes"] if method == Method::Put => {
            let body = body_json(request, 1 << 20)?;
            let id = body["id"]
                .as_str()
                .ok_or_else(|| HttpError::bad_request("id (the shape's IRI) is missing"))?;
            let turtle = body["turtle"]
                .as_str()
                .ok_or_else(|| HttpError::bad_request("turtle (the shape) is missing"))?;
            // Checked now, so that a proposal holds a shape that can be written.
            policy_edit::write_shape("", id, turtle).map_err(HttpError::bad_request)?;
            Change::Shape {
                dataset: (*name).to_owned(),
                id: id.to_owned(),
                turtle: Some(turtle.to_owned()),
            }
        }
        ["datasets", name, "shapes"] if method == Method::Delete => Change::Shape {
            dataset: (*name).to_owned(),
            id: params
                .get("id")
                .ok_or_else(|| HttpError::bad_request("id (the shape's IRI) is missing"))?
                .to_owned(),
            turtle: None,
        },
        ["datasets", name, "check"] if method == Method::Post => {
            let body = body_json(request, 1 << 20)?;
            return checked_shape(auth, name, &body);
        }
        ["datasets", name, "preview"] if method == Method::Post => {
            let body = body_json(request, 1 << 20)?;
            return preview(state, auth, name, &body);
        }
        ["keys"] if method == Method::Post => Change::Key(body_json(request, 1 << 16)?),
        ["keys", id] if method == Method::Delete => {
            // Revoking takes access away: never held for review.
            let confirmed = params.get("confirm") == Some("self");
            let (id, entry) = auth.revoke_key(id, caller, own.as_deref(), confirmed)?;
            changed.revoked(&id, &entry);
            access_history::record(auth, by, &format!("API key {id} revoked"))?;
            return Ok(Reply::bytes(204, "text/plain", Vec::new()));
        }
        ["anonymous"] if method == Method::Put => {
            let value = body_json(request, 1 << 10)?;
            Change::Anonymous(
                value["anonymous"]
                    .as_bool()
                    .ok_or_else(|| HttpError::bad_request("anonymous must be true or false"))?,
            )
        }
        ["history"] if matches!(method, Method::Get | Method::Head) => {
            return Ok(json_reply(200, &access_history::list(auth)));
        }
        ["history", n] if matches!(method, Method::Get | Method::Head) => {
            return Ok(json_reply(200, &access_history::show(auth, version(n)?)?));
        }
        ["history", n, "restore"] if method == Method::Post => {
            let v = version(n)?;
            // A version that is not there is not proposed.
            access_history::show(auth, v)?;
            Change::Restore(v)
        }
        ["proposals"] if matches!(method, Method::Get | Method::Head) => {
            return Ok(json_reply(200, &access_review::list(auth)));
        }
        ["proposals", n, decision @ ("approve" | "reject")] if method == Method::Post => {
            let n = n
                .parse()
                .map_err(|_| HttpError(404, format!("No proposal {n}")))?;
            let approve = *decision == "approve";
            if approve && auth.review() {
                builtin_refused(by)?;
            }
            return access_review::decide(state, auth, n, approve, by, changed);
        }
        _ => return Err(HttpError(404, "No such access page".to_owned())),
    };
    changed.asked(&change);
    if auth.review() && change.reviewed() {
        builtin_refused(by)?;
        known_dataset(state, auth, &change)?;
        return access_review::propose(auth, &change, by, changed);
    }
    Ok(match apply(state, auth, &change, by, None, changed)? {
        (204, _) => Reply::bytes(204, "text/plain", Vec::new()),
        (status, body) => json_reply(status, &body),
    })
}

/// With review, the built-in `--admin-token` neither proposes nor approves: it is a shared
/// secret without a name, so it cannot stand for one of two people. It can still reject.
fn builtin_refused(by: Option<&str>) -> Result<(), HttpError> {
    if by == Some(crate::auth::ADMIN_AGENT) {
        return Err(HttpError(
            403,
            "With review on, the built-in admin token cannot propose or approve access \
             changes: use a key of a named admin"
                .to_owned(),
        ));
    }
    Ok(())
}

/// A refused policy edit: 403 when row-level policies may not be changed (#818), else 422.
fn refused(e: String) -> HttpError {
    let code = if e.starts_with(crate::row_policies::REFUSED) {
        403
    } else {
        422
    };
    HttpError(code, e)
}

fn version(n: &str) -> Result<u64, HttpError> {
    n.parse()
        .map_err(|_| HttpError(404, format!("No version {n} in the access history")))
}

/// The attached datasets and aliases.
fn datasets(registry: &Registry) -> Vec<String> {
    registry
        .datasets
        .keys()
        .chain(registry.aliases.keys())
        .cloned()
        .collect()
}

/// The header with which the explain page is given a single sign-on token (#198): never a
/// query parameter, which would leave the token in logs.
const EXPLAIN_TOKEN: &str = "X-TripleTrail-Explain-Token";

/// `GET /$/access/datasets/{ds}/explain?agent=&groups=&resource=` (#202): what a caller
/// (`agent` an IRI or `anonymous`, the default; `groups` separated by commas) may do with a
/// dataset, the policies that give it, the row rules in force, and with `resource`, whether
/// that IRI is visible to the caller, which `sg:visibleIf` shapes hide it, which of its
/// properties `sg:hideProperties` hides, and which `sg:editableIf` shapes keep it from being
/// changed. With [`EXPLAIN_TOKEN`], the caller is the bearer of that single sign-on token
/// (#198), and `token.groupClaims` says which claim gave each group.
fn explain(
    state: &Arc<State>,
    params: &Params,
    auth: &crate::auth::Auth,
    name: &str,
    token: Option<&str>,
) -> Result<Reply, HttpError> {
    let entry = state
        .registry
        .read_unpoisoned()
        .resolve(name)
        .ok_or_else(|| HttpError(404, format!("No dataset {name}")))?;
    // Built as "view as" builds it, from an admin, so the parameters are checked the same way.
    let admin = Caller {
        agent: None,
        groups: vec![crate::auth::ADMIN.to_owned()],
        method: crate::auth::Method::Anonymous,
        datasets: None,
    };
    // With a token, the caller is whom a single sign-on token says (#198), and the answer
    // says which claim gave each group.
    #[allow(unused_mut)]
    let mut token_json = serde_json::Value::Null;
    let caller = match token {
        #[cfg(feature = "enterprise")]
        Some(token) => {
            let id = auth.explain_token(token)?;
            token_json = json!({
                "issuer": id.issuer,
                "groupClaims": id.group_claims.iter()
                    .map(|(group, claim)| json!({ "group": group, "claim": claim }))
                    .collect::<Vec<_>>(),
            });
            Caller {
                agent: Some(id.agent),
                groups: id.groups,
                method: crate::auth::Method::Oidc,
                datasets: None,
            }
        }
        #[cfg(not(feature = "enterprise"))]
        Some(_) => {
            return Err(HttpError(
                400,
                format!("{EXPLAIN_TOKEN} (single sign-on) is a TripleTrail Enterprise feature"),
            ));
        }
        None => crate::auth::view_as(admin, &|header| match header {
            crate::auth::VIEW_AS => Some(params.get("agent").unwrap_or("anonymous").to_owned()),
            crate::auth::VIEW_AS_GROUPS => params.get("groups").map(str::to_owned),
            _ => None,
        })?,
    };
    let names = [name, entry.name.as_str()];
    let access = auth.access(&caller, &names);
    let graphs = |g: tripletrail::ReadableGraphs| -> Vec<String> {
        g.default_graph
            .then(|| "default".to_owned())
            .into_iter()
            .chain(g.named.iter().map(|n| n.as_str().to_owned()))
            .collect()
    };
    let rules = auth.row_rules(&caller, &names);
    let mut out = json!({
        "dataset": entry.name,
        "agent": caller.agent,
        "groups": caller.groups,
        "read": access.read,
        "write": access.write,
        "admin": access.admin,
        "readableGraphs": (access.partial).then(|| graphs(auth.readable_graphs(&caller, &names))),
        "writableGraphs": (access.partial_write).then(|| graphs(auth.writable_graphs(&caller, &names))),
        // Appending (#1520): every graph, or those added to without removing.
        "append": access.append,
        "appendableGraphs": (access.partial_append).then(|| graphs(auth.appendable_graphs(&caller, &names))),
        // The configuration's entry that decided: the dataset's own, or a name pattern (#1535).
        "entry": auth.deciding_entry(&names),
        "policies": auth.applying_policies(&caller, &names),
        "rowRules": rules.as_ref().map(|(_, r)| r.iter().map(rule_json).collect::<Vec<_>>()).unwrap_or_default(),
    });
    if !token_json.is_null() {
        out["token"] = token_json;
    }
    let may_read = access.read || access.partial;
    let readable = access
        .partial
        .then(|| auth.readable_graphs(&caller, &names));
    let row_rules = rules
        .as_ref()
        .map(|(shapes, rules)| row_rules_for(shapes, rules, &caller, readable.as_ref()));
    // Each triple pattern of a query, with how many matches it has and how many the caller
    // sees.
    if let Some(query) = params.get("query") {
        let count = |pattern: &str, options: Option<tripletrail::QueryOptions>| {
            let text = format!("SELECT (COUNT(*) AS ?n) WHERE {{ {pattern} }}");
            let results = match options {
                Some(options) => entry.engine.query_with_options(&text, options),
                None => entry.engine.query(&text),
            }
            .map_err(|e| HttpError(500, e.to_string()))?;
            let QueryResults::Solutions(mut rows) = results else {
                return Ok(0);
            };
            Ok::<u64, HttpError>(
                rows.next()
                    .transpose()
                    .map_err(|e| HttpError(500, e.to_string()))?
                    .and_then(|r| match r.get("n") {
                        Some(tripletrail::oxigraph::model::Term::Literal(l)) => {
                            l.value().parse().ok()
                        }
                        _ => None,
                    })
                    .unwrap_or(0),
            )
        };
        let mut patterns = Vec::new();
        for pattern in tripletrail::Engine::query_patterns(query)? {
            let all = count(&pattern, None)?;
            let visible = if may_read {
                count(
                    &pattern,
                    Some(tripletrail::QueryOptions {
                        readable: readable.clone(),
                        row_rules: row_rules.clone(),
                        ..Default::default()
                    }),
                )?
            } else {
                0
            };
            patterns.push(json!({
                "pattern": pattern,
                "matches": all,
                "visible": visible,
                "restricted": visible < all,
            }));
        }
        out["query"] = json!(patterns);
    }
    if let Some(resource) = params.get("resource") {
        let iri = tripletrail::oxigraph::model::NamedNode::new(resource)
            .map_err(|e| HttpError::bad_request(format!("resource is not an IRI: {e}")))?;
        let explained = match (&row_rules, may_read) {
            (Some(row_rules), true) => entry.engine.explain_resource(row_rules, iri.as_ref())?,
            _ => tripletrail::ResourceExplained::default(),
        };
        let terms = |t: &[tripletrail::oxigraph::model::Term]| -> Vec<String> {
            t.iter().map(ToString::to_string).collect()
        };
        // Whether the resource is the subject of any quad, and of one in a graph the caller
        // may read: "visible" is about the rules, and says nothing of either.
        let mut exists = false;
        let mut readable_quads = false;
        for quad in
            entry
                .engine
                .store()
                .quads_for_pattern(Some(iri.as_ref().into()), None, None, None)
        {
            let quad = quad.map_err(|e| HttpError(500, e.to_string()))?;
            exists = true;
            if access.read
                || readable
                    .as_ref()
                    .is_some_and(|r| r.contains(quad.graph_name.as_ref()))
            {
                readable_quads = true;
                break;
            }
        }
        out["resource"] = json!({
            "iri": iri.as_str(),
            "exists": exists,
            "readable": may_read && readable_quads,
            "visible": may_read && explained.hidden_by.is_empty(),
            "hiddenBy": terms(&explained.hidden_by),
            "hiddenProperties": explained.hidden_properties.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
            // In the graphs the caller may write, when only some.
            "editable": (access.write || access.partial_write) && explained.hidden_by.is_empty() && explained.not_editable_by.is_empty(),
            "notEditableBy": terms(&explained.not_editable_by),
        });
    }
    Ok(json_reply(200, &out))
}

/// A row rule as the explain and preview answers give it.
fn rule_json(r: &tripletrail::RowRule) -> Value {
    match r {
        tripletrail::RowRule::VisibleIf { shape, references } => {
            json!({ "rule": "sg:visibleIf", "shape": shape.to_string(), "hideReferences": references })
        }
        tripletrail::RowRule::HideProperties { shape } => {
            json!({ "rule": "sg:hideProperties", "shape": shape.to_string() })
        }
        tripletrail::RowRule::EditableIf { shape } => {
            json!({ "rule": "sg:editableIf", "shape": shape.to_string() })
        }
    }
}

/// The row rules `rules` (with their `shapes`) for `caller`, judged over the graphs it may
/// read when only some.
fn row_rules_for(
    shapes: &Arc<tripletrail::RowShapes>,
    rules: &[tripletrail::RowRule],
    caller: &Caller,
    readable: Option<&tripletrail::ReadableGraphs>,
) -> tripletrail::RowRules {
    tripletrail::RowRules {
        shapes: Arc::clone(shapes),
        rules: rules.to_vec(),
        agent: caller.agent.clone(),
        graphs: readable.map(|r| {
            r.default_graph
                .then_some(tripletrail::oxigraph::model::GraphName::DefaultGraph)
                .into_iter()
                .chain(
                    r.named
                        .iter()
                        .cloned()
                        .map(tripletrail::oxigraph::model::GraphName::NamedNode),
                )
                .collect()
        }),
    }
}

/// The caller an admin asks about: `agent` (an IRI, or `anonymous`, the default) with
/// `groups` (separated by commas), checked as "view as" checks them.
fn asked_caller(agent: Option<&str>, groups: Option<&str>) -> Result<Caller, HttpError> {
    let admin = Caller {
        agent: None,
        groups: vec![crate::auth::ADMIN.to_owned()],
        method: crate::auth::Method::Anonymous,
        datasets: None,
    };
    crate::auth::view_as(admin, &|header| match header {
        crate::auth::VIEW_AS => Some(agent.unwrap_or("anonymous").to_owned()),
        crate::auth::VIEW_AS_GROUPS => groups.map(str::to_owned),
        _ => None,
    })
}

/// The rows of a SELECT query, each a list of its values as text (IRIs without brackets).
fn select_rows(
    engine: &tripletrail::Engine,
    query: &str,
    options: Option<tripletrail::QueryOptions>,
) -> Result<Vec<Vec<Option<String>>>, HttpError> {
    let results = match options {
        Some(options) => engine.query_with_options(query, options),
        None => engine.query(query),
    }?;
    let QueryResults::Solutions(solutions) = results else {
        return Ok(Vec::new());
    };
    let variables: Vec<_> = solutions.variables().to_vec();
    solutions
        .map(|row| {
            let row = row.map_err(|e| match e.to_string() {
                m if m.contains("cancelled") => HttpError(503, crate::TIMED_OUT.to_owned()),
                m => HttpError(500, m),
            })?;
            Ok(variables
                .iter()
                .map(|v| {
                    row.get(v).map(|t| match t {
                        tripletrail::oxigraph::model::Term::Literal(l) => l.value().to_owned(),
                        tripletrail::oxigraph::model::Term::NamedNode(n) => n.as_str().to_owned(),
                        other => other.to_string(),
                    })
                })
                .collect())
        })
        .collect()
}

/// How many classes the shapes and preview answers list.
const CLASSES: usize = 200;
/// How many values of a property the shapes answer suggests.
const VALUES: usize = 50;
/// How many instances of a class the preview judges one by one for its examples.
const SAMPLED: usize = 100;
/// How many classes the preview gives examples for.
const EXAMPLE_CLASSES: usize = 20;

/// The classes of the data with their instances, most first.
fn classes(
    engine: &tripletrail::Engine,
    options: Option<tripletrail::QueryOptions>,
) -> Result<Vec<(String, u64)>, HttpError> {
    let rows = select_rows(
        engine,
        &format!(
            "SELECT ?c (COUNT(DISTINCT ?s) AS ?n) WHERE {{ ?s a ?c FILTER(isIRI(?c)) }} \
             GROUP BY ?c ORDER BY DESC(?n) ?c LIMIT {CLASSES}"
        ),
        options,
    )?;
    Ok(rows
        .into_iter()
        .filter_map(|r| Some((r[0].clone()?, r[1].as_deref()?.parse().ok()?)))
        .collect())
}

/// The dataset's own shapes for the page to offer (enterprise#330): each with its name, its
/// classes and why a rule cannot have it, by the kind of rule.
fn offered_shapes(graph: &Graph, named: &[NamedNode]) -> Value {
    let id = NamedNode::new_unchecked("urn:tripletrail:copy");
    named
        .iter()
        .map(|source| {
            let (classes, refused) = match shape_copies::copy(graph, source, &id) {
                Ok(copy) => (
                    shape_copies::classes(&id, &copy),
                    // The reasons name the shape: its own name says more than the copy's.
                    shape_copies::refused(&id, &copy)
                        .into_iter()
                        .map(|(rule, why)| {
                            let why = why.as_str().unwrap_or_default();
                            (rule, why.replace(id.as_str(), source.as_str()).into())
                        })
                        .collect(),
                ),
                Err(why) => (
                    shape_copies::targets(graph, source),
                    policy_edit::ROW_KINDS
                        .iter()
                        .map(|rule| ((*rule).to_owned(), Value::from(why.as_str())))
                        .collect::<serde_json::Map<_, _>>(),
                ),
            };
            json!({
                "shape": source.as_str(),
                "label": shape_copies::label(graph, source),
                "classes": classes,
                "refused": refused,
            })
        })
        .collect()
}

/// What became of the source of a copy (enterprise#330): `state` is `same`, `changed` (with
/// both versions as Turtle, `was` and `turtle`, and `refused` when the new one cannot be a
/// rule's shape), `gone`, or `unknown` when the dataset's shapes cannot be read.
fn copy_of(
    id: &NamedNode,
    triples: &[Triple],
    source: &NamedNode,
    written: Result<&(Graph, Vec<NamedNode>), &HttpError>,
) -> Value {
    let mut out = json!({ "shape": source.as_str(), "state": "unknown" });
    let (graph, named) = match written {
        Ok(written) => written,
        Err(e) => {
            out["error"] = json!(e.1);
            return out;
        }
    };
    if !named.contains(source) {
        out["state"] = json!("gone");
        return out;
    }
    let now = shape_copies::copy(graph, source, id)
        .and_then(|copy| Ok((shape_copies::turtle(id, &copy)?, copy)));
    match (shape_copies::turtle(id, triples), now) {
        (Ok(was), Ok((turtle, _))) if was == turtle => out["state"] = json!("same"),
        (was, now) => {
            out["state"] = json!("changed");
            out["was"] = json!(was.ok());
            match now {
                Ok((turtle, copy)) => {
                    out["turtle"] = json!(turtle);
                    out["withoutValue"] = json!(shape_copies::passes_without(id, &copy));
                    out["refused"] = shape_copies::refused(id, &copy).into();
                }
                Err(why) => {
                    out["refused"] = policy_edit::ROW_KINDS
                        .iter()
                        .map(|rule| ((*rule).to_owned(), Value::from(why.as_str())))
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                }
            }
        }
    }
    out
}

/// `…/shapes?copy=IRI&id=IRI` (enterprise#330): the dataset's shape `copy` as the policy shape
/// `id`, to preview and save as any other.
fn copied_shape(
    state: &State,
    entry: &crate::admin::Entry,
    source: &str,
    id: Option<&str>,
) -> Result<Reply, HttpError> {
    let iri = |name: &str, value: &str| {
        NamedNode::new(value)
            .map_err(|e| HttpError::bad_request(format!("{name} is not an IRI: {e}")))
    };
    let id = iri(
        "id",
        id.ok_or_else(|| HttpError::bad_request("id (the new shape's IRI) is missing"))?,
    )?;
    let source = iri("copy", source)?;
    let (graph, named) = crate::shapes::written(state, entry)?.unwrap_or_default();
    if !named.contains(&source) {
        return Err(HttpError(
            404,
            format!("No shape {source} in the dataset's own shapes"),
        ));
    }
    let refused = |e: String| HttpError(422, format!("{source}: {e}"));
    let copy = shape_copies::copy(&graph, &source, &id).map_err(refused)?;
    Ok(json_reply(
        200,
        &json!({
            "id": id.as_str(),
            "copyOf": source.as_str(),
            "turtle": shape_copies::turtle(&id, &copy).map_err(refused)?,
            "withoutValue": shape_copies::passes_without(&id, &copy),
        }),
    ))
}

/// `GET /$/access/datasets/{ds}/shapes[?class=[&property=]]` (enterprise#8): the node shapes of the
/// dataset's policy files, each as Turtle with the policies whose row rules use it, and the
/// classes of the data with their instances, for the row rule builder. With `class`, also
/// the properties of that class's instances, most used first, and with `property` that
/// property's values on them (enterprise#329). Without `class`, also the dataset's own shapes and
/// what became of the sources of those copied before; with `copy`, such a copy alone
/// (enterprise#330).
fn shapes(
    state: &Arc<State>,
    auth: &crate::auth::Auth,
    name: &str,
    params: &Params,
) -> Result<Reply, HttpError> {
    let entry = state
        .registry
        .read_unpoisoned()
        .resolve(name)
        .ok_or_else(|| HttpError(404, format!("No dataset {name}")))?;
    if let Some(source) = params.get("copy") {
        return copied_shape(state, &entry, source, params.get("id"));
    }
    // Under the dataset's query timeout, as every query is: the class counts and examples
    // scan the data.
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    let (engine, _deadline) = crate::with_deadline(&entry.engine, timeout);
    let (texts, _) = auth.policy_texts(name, "").map_err(|e| HttpError(409, e))?;
    let policies = crate::policy::read_texts(&texts).map_err(|e| HttpError(422, e))?;
    // The dataset's own shapes, for the list and the copies: not for the answers about a class.
    let listed = params.get("class").is_none();
    let written = match listed {
        true => crate::shapes::written(state, &entry).map(|w| w.unwrap_or_default()),
        false => Ok(Default::default()),
    };
    let mut shapes = Vec::new();
    for (format, text) in &texts {
        if *format != tripletrail::oxigraph::io::RdfFormat::Turtle {
            continue;
        }
        for shape in policy_edit::shapes(text).map_err(|e| HttpError(422, e))? {
            let policy_edit::Shape {
                id,
                turtle,
                form,
                triples,
            } = shape;
            let used: Vec<Value> = policies
                .iter()
                .filter_map(|p| p.spec())
                .flat_map(|p| {
                    let id = id.clone();
                    p.rows
                        .unwrap_or_default()
                        .into_iter()
                        .filter(move |r| r.shape == id)
                        .map(move |r| json!({ "policy": p.id, "rule": format!("sg:{}", r.rule) }))
                })
                .collect();
            // `form`: the builder's fields for it (enterprise#119), or null when the
            // builder could not write it back as it is.
            let mut shape = json!({ "id": id, "turtle": turtle, "form": form, "usedBy": used });
            if let (true, Ok(iri)) = (listed, NamedNode::new(&id)) {
                shape["label"] = json!(shape_copies::label(&triples.iter().collect(), &iri));
                shape["classes"] = json!(shape_copies::classes(&iri, &triples));
                if let Some(source) = shape_copies::source(&iri, &triples) {
                    shape["copyOf"] = copy_of(&iri, &triples, &source, written.as_ref());
                }
            }
            shapes.push(shape);
        }
    }
    let mut out = json!({
        "dataset": name,
        "shapes": shapes,
        // The policy terms only TripleTrail enforces, for the page to mark (enterprise#120).
        "nativeTerms": crate::native_terms::all(),
        "classes": classes(&engine, None)?
            .into_iter()
            .map(|(c, n)| json!({ "class": c, "instances": n }))
            .collect::<Vec<_>>(),
    });
    if listed {
        match &written {
            Ok((graph, named)) => out["datasetShapes"] = offered_shapes(graph, named),
            // A set that cannot be read must not close this page.
            Err(e) => out["datasetShapesError"] = json!(e.1),
        }
    }
    if let Some(class) = params.get("class") {
        let class = tripletrail::oxigraph::model::NamedNode::new(class)
            .map_err(|e| HttpError::bad_request(format!("class is not an IRI: {e}")))?;
        let rows = select_rows(
            &engine,
            &format!(
                "SELECT ?p (COUNT(*) AS ?n) (SAMPLE(?o) AS ?example) (SAMPLE(?k) AS ?kind) \
                 (IF(COUNT(DISTINCT ?dt) = 1, SAMPLE(?dt), \"\") AS ?datatype) WHERE {{ \
                 ?s a {class} ; ?p ?o \
                 BIND(IF(isIRI(?o), \"iri\", IF(isLiteral(?o), \"literal\", \"blank\")) AS ?k) \
                 BIND(DATATYPE(?o) AS ?dt) }} \
                 GROUP BY ?p ORDER BY DESC(?n) ?p LIMIT {CLASSES}"
            ),
            None,
        )?;
        out["properties"] = rows
            .into_iter()
            .filter_map(|r| {
                Some(json!({
                    "path": r[0].clone()?,
                    "uses": r[1].as_deref()?.parse::<u64>().ok()?,
                    "example": r[2],
                    "kind": r[3],
                    // The datatype of its literals when they all have the same one (#901):
                    // the builder writes a code kept as text ("25") as text, not a number.
                    "datatype": r[4].clone().filter(|d| !d.is_empty()),
                }))
            })
            .collect();
        if let Some(property) = params.get("property") {
            let property = tripletrail::oxigraph::model::NamedNode::new(property)
                .map_err(|e| HttpError::bad_request(format!("property is not an IRI: {e}")))?;
            // Text with a language is left out: a rule's text has none and would not match it.
            let rows = select_rows(
                &engine,
                &format!(
                    "SELECT ?v (COUNT(DISTINCT ?s) AS ?n) WHERE {{ ?s a {class} ; {property} ?v \
                     FILTER(isIRI(?v) || (isLiteral(?v) && LANG(?v) = \"\")) }} \
                     GROUP BY ?v ORDER BY DESC(?n) ?v LIMIT {VALUES}"
                ),
                None,
            )?;
            out["values"] = rows
                .into_iter()
                .filter_map(|r| {
                    Some(json!({ "value": r[0].clone()?, "uses": r[1].as_deref()?.parse::<u64>().ok()? }))
                })
                .collect();
        }
    }
    Ok(json_reply(200, &out))
}

/// `POST /$/access/datasets/{ds}/check` (enterprise#332): what saving a row rule's shape would
/// refuse, with the lines it is on, while it is typed. The body has the shape's `id`, its
/// `turtle` and the `kind` of the rule ("visibleIf", "editableIf" or "hideProperties"), and may
/// have the `policy` the rule is of, whose file the shape goes into. Nothing is written.
fn checked_shape(auth: &crate::auth::Auth, name: &str, body: &Value) -> Result<Reply, HttpError> {
    let text = |key: &str| {
        body[key]
            .as_str()
            .ok_or_else(|| HttpError::bad_request(format!("{key} is missing")))
    };
    let policy = body["policy"].as_str().unwrap_or_default();
    let (texts, chosen) = auth
        .policy_texts(name, policy)
        .map_err(|e| HttpError(409, e))?;
    let answer = crate::shape_check::check(
        &texts[chosen].1,
        text("id")?,
        text("turtle")?,
        text("kind")?,
    );
    Ok(json_reply(200, &answer.map_err(HttpError::bad_request)?))
}

/// `POST /$/access/datasets/{ds}/preview` (enterprise#8): what a policy change would hide
/// from a caller, next to the policies in force, before it is saved. The body has the
/// caller (`agent`, `groups` as in explain), and the change: `shapes` (`[{id, turtle}]`,
/// written first) and `policy` (as `PUT …/policies` takes it), applied to the policy file
/// in memory. The answer has, per class, its instances and how many the caller sees now and
/// would see after, and for the first classes examples of hidden and visible instances
/// after, judged one by one, with whether the caller could change them. Row rules only: the
/// graphs the caller may read stay those in force.
fn preview(
    state: &Arc<State>,
    auth: &crate::auth::Auth,
    name: &str,
    body: &Value,
) -> Result<Reply, HttpError> {
    let entry = state
        .registry
        .read_unpoisoned()
        .resolve(name)
        .ok_or_else(|| HttpError(404, format!("No dataset {name}")))?;
    // Under the dataset's query timeout, as every query is: the class counts and examples
    // scan the data.
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    let (engine, _deadline) = crate::with_deadline(&entry.engine, timeout);
    let until = timeout.map(|t| std::time::Instant::now() + t);
    let groups = match &body["groups"] {
        Value::Array(a) => Some(
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(","),
        ),
        Value::String(g) => Some(g.clone()),
        _ => None,
    };
    let caller = asked_caller(body["agent"].as_str(), groups.as_deref())?;
    // The policy file as the change would leave it.
    let spec = match &body["policy"] {
        Value::Null => None,
        policy => Some(PolicySpec::from_json(policy).map_err(HttpError::bad_request)?),
    };
    let (mut texts, chosen) = auth
        .policy_texts(name, spec.as_ref().map_or("", |s| s.id.as_str()))
        .map_err(|e| HttpError(409, e))?;
    let text = &mut texts[chosen].1;
    for shape in body["shapes"].as_array().into_iter().flatten() {
        let id = shape["id"]
            .as_str()
            .ok_or_else(|| HttpError::bad_request("shapes: id (the shape's IRI) is missing"))?;
        let turtle = shape["turtle"]
            .as_str()
            .ok_or_else(|| HttpError::bad_request("shapes: turtle (the shape) is missing"))?;
        *text = policy_edit::write_shape(text, id, turtle).map_err(|e| HttpError(422, e))?;
    }
    if let Some(spec) = &spec {
        *text = policy_edit::write(text, spec).map_err(|e| HttpError(422, e))?;
    }
    let candidate = crate::policy::read_texts(&texts).map_err(|e| HttpError(422, e))?;
    let names = [name, entry.name.as_str()];
    let access = auth.access(&caller, &names);
    let may_read = access.read || access.partial;
    let may_write = access.write || access.partial_write;
    let readable = access
        .partial
        .then(|| auth.readable_graphs(&caller, &names));
    let now = auth
        .row_rules(&caller, &names)
        .map(|(shapes, rules)| row_rules_for(&shapes, &rules, &caller, readable.as_ref()));
    let after = if access.admin {
        None
    } else {
        let mut shapes = None;
        let mut rules: Vec<tripletrail::RowRule> = Vec::new();
        for p in &candidate {
            if p.rows.is_empty() || !p.applies_to(caller.agent.as_deref(), &caller.groups) {
                continue;
            }
            shapes = shapes.or_else(|| p.shapes.clone());
            for r in &p.rows {
                if !rules.contains(r) {
                    rules.push(r.clone());
                }
            }
        }
        shapes.map(|s| row_rules_for(&s, &rules, &caller, readable.as_ref()))
    };
    let under = |rules: &Option<tripletrail::RowRules>| -> Result<std::collections::HashMap<String, u64>, HttpError> {
        if !may_read {
            return Ok(Default::default());
        }
        Ok(classes(
            &engine,
            Some(tripletrail::QueryOptions {
                readable: readable.clone(),
                row_rules: rules.clone(),
                ..Default::default()
            }),
        )?
        .into_iter()
        .collect())
    };
    let all = classes(&engine, None)?;
    let visible_now = under(&now)?;
    let visible_after = under(&after)?;
    let mut rows = Vec::new();
    for (i, (class, instances)) in all.iter().enumerate() {
        let mut row = json!({
            "class": class,
            "instances": instances,
            "visibleNow": visible_now.get(class).copied().unwrap_or(0),
            "visibleAfter": visible_after.get(class).copied().unwrap_or(0),
        });
        if i < EXAMPLE_CLASSES {
            let iri = tripletrail::oxigraph::model::NamedNode::new_unchecked(class.as_str());
            let sample = select_rows(
                &engine,
                &format!(
                    "SELECT DISTINCT ?s WHERE {{ ?s a {iri} FILTER(isIRI(?s)) }} LIMIT {SAMPLED}"
                ),
                None,
            )?;
            let (mut hidden, mut visible, mut editable, mut judged) =
                (Vec::new(), Vec::new(), 0, 0);
            for s in sample.into_iter().filter_map(|r| r[0].clone()) {
                let Ok(node) = tripletrail::oxigraph::model::NamedNode::new(s.as_str()) else {
                    continue;
                };
                if until.is_some_and(|u| std::time::Instant::now() >= u) {
                    return Err(HttpError(503, crate::TIMED_OUT.to_owned()));
                }
                judged += 1;
                let explained = match (&after, may_read) {
                    (Some(rules), true) => engine.explain_resource(rules, node.as_ref())?,
                    _ => tripletrail::ResourceExplained::default(),
                };
                let seen = may_read && explained.hidden_by.is_empty();
                if seen && may_write && explained.not_editable_by.is_empty() {
                    editable += 1;
                }
                let list = if seen { &mut visible } else { &mut hidden };
                if list.len() < 3 {
                    list.push(s);
                }
            }
            row["sampled"] = json!(judged);
            row["sampledEditable"] = json!(editable);
            row["hidden"] = json!(hidden);
            row["visible"] = json!(visible);
        }
        rows.push(row);
    }
    Ok(json_reply(
        200,
        &json!({
            "dataset": entry.name,
            "agent": caller.agent,
            "groups": caller.groups,
            "read": may_read,
            "write": may_write,
            "admin": access.admin,
            "rowRulesNow": now.as_ref().map(|r| r.rules.iter().map(rule_json).collect::<Vec<_>>()).unwrap_or_default(),
            "rowRulesAfter": after.as_ref().map(|r| r.rules.iter().map(rule_json).collect::<Vec<_>>()).unwrap_or_default(),
            "classes": rows,
        }),
    ))
}

/// The named graphs of a dataset with their triple counts and labels.
fn graphs(state: &Arc<State>, name: &str) -> Result<Reply, HttpError> {
    let entry = state
        .registry
        .read_unpoisoned()
        .resolve(name)
        .ok_or_else(|| HttpError(404, format!("No dataset {name}")))?;
    let rows = |query: &str| -> Result<Vec<Vec<Option<String>>>, HttpError> {
        let QueryResults::Solutions(solutions) = entry
            .engine
            .query(query)
            .map_err(|e| HttpError(500, e.to_string()))?
        else {
            return Ok(Vec::new());
        };
        let variables: Vec<_> = solutions.variables().to_vec();
        solutions
            .map(|row| {
                let row = row.map_err(|e| HttpError(500, e.to_string()))?;
                Ok(variables
                    .iter()
                    .map(|v| {
                        row.get(v).map(|t| match t {
                            tripletrail::oxigraph::model::Term::Literal(l) => l.value().to_owned(),
                            tripletrail::oxigraph::model::Term::NamedNode(n) => {
                                n.as_str().to_owned()
                            }
                            other => other.to_string(),
                        })
                    })
                    .collect())
            })
            .collect()
    };
    let counts = rows("SELECT ?g (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g")?;
    let labels = rows(
        "SELECT ?g (SAMPLE(?l) AS ?label) { GRAPH ?any { ?g <http://purl.org/dc/terms/title>|<http://www.w3.org/2000/01/rdf-schema#label> ?l } } GROUP BY ?g",
    )?;
    let label = |g: &str| {
        labels
            .iter()
            .find(|r| r[0].as_deref() == Some(g))
            .and_then(|r| r[1].clone())
    };
    let mut graphs: Vec<Value> = counts
        .iter()
        .filter_map(|r| {
            let g = r[0].as_deref()?;
            Some(json!({
                "graph": g,
                "triples": r[1].as_deref().and_then(|n| n.parse::<u64>().ok()),
                "label": label(g),
            }))
        })
        .collect();
    graphs.sort_by(|a, b| a["graph"].as_str().cmp(&b["graph"].as_str()));
    Ok(json_reply(
        200,
        &json!({ "dataset": name, "defaultGraph": crate::policy::DEFAULT_GRAPH, "graphs": graphs }),
    ))
}
