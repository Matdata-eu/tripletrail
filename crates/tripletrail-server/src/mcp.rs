//! `POST /{ds}/mcp` (#153): a Model Context Protocol endpoint, so that AI agents can query,
//! describe and search a dataset. Streamable HTTP without a stream: each JSON-RPC request
//! posted gets one JSON answer. Off unless `serve --mcp`.
//!
//! Every tool reads the dataset as the caller's own SPARQL queries do: with its graph grants
//! and row rules (the request has passed `check_access` like a query), its time budget, and at
//! most its `max-rows` (and [`MAX_ROWS`]) rows, since agents send many unplanned queries.

use crate::admin::Entry;
use crate::{Context, HttpError, Reply, State, View, may_list, with_deadline};
use serde_json::{Value, json};
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::geo::sync::RwLockUnpoisoned;
use tripletrail::oxigraph::io::{RdfFormat, RdfSerializer};
use tripletrail::oxigraph::model::vocab::rdf;
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedOrBlankNodeRef, Term, TermRef};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::oxigraph::sparql::results::{QueryResultsFormat, QueryResultsSerializer};

/// The protocol versions this endpoint speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// The most rows a tool answers, below the server's own `--max-rows`.
pub(crate) const MAX_ROWS: usize = 1000;

const SH: &str = "http://www.w3.org/ns/shacl#";
const PROPERTY: &str = "http://www.w3.org/ns/shacl#property";

/// What a tool call reads: the dataset, as the caller sees it.
pub(crate) struct Call<'a> {
    pub(crate) state: &'a State,
    pub(crate) context: &'a Context,
    pub(crate) entry: &'a Entry,
    /// The dataset's name as the caller asked for it: an alias, or [`Entry::name`].
    pub(crate) asked: &'a str,
    pub(crate) engine: &'a Engine,
    /// The server's origin (`https://host`), for the endpoints of other datasets.
    pub(crate) origin: String,
    /// The last query a tool ran: recorded as the request's query, in the slow-query log, the
    /// request log, the audit record and traces, as a query to `/{ds}/sparql` is.
    pub(crate) ran: std::cell::RefCell<Option<String>>,
}

/// Answers one JSON-RPC message posted to the endpoint.
pub(crate) fn answer(call: &Call<'_>, body: &[u8]) -> Result<Reply, HttpError> {
    let message: Value = match serde_json::from_slice(body) {
        Ok(m) => m,
        Err(e) => return Ok(rpc_error(Value::Null, -32700, &format!("Parse error: {e}"))),
    };
    if message.is_array() {
        return Ok(rpc_error(
            Value::Null,
            -32600,
            "Batches are not supported: post one message at a time",
        ));
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // A response or something else from the client: nothing to answer.
        return Ok(Reply::empty(202));
    };
    let Some(id) = message.get("id").cloned() else {
        // A notification (`notifications/initialized`...): accepted, never answered.
        return Ok(Reply::empty(202));
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(initialize(call, &params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => tool_call(call, &params),
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Ok(match result {
        Ok(result) => rpc(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
        Err((code, text)) => rpc_error(id, code, &text),
    })
}

fn rpc(value: Value) -> Reply {
    Reply::bytes(200, "application/json", value.to_string().into_bytes())
}

fn rpc_error(id: Value, code: i64, message: &str) -> Reply {
    rpc(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    }))
}

fn initialize(call: &Call<'_>, params: &Value) -> Value {
    // The client's version when this endpoint speaks it, else the newest.
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = VERSIONS
        .iter()
        .find(|v| Some(**v) == asked)
        .unwrap_or(&VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        // The protocol asks for a version, also with `--hide-version`.
        "serverInfo": {
            "name": "TripleTrail",
            "version": if call.context.hides_version { "hidden" } else { env!("CARGO_PKG_VERSION") },
        },
        "instructions": format!(
            "The RDF dataset {name}, read with SPARQL. To find your way in it: \
             1. dataset_summary: what it holds (counts, classes, properties, vocabularies, \
             licence). 2. list_shapes, then shape: what its resources look like, when it has \
             SHACL shapes. 3. example_queries: queries that work on it, to start from. \
             4. sparql_query: your own query, with the prefixes and properties found above. \
             search finds resources by their labels and describe shows one resource. \
             An answer holds at most {MAX_ROWS} rows; a larger SELECT answer ends with a \
             handle that result_rows reads the next rows with.",
            name = call.entry.name
        ),
    })
}

fn tools() -> Value {
    let object = |properties: Value, required: &[&str]| json!({ "type": "object", "properties": properties, "required": required });
    json!([
        {
            "name": "sparql_query",
            "description": "Runs a read-only SPARQL 1.1 query (SELECT, ASK, CONSTRUCT or \
                DESCRIBE) on the dataset. SELECT and ASK answer SPARQL JSON results, \
                CONSTRUCT and DESCRIBE Turtle. At most max_rows rows.",
            "inputSchema": object(json!({
                "query": { "type": "string", "description": "The SPARQL query" },
                "max_rows": {
                    "type": "integer", "minimum": 1, "maximum": MAX_ROWS,
                    "description": format!("The most rows to answer ({MAX_ROWS} by default)"),
                },
            }), &["query"]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "describe",
            "description": "The triples about one resource (SPARQL DESCRIBE), as Turtle.",
            "inputSchema": object(json!({
                "iri": { "type": "string", "description": "The resource's IRI" },
            }), &["iri"]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "search",
            "description": "Full-text search of the dataset's labels, titles and \
                descriptions: the best matching resources, with the literal that matched \
                and a BM25 score, as SPARQL JSON results. word* matches words that start \
                with word.",
            "inputSchema": object(json!({
                "text": { "type": "string", "description": "The words to look for" },
                "limit": {
                    "type": "integer", "minimum": 1, "maximum": MAX_ROWS,
                    "description": "The most matches (20 by default)",
                },
            }), &["text"]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "list_shapes",
            "description": "The SHACL node shapes of the dataset: what its data looks like. \
                Each with its IRI, label, target classes and property paths, as JSON.",
            "inputSchema": object(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "shape",
            "description": "One SHACL node shape of the dataset with its property shapes, as \
                Turtle.",
            "inputSchema": object(json!({
                "iri": { "type": "string", "description": "The shape's IRI, from list_shapes" },
            }), &["iri"]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "dataset_summary",
            "description": "What the dataset holds, as JSON: its title, description and \
                licence when the server's catalog gives them, its triple count, its \
                vocabularies, and its classes (with their instance counts) and properties \
                (with the number of subjects that have them), most used first. Start here.",
            "inputSchema": object(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "example_queries",
            "description": "Example SPARQL queries of the dataset, each with a title, as \
                JSON: queries known to work on it, to adapt.",
            "inputSchema": object(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "result_rows",
            "description": "More rows of a large sparql_query answer: when an answer has more \
                rows than it shows, it ends with a handle. Rows from offset (counted from the \
                first row of the answer), at most limit, as SPARQL JSON results.",
            "inputSchema": object(json!({
                "handle": { "type": "string", "description": "The handle the answer gave" },
                "offset": {
                    "type": "integer", "minimum": 0,
                    "description": "The first row to read, from 0",
                },
                "limit": {
                    "type": "integer", "minimum": 1, "maximum": MAX_ROWS,
                    "description": format!("The most rows to answer ({MAX_ROWS} by default)"),
                },
            }), &["handle", "offset"]),
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "list_datasets",
            "description": "The datasets of this server the caller may read, with the URL of \
                each one's MCP endpoint.",
            "inputSchema": object(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        },
    ])
}

/// `tools/call`: the tool's answer, or its error as a result with `isError` (which the agent
/// sees), not as a protocol error.
fn tool_call(call: &Call<'_>, params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "Missing the tool's name".to_owned()))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let text = |key: &str| -> Result<String, String> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("Missing the argument {key}"))
    };
    let count = |key: &str, default: usize| -> Result<usize, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1..=MAX_ROWS).contains(n))
                .ok_or_else(|| format!("{key} is a number from 1 to {MAX_ROWS}")),
        }
    };
    let outcome = match name {
        "sparql_query" => text("query")
            .and_then(|q| Ok((q, count("max_rows", MAX_ROWS)?)))
            .and_then(|(q, max)| query(call, &q, max)),
        "describe" => text("iri").and_then(|iri| {
            let iri = NamedNode::new(&iri).map_err(|e| format!("Invalid IRI {iri}: {e}"))?;
            query(call, &format!("DESCRIBE {iri}"), MAX_ROWS)
        }),
        "search" => text("text").and_then(|t| {
            let limit = count("limit", 20)?;
            let q = format!(
                "PREFIX tt: <http://w3id.org/tripletrail/fn#>\n\
                 SELECT ?resource ?score ?literal WHERE {{\n  \
                 ?resource tt:search ({} ?score ?literal {limit})\n\
                 }} ORDER BY DESC(?score)",
                string_literal(&t)
            );
            query(call, &q, limit)
        }),
        "list_shapes" => shapes(call).map(|g| list_shapes(&g).to_string()),
        "shape" => text("iri").and_then(|iri| {
            let iri = NamedNode::new(&iri).map_err(|e| format!("Invalid IRI {iri}: {e}"))?;
            shape(&shapes(call)?, &iri)
        }),
        "list_datasets" => Ok(list_datasets(call).to_string()),
        "dataset_summary" => summary(call).map(|v| v.to_string()),
        "example_queries" => Ok(examples(call)),
        "result_rows" => text("handle").and_then(|h| {
            let offset = match args.get("offset") {
                None | Some(Value::Null) => 0,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("offset is a number from 0")?,
            };
            let limit = count("limit", MAX_ROWS)?;
            call.state.mcp_pages.read(&owner(call), &h, offset, limit)
        }),
        _ => return Err((-32602, format!("Unknown tool {name}"))),
    };
    Ok(match outcome {
        Ok(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
        Err(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": true }),
    })
}

/// `text` as a SPARQL string literal.
fn string_literal(text: &str) -> String {
    tripletrail::oxigraph::model::Literal::new_simple_literal(text).to_string()
}

/// Runs a read-only query as the caller: SPARQL JSON results for rows and booleans, Turtle
/// for graphs; at most `max` rows (and the server's `--max-rows`), saying so when cut.
fn query(call: &Call<'_>, text: &str, max: usize) -> Result<String, String> {
    // A query only: an update is refused here, before the engine sees it.
    spargebra::SparqlParser::new()
        .parse_query(text)
        .map_err(|e| format!("Not a SPARQL query (updates are not allowed): {e}"))?;
    *call.ran.borrow_mut() = Some(text.to_owned());
    let max = call.context.limits.max_rows.map_or(max, |m| m.min(max));
    let timeout: Option<Duration> = call.context.limits.timeout(None);
    let (engine, _deadline) = with_deadline(call.engine, timeout);
    let results = engine
        .query_with_options(text, View::of(call.context).options())
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut cut = false;
    let mut note = None;
    match results {
        QueryResults::Boolean(value) => {
            QueryResultsSerializer::from_format(QueryResultsFormat::Json)
                .serialize_boolean_to_writer(&mut out, value)
                .map_err(|e| e.to_string())?;
        }
        QueryResults::Solutions(solutions) => {
            let variables = solutions.variables().to_vec();
            let mut writer = QueryResultsSerializer::from_format(QueryResultsFormat::Json)
                .serialize_solutions_to_writer(&mut out, variables.clone())
                .map_err(|e| e.to_string())?;
            let mut solutions = solutions.into_iter();
            for row in solutions.by_ref().take(max) {
                let row = row.map_err(|e| e.to_string())?;
                writer.serialize(&row).map_err(|e| e.to_string())?;
            }
            writer.finish().map_err(|e| e.to_string())?;
            // The rows after the first `max`, kept for `result_rows`: as many as the server's
            // `--max-rows` lets the caller read, up to [`KEPT_ROWS`] and [`KEPT_BYTES`].
            let cap = call
                .context
                .limits
                .max_rows
                .map_or(KEPT_ROWS, |m| m.min(KEPT_ROWS));
            let mut rest = Vec::new();
            let mut bytes = 0;
            let mut whole = true;
            for row in solutions.by_ref() {
                // A timeout or an error after the first rows: the rows read so far.
                let Ok(row) = row else {
                    whole = false;
                    break;
                };
                if max + rest.len() >= cap || bytes >= KEPT_BYTES {
                    whole = false;
                    break;
                }
                // Kept as its JSON text: what is counted is what is kept.
                let binding = binding_json(&row).to_string();
                bytes += binding.len();
                rest.push(binding);
            }
            if !rest.is_empty() {
                let kept = max + rest.len();
                let vars = variables.iter().map(|v| v.as_str().to_owned()).collect();
                let handle =
                    call.state
                        .mcp_pages
                        .keep(owner(call), vars, rest, bytes, whole, max)?;
                note = Some(format!(
                    "\n(The first {max} rows of {kept}{}: call result_rows with handle \"{handle}\" \
                     and offset {max} for the next ones. The handle lasts {} minutes.)",
                    if whole { "" } else { " kept, of more" },
                    PAGE_TTL.as_secs() / 60,
                ));
            } else if !whole {
                cut = true;
            }
        }
        QueryResults::Graph(triples) => {
            let mut writer = RdfSerializer::from_format(RdfFormat::Turtle).for_writer(&mut out);
            for (i, triple) in triples.enumerate() {
                if i == max {
                    cut = true;
                    break;
                }
                let triple = triple.map_err(|e| e.to_string())?;
                writer
                    .serialize_triple(&triple)
                    .map_err(|e| e.to_string())?;
            }
            writer.finish().map_err(|e| e.to_string())?;
        }
    }
    let mut text = String::from_utf8(out).map_err(|e| e.to_string())?;
    if cut {
        text.push_str(&format!(
            "\n(Only the first {max} rows: add a LIMIT, or narrow the query.)"
        ));
    }
    text.extend(note);
    Ok(text)
}

/// The dataset's shapes, as its describe pages read them, under the caller's view.
fn shapes(call: &Call<'_>) -> Result<Graph, String> {
    crate::shapes::projected(
        call.state,
        call.entry,
        tripletrail::shapes::Reader::Describe,
        &View::of(call.context),
    )
    .map_err(|e| e.1)
}

fn sh(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{SH}{local}"))
}

/// The node shapes of `graph`, each with its label, target classes and property paths.
fn list_shapes(graph: &Graph) -> Value {
    let node_shape = sh("NodeShape");
    let iris = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Vec<String> {
        graph
            .objects_for_subject_predicate(s, p)
            .filter_map(|o| match o {
                TermRef::NamedNode(n) => Some(n.as_str().to_owned()),
                _ => None,
            })
            .collect()
    };
    let text = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Option<String> {
        graph
            .objects_for_subject_predicate(s, p)
            .find_map(|o| match o {
                TermRef::Literal(l) => Some(l.value().to_owned()),
                _ => None,
            })
    };
    let label = NamedNode::new_unchecked("http://www.w3.org/2000/01/rdf-schema#label");
    let mut shapes: Vec<Value> = graph
        .subjects_for_predicate_object(rdf::TYPE, &node_shape)
        .filter_map(|s| match s {
            NamedOrBlankNodeRef::NamedNode(n) => Some(n),
            NamedOrBlankNodeRef::BlankNode(_) => None,
        })
        .map(|n| {
            let s = NamedOrBlankNodeRef::from(n);
            let mut paths: Vec<String> = graph
                .objects_for_subject_predicate(s, &sh("property"))
                .filter_map(|p| match p {
                    TermRef::NamedNode(p) => Some(NamedOrBlankNodeRef::from(p)),
                    TermRef::BlankNode(p) => Some(NamedOrBlankNodeRef::from(p)),
                    _ => None,
                })
                .flat_map(|p| iris(p, &sh("path")))
                .collect();
            paths.sort();
            paths.dedup();
            json!({
                "iri": n.as_str(),
                "label": text(s, &label).or_else(|| text(s, &sh("name"))),
                "targetClass": iris(s, &sh("targetClass")),
                "paths": paths,
            })
        })
        .collect();
    shapes.sort_by(|a, b| a["iri"].as_str().cmp(&b["iri"].as_str()));
    Value::Array(shapes)
}

/// The triples of the shape `iri`, of its property shapes and of the blank nodes it reaches
/// (lists), as Turtle.
fn shape(graph: &Graph, iri: &NamedNode) -> Result<String, String> {
    let start = NamedOrBlankNodeRef::from(iri.as_ref());
    if graph.triples_for_subject(start).next().is_none() {
        return Err(format!("No shape {iri}: list_shapes gives the shapes"));
    }
    let mut out = Graph::new();
    let mut todo = vec![start];
    let mut seen = std::collections::HashSet::new();
    while let Some(s) = todo.pop() {
        if !seen.insert(s) {
            continue;
        }
        for t in graph.triples_for_subject(s) {
            match t.object {
                TermRef::BlankNode(b) => todo.push(b.into()),
                // Named property shapes, as profiled shapes have.
                TermRef::NamedNode(n) if t.predicate.as_str() == PROPERTY => todo.push(n.into()),
                _ => {}
            }
            out.insert(t);
        }
    }
    let mut writer = RdfSerializer::from_format(RdfFormat::Turtle)
        .with_prefix("sh", SH)
        .map_err(|e| e.to_string())?
        .for_writer(Vec::new());
    for t in out.iter() {
        writer.serialize_triple(t).map_err(|e| e.to_string())?;
    }
    String::from_utf8(writer.finish().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// The datasets the caller may read (all or some of their graphs), with their endpoints.
fn list_datasets(call: &Call<'_>) -> Value {
    let registry = call.state.registry.read_unpoisoned();
    let datasets: Vec<Value> = registry
        .datasets
        .values()
        .filter(|e| {
            may_list(call.state, call.context.caller.as_ref(), &[e.name.as_str()]).is_some()
        })
        .map(|e| {
            json!({
                "name": e.name,
                "mcp": format!("{}/{}/mcp", call.origin, e.name),
                "sparql": format!("{}/{}/sparql", call.origin, e.name),
            })
        })
        .collect();
    Value::Array(datasets)
}

/// How many classes and properties `dataset_summary` lists, most used first.
const SUMMARY_TERMS: usize = 100;

const DCT: &str = "http://purl.org/dc/terms/";

/// `dataset_summary`: what the dataset holds. For a caller who reads all of it, the counts
/// kept with the indexes (as `/{ds}/void` gives them). For one who reads only some graphs
/// or rows, the same counts from queries under its view: the kept counts would tell about
/// the rest.
fn summary(call: &Call<'_>) -> Result<Value, String> {
    let name = &call.entry.name;
    let mut out = json!({
        "dataset": name,
        "sparql": format!("{}/{name}/sparql", call.origin),
    });
    for (key, value) in catalog(call) {
        out[key] = Value::String(value);
    }
    // The dataset shows only the classes with shapes (#1481): list_shapes leaves the others
    // out, which are still data.
    if !crate::shapes::shows_generated(call.state, call.entry) {
        out["generatedShapes"] = false.into();
        out["note"] = "This dataset shows only the classes that have a shape, so list_shapes \
                       leaves the others out. They are still in the data: the classes here \
                       list them, and SPARQL queries them."
            .into();
    }
    let (classes, properties, triples) = if call.context.readable.is_none()
        && call.context.row_rules.is_none()
    {
        let stats = call
            .engine
            .dataset_statistics()
            .map_err(|e| e.to_string())?;
        let classes: Vec<(String, u64)> = stats
            .classes
            .iter()
            .map(|(c, n)| (c.as_str().to_owned(), *n))
            .collect();
        let properties: Option<Vec<(String, u64)>> = stats.properties.as_ref().map(|ps| {
            let mut ps: Vec<(String, u64)> = ps
                .iter()
                .map(|p| (p.property.as_str().to_owned(), p.distinct_subjects))
                .collect();
            ps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            ps
        });
        (classes, properties, Some(stats.triples))
    } else {
        out["note"] = json!("Counts of the graphs and rows you may read.");
        let counted = |query: &str| -> Result<Vec<(String, u64)>, String> {
            Ok(rows(call, query)?
                .into_iter()
                .filter_map(|row| match (&row[0], &row[1]) {
                    (Some(Term::NamedNode(n)), Some(Term::Literal(l))) => {
                        Some((n.as_str().to_owned(), l.value().parse().ok()?))
                    }
                    _ => None,
                })
                .collect())
        };
        // Distinct subjects, so that a triple seen in a graph and in the default graph
        // (a union default graph) counts once.
        let classes = counted(
            "SELECT ?t (COUNT(DISTINCT ?s) AS ?n) { { ?s a ?t } UNION { GRAPH ?g { ?s a ?t } } } \
                 GROUP BY ?t ORDER BY DESC(?n) ?t",
        )?;
        let properties = counted(
            "SELECT ?t (COUNT(DISTINCT ?s) AS ?n) { { ?s ?t ?o } UNION { GRAPH ?g { ?s ?t ?o } } } \
                 GROUP BY ?t ORDER BY DESC(?n) ?t",
        )?;
        (classes, Some(properties), None)
    };
    if let Some(triples) = triples {
        out["triples"] = json!(triples);
    }
    let mut vocabularies: Vec<&str> = classes
        .iter()
        .chain(properties.iter().flatten())
        .filter_map(|(iri, _)| namespace(iri))
        .collect();
    vocabularies.sort_unstable();
    vocabularies.dedup();
    out["vocabularies"] = json!(vocabularies);
    let list = |terms: &[(String, u64)], count: &str| -> Value {
        terms
            .iter()
            .take(SUMMARY_TERMS)
            .map(|(iri, n)| json!({ "iri": iri, count: n }))
            .collect()
    };
    out["classCount"] = json!(classes.len());
    out["classes"] = list(&classes, "instances");
    match &properties {
        Some(properties) => {
            out["propertyCount"] = json!(properties.len());
            out["properties"] = list(properties, "subjects");
        }
        // Over 4,096 properties, the store keeps no count per property.
        None => {
            out["properties"] = json!("Too many to list: query them with sparql_query.");
        }
    }
    if classes.len() > SUMMARY_TERMS || properties.as_ref().is_some_and(|p| p.len() > SUMMARY_TERMS)
    {
        out["more"] = json!(format!(
            "Only the {SUMMARY_TERMS} most used classes and properties are listed."
        ));
    }
    Ok(out)
}

/// The namespace of an IRI: up to its last `#` or `/`.
fn namespace(iri: &str) -> Option<&str> {
    let end = iri.rfind(['#', '/'])?;
    (end + 1 < iri.len()).then(|| &iri[..=end])
}

/// The dataset's title, description and licence from the `--catalog` file, where it gives
/// them (on the dataset or its dump), as `/.well-known/dcat` shows them.
fn catalog(call: &Call<'_>) -> Vec<(&'static str, String)> {
    if call.state.options.catalog.is_none() {
        return Vec::new();
    }
    let registry = call.state.registry.read_unpoisoned();
    let mut all: Vec<&str> = registry
        .datasets
        .values()
        .map(|e| e.name.as_str())
        .collect();
    all.sort_unstable();
    all.dedup();
    let aliases: Vec<(&str, &str)> = registry
        .aliases
        .iter()
        .map(|(alias, a)| (alias.as_str(), a.target.as_str()))
        .collect();
    let name = call.entry.name.as_str();
    let Ok(triples) = crate::dcat::describe(
        &call.origin,
        &[name],
        &all,
        &aliases,
        call.state.options.catalog.as_deref(),
        call.state.options.branding.name.as_deref(),
        call.state.options.branding.contact_email.as_deref(),
    ) else {
        return Vec::new();
    };
    let dataset = crate::void::dataset_iri(&call.origin, name);
    let dump = format!("{}/{name}/void#dump", call.origin);
    let mut out = Vec::new();
    for (key, predicate) in [
        ("title", "title"),
        ("description", "description"),
        ("license", "license"),
    ] {
        let predicate = format!("{DCT}{predicate}");
        let found = [&dataset, &dump].into_iter().find_map(|subject| {
            triples.iter().find_map(|t| match (&t.subject, &t.object) {
                (tripletrail::oxigraph::model::NamedOrBlankNode::NamedNode(s), object)
                    if s.as_str() == subject.as_str() && t.predicate.as_str() == predicate =>
                {
                    match object {
                        Term::NamedNode(n) => Some(n.as_str().to_owned()),
                        Term::Literal(l) => Some(l.value().to_owned()),
                        _ => None,
                    }
                }
                _ => None,
            })
        });
        // The catalog titles a dataset without one by its name: nothing to tell.
        if let Some(found) = found.filter(|f| !(key == "title" && f == name)) {
            out.push((key, found));
        }
    }
    out
}

/// `example_queries`: the operator's example queries of the dataset (`--examples`), as the
/// Query page shows them.
fn examples(call: &Call<'_>) -> String {
    let answer = call
        .state
        .options
        .examples
        .answer(&[call.asked, call.entry.name.as_str()]);
    let mut examples = answer["examples"].as_array().cloned().unwrap_or_default();
    if let Some(default) = answer["defaultQuery"].as_str() {
        examples.insert(0, json!({ "title": "Default query", "query": default }));
    }
    if examples.is_empty() {
        return "No example queries for this dataset. dataset_summary and list_shapes show \
                its classes and properties to query."
            .to_owned();
    }
    Value::Array(examples).to_string()
}

/// The rows of a SELECT query run as the caller (its view, time budget and `--max-rows`).
fn rows(call: &Call<'_>, text: &str) -> Result<Vec<Vec<Option<Term>>>, String> {
    *call.ran.borrow_mut() = Some(text.to_owned());
    let timeout: Option<Duration> = call.context.limits.timeout(None);
    let (engine, _deadline) = with_deadline(call.engine, timeout);
    let QueryResults::Solutions(solutions) = engine
        .query_with_options(text, View::of(call.context).options())
        .map_err(|e| e.to_string())?
    else {
        return Err("not a SELECT query".to_owned());
    };
    let max = call.context.limits.max_rows.unwrap_or(usize::MAX);
    solutions
        .take(max)
        .map(|row| {
            let row = row.map_err(|e| e.to_string())?;
            Ok(row.values().to_vec())
        })
        .collect()
}

/// How long `result_rows` may read a kept answer.
const PAGE_TTL: Duration = Duration::from_secs(10 * 60);
/// The most rows of one answer, and the most bytes of its rows, kept for `result_rows`.
const KEPT_ROWS: usize = 100_000;
const KEPT_BYTES: usize = 16 << 20;
/// The most bytes and answers kept for all callers: the oldest go first.
const ALL_BYTES: usize = 64 << 20;
const ALL_PAGES: usize = 64;

/// The rest of the large answers of `sparql_query` (#495), each for its caller only: the
/// rows after the first page, as SPARQL JSON bindings, read as they were when the query ran.
#[derive(Default)]
pub(crate) struct Pages(std::sync::Mutex<Vec<Page>>);

struct Page {
    handle: String,
    /// The dataset and the caller: only they read it.
    owner: String,
    made: std::time::Instant,
    vars: Vec<String>,
    /// The rows from the answer's row `first` on, each a SPARQL JSON binding's text.
    first: usize,
    rows: Vec<String>,
    bytes: usize,
    /// Whether the rows are the answer's last ones.
    whole: bool,
}

impl Pages {
    /// Keeps the rows after the first `first` of an answer; their handle.
    fn keep(
        &self,
        owner: String,
        vars: Vec<String>,
        rows: Vec<String>,
        bytes: usize,
        whole: bool,
        first: usize,
    ) -> Result<String, String> {
        let mut id = [0u8; 16];
        getrandom::fill(&mut id).map_err(|e| e.to_string())?;
        let handle: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let mut pages = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pages.retain(|p| p.made.elapsed() < PAGE_TTL);
        while !pages.is_empty()
            && (pages.len() >= ALL_PAGES
                || pages.iter().map(|p| p.bytes).sum::<usize>() + bytes > ALL_BYTES)
        {
            pages.remove(0);
        }
        pages.push(Page {
            handle: handle.clone(),
            owner,
            made: std::time::Instant::now(),
            vars,
            first,
            rows,
            bytes,
            whole,
        });
        Ok(handle)
    }

    /// `result_rows`: rows `offset..offset + limit` of the answer `handle`, as SPARQL JSON
    /// results, with a note when more follow.
    fn read(
        &self,
        owner: &str,
        handle: &str,
        offset: usize,
        limit: usize,
    ) -> Result<String, String> {
        let pages = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let page = pages
            .iter()
            .find(|p| p.handle == handle && p.owner == owner && p.made.elapsed() < PAGE_TTL)
            .ok_or_else(|| {
                format!("No answer {handle}: it is over {} minutes old, or not yours. Run the query again.", PAGE_TTL.as_secs() / 60)
            })?;
        let end = page.first + page.rows.len();
        if offset < page.first || offset > end {
            return Err(format!(
                "offset is from {} to {end}: the first {} rows were in the answer itself",
                page.first, page.first
            ));
        }
        let to = end.min(offset + limit);
        // Copied out, and put together after the lock.
        let rows = page.rows[offset - page.first..to - page.first].to_vec();
        let (vars, whole) = (json!(page.vars).to_string(), page.whole);
        drop(pages);
        let mut text = format!(
            "{{\"head\":{{\"vars\":{vars}}},\"results\":{{\"bindings\":[{}]}}}}",
            rows.join(",")
        );
        if to < end {
            text.push_str(&format!(
                "\n(Rows {offset} to {} of {end}: offset {to} for the next ones.)",
                to - 1
            ));
        } else if !whole {
            text.push_str(&format!(
                "\n(The last of the {end} rows kept: add a LIMIT or narrow the query for the others.)"
            ));
        }
        Ok(text)
    }
}

/// Who may read an answer kept for `result_rows`: the dataset and the caller's agent and
/// groups, which give what it may read. Only compared, never shown.
fn owner(call: &Call<'_>) -> String {
    let caller = call
        .context
        .caller
        .as_ref()
        .map(|c| format!("{:?} {:?}", c.agent, c.groups));
    format!("{}\n{caller:?}", call.entry.name)
}

/// A row as a SPARQL JSON results binding.
fn binding_json(row: &tripletrail::oxigraph::sparql::QuerySolution) -> Value {
    let mut binding = serde_json::Map::new();
    for (variable, term) in row.iter() {
        binding.insert(variable.as_str().to_owned(), term_json(term));
    }
    Value::Object(binding)
}

fn term_json(term: &Term) -> Value {
    match term {
        Term::NamedNode(n) => json!({ "type": "uri", "value": n.as_str() }),
        Term::BlankNode(b) => json!({ "type": "bnode", "value": b.as_str() }),
        Term::Literal(l) => {
            let mut value = json!({ "type": "literal", "value": l.value() });
            if let Some(language) = l.language() {
                value["xml:lang"] = json!(tripletrail::language::format_language_tag(language));
                if let Some(direction) = l.direction() {
                    value["its:dir"] = json!(match direction {
                        tripletrail::oxigraph::model::BaseDirection::Ltr => "ltr",
                        tripletrail::oxigraph::model::BaseDirection::Rtl => "rtl",
                    });
                }
            } else if l.datatype() != tripletrail::oxigraph::model::vocab::xsd::STRING {
                value["datatype"] = json!(l.datatype().as_str());
            }
            value
        }
        Term::Triple(t) => json!({
            "type": "triple",
            "value": {
                "subject": term_json(&t.subject.clone().into()),
                "predicate": term_json(&t.predicate.clone().into()),
                "object": term_json(&t.object),
            },
        }),
    }
}
