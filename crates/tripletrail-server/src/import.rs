//! The Import page's endpoints (#20): a file sent to the server is kept in memory, never
//! written to disk, and read as Facade-X (`SERVICE <x-sparql-anything:location=upload:NAME>`)
//! by the requests that name it. Writers only, as running a mapping writes the dataset.
//!
//! - `GET /{ds}/import`: `{maxBytes}`, the largest file it takes.
//! - `POST /{ds}/import?name=FILE[&file=ENTRY][&options=…][&namespace=IRI]` with the file as the body: keeps
//!   it for an hour and answers `{id, name, bytes, options, location, tree, triples, truncated,
//!   namespace, whole, kinds, warnings, schema, query}`: the first records of its Facade-X graph and a
//!   CONSTRUCT that lifts it in its own vocabulary under `namespace` (#275, see `import_draft`).
//! - `POST /{ds}/import/{id}/draft` with `{namespace, keys: {KIND: COLUMN or null}}`: the draft
//!   again, `{namespace, whole, kinds, warnings, query}`, with other IRIs or key columns.
//! - `POST /{ds}/import/{id}/preview` with a CONSTRUCT as the body: its triples, as a query.
//! - `POST /{ds}/import/{id}/run?graph=IRI` (`graph=default`: the default graph) with a CONSTRUCT as the body: adds its triples to
//!   the named graph, as `INSERT { GRAPH <graph> { … } } WHERE { … }`, and answers
//!   `{graph, before, after}` (the graph's triples before and after).
//!   With `&replace=true` the file's values come in the place of those the graph has of the same
//!   resources and properties (#2416, see `import_again`).
//! - `POST /{ds}/import/{id}/compare?graph=IRI` with a CONSTRUCT as the body: how many of its
//!   records the graph has already, and how many of their values differ.
//! - `DELETE /{ds}/import/{id}`: forgets the file.

use crate::import_again;
use crate::{Context, HttpError, Params, Reply};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tiny_http::{Method, Request};
use tripletrail::Engine;
use tripletrail::fx::{Sample, SampleSize};
use tripletrail::oxigraph::model::{GraphName, Term};
use tripletrail::oxigraph::sparql::QueryResults;

/// How long an upload is kept after it was last used.
const LIFE: Duration = Duration::from_secs(3600);
/// Uploads kept at most; the least recently used goes first.
const MAX_UPLOADS: usize = 16;
/// The most bytes all uploads take together; the least recently used go first.
const MAX_TOTAL: usize = 256 << 20;
/// What the query is drafted from: the first records, whole, whatever the file's length
/// (#1758).
const DRAFTED: SampleSize = SampleSize {
    items: 1000,
    triples: 50_000,
};
/// What the answer shows of the file, about.
const SHOWN: SampleSize = SampleSize {
    items: 300,
    triples: 300,
};

struct Upload {
    /// The dataset it was sent to (`Entry::id`).
    dataset: u64,
    name: String,
    /// The Facade-X options it is read with (`csv.headers=true`, …), joined with commas.
    options: String,
    /// The file read in it, when it is an archive: a Shapefile's `.shp`, or the one asked for.
    entry: Option<String>,
    bytes: Arc<[u8]>,
    /// Its numbers have a decimal comma (#2100).
    comma: bool,
    used: Mutex<Instant>,
}

/// The options a CSV file is read with: its first row names its columns, and the cells are
/// separated by what that row has most of outside quotes, of comma, semicolon (what a
/// spreadsheet writes where the comma is the decimal sign) and tab (#1733). `tab`: a `.tsv`
/// file, whose separator is a tab unless its first row has none.
fn csv_options(bytes: &[u8], tab: bool) -> String {
    let (mut commas, mut semicolons, mut tabs) = (0, 0, 0);
    let mut quoted = false;
    for b in bytes {
        match b {
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'\n' | b'\r' => break,
            b',' => commas += 1,
            b';' => semicolons += 1,
            b'\t' => tabs += 1,
            _ => {}
        }
    }
    let mut options = "csv.headers=true".to_owned();
    let most = commas.max(semicolons).max(tabs);
    // Percent-encoded where the IRI or its list of options needs it.
    let delimiter = match (tab, most) {
        (_, 0) => None,
        (true, _) if tabs > 0 => None,
        (true, _) if commas == most => Some("%2C"),
        (false, _) if commas == most => None,
        _ if semicolons == most => Some(";"),
        _ => Some("%09"),
    };
    if let Some(d) = delimiter {
        options.push_str(",csv.delimiter=");
        options.push_str(d);
    }
    options
}

/// The `charset` that the options name, if any.
fn charset(options: &str) -> Option<&str> {
    options.split(',').find_map(|o| o.strip_prefix("charset="))
}

/// What separates the cells of a CSV file read with `options`, whose first row names its
/// columns; `None` for another file.
fn csv_delimiter(name: &str, options: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let tab = lower.ends_with(".tsv");
    if !(tab || lower.ends_with(".csv")) || !options.split(',').any(|o| o == "csv.headers=true") {
        return None;
    }
    let given = options
        .split(',')
        .find_map(|o| o.strip_prefix("csv.delimiter="));
    match given {
        None => Some(if tab { b'\t' } else { b',' }),
        Some(d) => match crate::ogc::percent_decode(d)?.as_bytes() {
            [one] => Some(*one),
            _ => None,
        },
    }
}

/// Whether a file is GeoJSON: by its name, or a JSON file that starts as one.
fn is_geojson(name: &str, bytes: &[u8]) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".geojson") {
        return true;
    }
    if !lower.ends_with(".json") {
        return false;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1 << 16)]);
    let head: String = head.chars().filter(|c| !c.is_whitespace()).collect();
    head.contains("\"type\":\"Feature\"") || head.contains("\"type\":\"FeatureCollection\"")
}

/// A warning when `geo.crs` names a system the geometries cannot be transformed from: they
/// would be on no map.
fn unknown_crs(options: &str) -> Option<String> {
    let crs = options
        .split(',')
        .find_map(|o| o.strip_prefix("geo.crs="))?
        .trim();
    // An IRI may name a system of the user's own.
    if crs.contains("://") || tripletrail::geo::crs_of_name(crs).is_ok() {
        return None;
    }
    Some(format!(
        "{crs} is no coordinate system TripleTrail can transform: the geometries will be on no map"
    ))
}

impl Upload {
    /// `upload:NAME` with its options, as the SERVICE IRI names it.
    fn service(&self) -> String {
        let mut iri = match &self.entry {
            Some(entry) => format!(
                "x-sparql-anything:from-archive=upload:{},location={}",
                self.name,
                encoded(entry)
            ),
            None => format!("x-sparql-anything:location=upload:{}", self.name),
        };
        if !self.options.is_empty() {
            iri.push(',');
            iri.push_str(&self.options);
        }
        iri
    }

    /// The name of the file that is read, without the folders it is in.
    fn file(&self) -> &str {
        let entry = self.entry.as_deref().and_then(|e| e.rsplit('/').next());
        entry.unwrap_or(&self.name)
    }

    fn idle(&self) -> Duration {
        self.used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed()
    }
}

/// The name of a file in an archive as an option in a SERVICE IRI can hold it.
fn encoded(entry: &str) -> String {
    entry.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
        out
    })
}

/// Facade-X options that say what an archive is read as: its Shapefile is then not looked for.
const ARCHIVE_KEYS: [&str; 3] = ["archive.matches", "media-type", "triplifier"];

/// Facade-X options that choose the source, which an upload's options may not set.
const SOURCE_KEYS: [&str; 7] = [
    "location",
    "from-archive",
    "content",
    "command",
    "table",
    "sql",
    "database",
];

/// The kept uploads by id, the most recently used last.
type Kept = VecDeque<(String, Arc<Upload>)>;

static UPLOADS: LazyLock<Mutex<Kept>> = LazyLock::new(|| Mutex::new(VecDeque::new()));

/// The largest file taken.
fn max_bytes(state: &crate::State) -> usize {
    state
        .options
        .max_body
        .map_or(MAX_TOTAL, |m| m.min(MAX_TOTAL))
}

/// Answers `/{ds}/import…` (`rest` is what follows `import`).
pub(crate) fn route(
    state: &crate::State,
    request: &mut Request,
    rest: &[&str],
    params: &Params,
    context: &mut Context,
    engine: &Engine,
    read_only: bool,
) -> Result<Reply, HttpError> {
    let method = request.method().clone();
    // Running a mapping writes the dataset, and an upload takes the server's memory: writers
    // only, on every request.
    crate::may_write_as(state, request, context)?;
    // A preview's WHERE is free text and a run counts the graph: only for callers who may read
    // and write the whole dataset (routing already refuses graph grants and row rules here;
    // this keeps it so).
    if context.readable.is_some() || context.limited_write() || context.row_rules.is_some() {
        return Err(HttpError(
            403,
            "Importing needs access to the whole dataset: your access is limited to some \
             graphs or rows, or to adding"
                .to_owned(),
        ));
    }
    if read_only {
        return Err(HttpError(405, "The dataset is read-only".to_owned()));
    }
    let entry = context
        .dataset
        .clone()
        .ok_or_else(|| HttpError(500, "Import without a dataset".to_owned()))?;
    let timeout = context.limits.timeout(
        params
            .get("timeout")
            .map(crate::parse_timeout)
            .transpose()?,
    );
    match (method, rest) {
        (Method::Get | Method::Head, []) => {
            context.operation = Some(crate::Operation::Read);
            let body = serde_json::json!({
                "maxBytes": max_bytes(state),
                "kept": MAX_UPLOADS,
                "schemaTools": state.options.schema_tools,
            });
            Ok(Reply::bytes(
                200,
                "application/json",
                body.to_string().into_bytes(),
            ))
        }
        (Method::Post, [id, "draft"]) => {
            context.operation = Some(crate::Operation::Read);
            let upload = find(id, entry.id)?;
            let body: serde_json::Value =
                serde_json::from_str(&crate::read_body(request, state.options.max_body)?)
                    .map_err(|e| HttpError::bad_request(format!("The body: {e}")))?;
            let namespace = match body.get("namespace").and_then(|n| n.as_str()) {
                Some(n) => checked_namespace(n)?,
                None => crate::import_draft::default_namespace(upload.file()),
            };
            let mut keys = std::collections::HashMap::new();
            if let Some(given) = body.get("keys").and_then(|k| k.as_object()) {
                for (kind, column) in given {
                    keys.insert(kind.clone(), column.as_str().map(str::to_owned));
                }
            }
            let (d, [sample, _], read) = draft(engine, &upload, &namespace, &keys, timeout)?;
            let body = serde_json::json!({
                "namespace": namespace,
                "whole": sample.whole,
                "warnings": warnings(read, &upload, d.warnings),
                "kinds": d.kinds.iter().map(crate::import_draft::KindInfo::json).collect::<Vec<_>>(),
                "query": d.query,
            });
            Ok(Reply::bytes(
                200,
                "application/json",
                body.to_string().into_bytes(),
            ))
        }
        (Method::Post, []) => {
            context.operation = Some(crate::Operation::Read);
            let name = params
                .get("name")
                .ok_or_else(|| HttpError::bad_request("Give the file's name: name=FILE"))?;
            // It goes into the drafted query's SERVICE IRI and its `location=`.
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            {
                return Err(HttpError::bad_request(
                    "name: a file name of letters, digits, '.', '-' and '_'",
                ));
            }
            let bytes: Arc<[u8]> = crate::read_bytes(request, Some(max_bytes(state)))?.into();
            let mut options = match params.get("options") {
                Some(o) => o.trim().trim_matches(',').to_owned(),
                // A CSV file's first row names its columns, as in most files people drop.
                None if [".csv", ".tsv"]
                    .iter()
                    .any(|e| name.to_ascii_lowercase().ends_with(e)) =>
                {
                    let tab = name.to_ascii_lowercase().ends_with(".tsv");
                    let mut options = csv_options(&bytes, tab);
                    // Not UTF-8: what a spreadsheet on Windows writes (#2051).
                    if std::str::from_utf8(&bytes).is_err() {
                        options.push_str(",charset=windows-1252");
                    }
                    options
                }
                // A schema is read as what it is written in, for the schema tools (#276).
                None if name.to_ascii_lowercase().ends_with(".xsd") => {
                    "media-type=application/xml".to_owned()
                }
                None if [".asn", ".asn1"]
                    .iter()
                    .any(|e| name.to_ascii_lowercase().ends_with(e)) =>
                {
                    "media-type=text/plain".to_owned()
                }
                // A sheet's first row names its columns too (#2028).
                None if [".xlsx", ".xlsm", ".xlsb", ".xls", ".ods"]
                    .iter()
                    .any(|e| name.to_ascii_lowercase().ends_with(e)) =>
                {
                    "spreadsheet.headers=true,spreadsheet.align-headers=true,\
                     spreadsheet.typed-dates=true,spreadsheet.typed-numbers=true,\
                     spreadsheet.evaluate-formulas=true"
                        .to_owned()
                }
                None if is_geojson(name, &bytes) => "geo=true".to_owned(),
                None => String::new(),
            };
            // A CSV file's coordinates, as geometries where nothing says otherwise (#1761).
            let delimiter = csv_delimiter(name, &options);
            let charset = charset(&options).map(str::to_owned);
            // Bytes that are not in that encoding are an error below, when the file is read.
            let text = delimiter.and_then(|d| {
                let text = tripletrail::fx::sources::decoded("CSV", &bytes, charset.as_deref());
                Some((text.ok()?, d))
            });
            let text = text.as_ref();
            let coordinates = text.and_then(|(text, d)| crate::import_coordinates::find(text, *d));
            let commas =
                text.and_then(|(text, d)| crate::import_coordinates::decimal_commas(text, *d));
            let asked = crate::decimal_comma::asked(params.get("decimal"))?;
            // Between commas, a cell such as `1,5` may also be a list: only a note.
            let comma = asked.unwrap_or(commas.is_some() && delimiter != Some(b','));
            let guess = params.get("options").is_none() || params.get("geometry") == Some("guess");
            if let Some(c) = &coordinates
                && guess
                && !c.needs_crs
                && !options.contains("geo.")
            {
                options.push(',');
                options.push_str(&c.options);
            }
            if options.contains(['<', '>', ' ', '{', '}']) {
                return Err(HttpError::bad_request(
                    "options: name=value pairs, joined with commas",
                ));
            }
            // The upload is the source: options that name another are refused.
            if let Some(key) = options
                .split(',')
                .filter_map(|o| o.split('=').next())
                .find(|k| SOURCE_KEYS.contains(&k.trim()))
            {
                return Err(HttpError::bad_request(format!(
                    "options: {key} names another source; the upload is the source"
                )));
            }
            let lower = name.to_ascii_lowercase();
            if [".shp", ".shx", ".dbf"].iter().any(|e| lower.ends_with(e)) {
                return Err(HttpError(
                    422,
                    format!(
                        "{name} is one of the files of a Shapefile: put its .shp, .shx and .dbf \
                         files (and its .cpg, if it has one) in one zip, and upload that"
                    ),
                ));
            }
            // A zipped Shapefile is read, where another archive gives the names in it.
            let shapefiles = if options
                .split(',')
                .any(|o| ARCHIVE_KEYS.contains(&o.split('=').next().unwrap_or(o).trim()))
            {
                Vec::new()
            } else {
                tripletrail::fx::shapefiles(name, &bytes)
            };
            let upload = Upload {
                dataset: entry.id,
                name: name.to_owned(),
                options,
                entry: params
                    .get("file")
                    .map(str::to_owned)
                    .or_else(|| shapefiles.first().cloned()),
                bytes,
                comma,
                used: Mutex::new(Instant::now()),
            };
            let namespace = match params.get("namespace") {
                Some(n) => checked_namespace(n)?,
                None => crate::import_draft::default_namespace(upload.file()),
            };
            let keys = std::collections::HashMap::new();
            let (d, [sample, shown], read) = draft(engine, &upload, &namespace, &keys, timeout)?;
            let id = random_id()?;
            let mut said: Vec<String> = commas
                .iter()
                .filter(|_| !comma)
                .map(crate::import_coordinates::stay_text)
                .collect();
            said.extend(d.warnings);
            let body = serde_json::json!({
                "id": id,
                "name": upload.name,
                "bytes": upload.bytes.len(),
                "options": upload.options,
                "file": upload.entry,
                "shapefiles": shapefiles,
                "location": format!("upload:{}", upload.name),
                "tree": shown.triples.iter().map(|t| format!("{t} .\n")).collect::<String>(),
                "triples": shown.triples.len(),
                "truncated": !shown.whole,
                "namespace": namespace,
                "whole": sample.whole,
                "kinds": d.kinds.iter().map(crate::import_draft::KindInfo::json).collect::<Vec<_>>(),
                "warnings": warnings(read, &upload, said),
                "decimal": delimiter.map(|_| crate::decimal_comma::sign(comma)),
                "coordinates": coordinates.map(|c| c.json()),
                "schema": schema(&upload.bytes),
                // The file is itself a schema the schema tools read (#276).
                "schemaTool": schema_tool(&upload.name, &upload.bytes).map(|t| t.name()),
                "query": d.query,
                // Where the Import page offers to add it (#2209).
                "namedGraphs": has_named_graphs(engine)?,
                "unionDefaultGraph": engine.union_default_graph(),
            });
            keep(id, upload);
            let mut reply = Reply::bytes(201, "application/json", body.to_string().into_bytes());
            reply.headers.push(("Cache-Control", "no-store".to_owned()));
            Ok(reply)
        }
        (Method::Post, [id, "schema"]) => {
            context.operation = Some(crate::Operation::Update);
            if !state.options.schema_tools {
                return Err(HttpError(
                    403,
                    "Schema tools are off: start the server with --schema-tools".to_owned(),
                ));
            }
            let upload = find(id, entry.id)?;
            let body = crate::read_body(request, state.options.max_body)?;
            let body: serde_json::Value = if body.trim().is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(&body)
                    .map_err(|e| HttpError::bad_request(format!("The body: {e}")))?
            };
            let tool = match body.get("kind").and_then(|k| k.as_str()) {
                Some(k) => crate::schema_tools::Tool::from_name(k).ok_or_else(|| {
                    HttpError::bad_request("kind: xsd, jsonschema, openapi or asn1")
                })?,
                None => schema_tool(&upload.name, &upload.bytes).ok_or_else(|| {
                    HttpError::bad_request(
                        "This file is no schema the tools read: give kind (xsd, jsonschema, openapi or asn1)",
                    )
                })?,
            };
            let namespace = match body.get("namespace").and_then(|n| n.as_str()) {
                Some(n) => tripletrail::oxigraph::model::NamedNode::new(n)
                    .map_err(|e| HttpError::bad_request(format!("namespace: {e}")))?
                    .into_string(),
                None => crate::import_draft::default_namespace(upload.file()),
            };
            let write = body.get("write").and_then(|w| w.as_bool()).unwrap_or(false);
            // The tool reads a file: the upload, under its own name, in a folder of its own.
            let folder = scratch_folder()?;
            let file = folder.0.join(&upload.name);
            std::fs::write(&file, &upload.bytes[..]).map_err(|e| HttpError(500, e.to_string()))?;
            let made = crate::schema_tools::run(
                tool,
                &file,
                &crate::schema_tools::Run {
                    program: None,
                    namespace: namespace.clone(),
                    date: None,
                    download: false,
                    timeout: timeout.unwrap_or(SCHEMA_TIMEOUT).min(SCHEMA_TIMEOUT),
                },
            )
            .map_err(|e| match e {
                crate::schema_tools::Error::NotInstalled(m) => HttpError(501, m),
                crate::schema_tools::Error::Timeout(_) => HttpError(503, e.to_string()),
                e => HttpError(422, e.to_string()),
            })?;
            drop(folder);
            let [ontology, shapes, skos, provenance] = made.counts;
            let graphs = [
                ("owl", &made.ontology),
                ("shapes", &made.shapes),
                ("skos", &made.skos),
                ("provenance", &made.provenance),
            ]
            .map(|(part, text)| (format!("{namespace}schema/{part}"), text));
            if write {
                crate::update_within_quota(context, || false)?;
                for (graph, text) in &graphs {
                    let g = tripletrail::oxigraph::model::NamedNode::new(graph.as_str())
                        .map_err(|e| HttpError(500, e.to_string()))?;
                    // Replaced, so that making them again gives what the schema says now: in
                    // one transaction, so that a refused one (#1660) leaves what was there.
                    let quads = tripletrail::oxigraph::io::RdfParser::from_format(
                        tripletrail::oxigraph::io::RdfFormat::Turtle,
                    )
                    .rename_blank_nodes()
                    .with_default_graph(g.clone())
                    .for_slice(text.as_bytes())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| HttpError(500, e.to_string()))?;
                    engine.write_quads(tripletrail::Replace::Graph(g.as_ref().into()), quads)?;
                }
            }
            let body = serde_json::json!({
                "kind": tool.name(),
                "tool": tool.program(),
                "namespace": namespace,
                "counts": {"ontology": ontology, "shapes": shapes, "skos": skos, "provenance": provenance},
                "schemes": made.schemes,
                "warnings": made.warnings,
                "graphs": write.then(|| graphs.iter().map(|(g, _)| g.clone()).collect::<Vec<_>>()),
                "ontology": made.ontology,
                "shapes": made.shapes,
                "skos": made.skos,
            });
            Ok(Reply::bytes(
                200,
                "application/json",
                body.to_string().into_bytes(),
            ))
        }
        (Method::Delete, [id]) => {
            context.operation = Some(crate::Operation::Read);
            let mut kept = UPLOADS.lock().unwrap_or_else(|e| e.into_inner());
            let before = kept.len();
            kept.retain(|(k, u)| !(k == id && u.dataset == entry.id));
            if kept.len() == before {
                return Err(gone());
            }
            Ok(Reply::empty(204))
        }
        (Method::Post, [id, step @ ("preview" | "compare" | "run")]) => {
            let upload = find(id, entry.id)?;
            let query = reads_upload(
                &crate::read_body(request, state.options.max_body)?,
                &upload.name,
            );
            let part = if *step == "compare" {
                first_rows(&upload)
            } else {
                None
            };
            let whole = part.is_none();
            let reading = engine
                .with_upload(
                    &upload.name,
                    part.unwrap_or_else(|| Arc::clone(&upload.bytes)),
                )
                .map_err(|e| HttpError::bad_request(e.to_string()))?;
            let base_iri = format!("{}/{}/import", crate::origin(state, request), entry.name);
            let parsed = spargebra::SparqlParser::new()
                .with_base_iri(&base_iri)
                .map_err(|e| HttpError(500, e.to_string()))?
                .parse_query(&query)
                .map_err(|e| HttpError::bad_request(format!("The query: {e}")))?;
            let construct = parsed.to_string();
            let spargebra::Query::Construct {
                template,
                pattern,
                dataset: None,
                base_iri,
            } = parsed
            else {
                return Err(HttpError::bad_request(
                    "The mapping is a CONSTRUCT query, without FROM",
                ));
            };
            if *step == "preview" {
                context.operation = Some(crate::Operation::Query);
                let budget = crate::RowBudget::of(params, context.limits.max_rows)?;
                return crate::run_query(
                    &reading,
                    &query,
                    request,
                    params,
                    timeout,
                    budget,
                    tripletrail::QueryOptions::default(),
                )
                .map_err(caller_error);
            }
            let compares = *step == "compare";
            context.operation = Some(if compares {
                crate::Operation::Query
            } else {
                crate::Operation::Update
            });
            let graph = match crate::target_graph(params)? {
                Some(GraphName::NamedNode(n)) => Some(n),
                Some(GraphName::DefaultGraph) => None,
                _ => {
                    return Err(HttpError::bad_request(
                        "Give the graph to add to: graph=IRI, or graph=default",
                    ));
                }
            };
            let target = graph
                .clone()
                .map_or(GraphName::DefaultGraph, GraphName::NamedNode);
            // Values are replaced one by one, blank nodes among them, which only this store does.
            let replaces = matches!(engine.store(), tripletrail::store::Dataset::TripleTrail(_));
            if compares {
                let typed = template.iter().any(|t| {
                    matches!(&t.predicate, spargebra::term::NamedNodePattern::NamedNode(p)
                        if *p == tripletrail::oxigraph::model::vocab::rdf::TYPE)
                });
                let at_most =
                    timeout.map_or(import_again::AT_MOST, |t| t.min(import_again::AT_MOST));
                let found = import_again::compare(&reading, &construct, typed, &target, at_most)
                    .map_err(caller_error)?;
                let body = serde_json::json!({
                    "graph": graph.as_ref().map_or("default", |g| g.as_str()),
                    "existing": found.existing,
                    "differing": found.differing,
                    "unnamed": found.unnamed,
                    "complete": found.complete && (whole || found.empty),
                    "replaces": replaces,
                });
                return Ok(Reply::bytes(
                    200,
                    "application/json",
                    body.to_string().into_bytes(),
                ));
            }
            let replace = match params.get("replace") {
                None | Some("false") => false,
                Some("true") => true,
                Some(other) => {
                    return Err(HttpError::bad_request(format!(
                        "replace={other}: give true or false"
                    )));
                }
            };
            if replace && !replaces {
                return Err(HttpError::bad_request(
                    "Replacing values needs a dataset in the tripletrail store",
                ));
            }
            crate::update_within_quota(context, || false)?;
            let insert = template
                .into_iter()
                .map(|t| spargebra::term::QuadPattern {
                    subject: t.subject,
                    predicate: t.predicate,
                    object: t.object,
                    graph_name: match &graph {
                        Some(n) => spargebra::term::GraphNamePattern::NamedNode(n.clone()),
                        None => spargebra::term::GraphNamePattern::DefaultGraph,
                    },
                })
                .collect();
            let update = spargebra::Update {
                base_iri,
                operations: vec![spargebra::GraphUpdateOperation::DeleteInsert {
                    delete: Vec::new(),
                    insert,
                    using: None,
                    pattern: Box::new(pattern),
                }],
            };
            let count = |e: &Engine| -> Result<u64, HttpError> {
                let q = match &graph {
                    Some(g) => format!("SELECT (COUNT(*) AS ?n) {{ GRAPH {g} {{ ?s ?p ?o }} }}"),
                    None => "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }".to_owned(),
                };
                let QueryResults::Solutions(mut s) = e.query(&q)? else {
                    unreachable!("a SELECT")
                };
                Ok(
                    match s.next().transpose().map_err(tripletrail::Error::from)? {
                        Some(row) => match row.get("n") {
                            Some(Term::Literal(l)) => l.value().parse().unwrap_or(0),
                            _ => 0,
                        },
                        None => 0,
                    },
                )
            };
            let before = count(engine)?;
            let (reading, _deadline) = crate::with_deadline(&reading, timeout);
            let written = if replace {
                import_again::replace(&reading, &construct, &target)
            } else {
                reading.update_with_options(
                    &update.to_string(),
                    &tripletrail::UpdateOptions {
                        base_iri: None,
                        using: None,
                        readable: context.readable.clone(),
                        writable: context.writable.clone(),
                        deletable: context.deletable.clone(),
                        row_rules: context.row_rules.clone(),
                        substitutions: Vec::new(),
                        substitute_in_sub_selects: false,
                    },
                )
            };
            if let Err(e) = written {
                // By resource and rule when the shapes refuse it (#1662).
                return if e.write_refused().is_some() {
                    crate::on_violation::Refusal::of(request, context).answer(e)
                } else {
                    Err(caller_error(e.into()))
                };
            }
            let after = count(engine)?;
            let body = serde_json::json!({
                "graph": graph.as_ref().map_or("default", |g| g.as_str()),
                "before": before,
                "after": after,
            });
            Ok(Reply::bytes(
                200,
                "application/json",
                body.to_string().into_bytes(),
            ))
        }
        (method, _) => Err(HttpError(
            if matches!(method, Method::Get | Method::Head) && !rest.is_empty() {
                405
            } else {
                404
            },
            format!("{method} is not answered here"),
        )),
    }
}

/// The most bytes of a CSV file that are compared with the dataset (#2416). Reading a file into
/// triples takes about a second for 5 MB, before the first record can be looked at.
const COMPARED: usize = 4 << 20;

/// The first rows of a CSV file that is longer than [`COMPARED`].
fn first_rows(upload: &Upload) -> Option<Arc<[u8]>> {
    let rows = upload.options.contains("csv.") && !upload.options.contains("charset=utf-16");
    let start = upload.bytes.get(..COMPARED).filter(|_| rows)?;
    let (mut quoted, mut end) = (false, None);
    for (i, b) in start.iter().enumerate() {
        match b {
            b'"' => quoted = !quoted,
            b'\n' if !quoted => end = Some(i + 1),
            _ => {}
        }
    }
    Some(Arc::from(&start[..end?]))
}

/// The query with `location=NAME` and `from-archive=NAME` of the upload's own name read from
/// the upload (`upload:NAME`), so a lift query that names the file runs on it as it is.
fn reads_upload(query: &str, name: &str) -> String {
    let mut out = query.to_owned();
    for key in ["location=", "from-archive="] {
        let plain = format!("{key}{name}");
        let mut at = 0;
        while let Some(found) = out[at..].find(&plain) {
            let start = at + found;
            let end = start + plain.len();
            let before_ok = start == 0 || matches!(out.as_bytes()[start - 1], b':' | b',' | b'<');
            let after_ok = matches!(out.as_bytes().get(end), Some(b',' | b'>' | b'&'));
            if before_ok && after_ok {
                out.replace_range(start..end, &format!("{key}upload:{name}"));
                at = end + "upload:".len();
            } else {
                at = end;
            }
        }
    }
    out
}

/// What the page says about the file: such as a coordinate system that is not known (#1757), and
/// what the draft does not keep.
/// `read` are the warnings of the file's reader.
fn warnings(read: Vec<String>, upload: &Upload, drafted: Vec<String>) -> Vec<String> {
    let mut warnings = read;
    warnings.extend(unknown_crs(&upload.options));
    warnings.extend(drafted);
    warnings
}

/// A source the mapping may not read (a file outside the allowed folders, a URL, another
/// upload) or cannot read is the caller's query at fault, not the server: 400, not 500.
fn caller_error(e: HttpError) -> HttpError {
    if e.0 >= 500 && e.1.contains("Facade-X") {
        HttpError(400, e.1)
    } else {
        e
    }
}

fn gone() -> HttpError {
    HttpError(404, "No such upload: it may have expired".to_owned())
}

/// The upload `id` of dataset `dataset`, marked as used now.
fn find(id: &str, dataset: u64) -> Result<Arc<Upload>, HttpError> {
    let mut kept = UPLOADS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(_, u)| u.idle() < LIFE);
    let upload = kept
        .iter()
        .find(|(k, u)| k == id && u.dataset == dataset)
        .map(|(_, u)| Arc::clone(u))
        .ok_or_else(gone)?;
    *upload.used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    Ok(upload)
}

/// Keeps `upload` as `id`, dropping expired uploads and then the least recently used while
/// there are too many or they take too much memory.
fn keep(id: String, upload: Upload) {
    let mut kept = UPLOADS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(_, u)| u.idle() < LIFE);
    kept.push_back((id, Arc::new(upload)));
    let total = |k: &VecDeque<(String, Arc<Upload>)>| -> usize {
        k.iter().map(|(_, u)| u.bytes.len()).sum()
    };
    while kept.len() > 1 && (kept.len() > MAX_UPLOADS || total(&kept) > MAX_TOTAL) {
        let oldest = kept
            .iter()
            .enumerate()
            .take(kept.len() - 1)
            .max_by_key(|(_, (_, u))| u.idle())
            .map(|(i, _)| i);
        // Never None: the loop runs only while there are two or more.
        let Some(oldest) = oldest else { break };
        kept.remove(oldest);
    }
}

fn random_id() -> Result<String, HttpError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| HttpError(500, e.to_string()))?;
    Ok(bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// Whether the dataset has a triple in a named graph.
fn has_named_graphs(engine: &Engine) -> Result<bool, HttpError> {
    Ok(matches!(
        engine.query("ASK { GRAPH ?g { ?s ?p ?o } }")?,
        QueryResults::Boolean(true)
    ))
}

/// The files that are read for a draft at once, in the whole server: each takes a core, and memory
/// of its own.
const READ_AT_ONCE: usize = 2;
/// How long a file waits for its turn. Short, as it holds one of the server's threads.
const TURN_WAIT: Duration = Duration::from_millis(300);
/// The answer (503, with `Retry-After`) when it got none.
pub(crate) const FILES_BUSY: &str =
    "Other files are being read for an import at the moment: try again in a few seconds";

static READING: Mutex<usize> = Mutex::new(0);
static READ: std::sync::Condvar = std::sync::Condvar::new();

/// A turn to read a file, given back when dropped.
struct Turn;

impl Turn {
    fn take() -> Result<Self, HttpError> {
        let reading = READING.lock().unwrap_or_else(|e| e.into_inner());
        let (mut reading, _) = READ
            .wait_timeout_while(reading, TURN_WAIT, |n| *n >= READ_AT_ONCE)
            .unwrap_or_else(|e| e.into_inner());
        if *reading >= READ_AT_ONCE {
            return Err(HttpError(503, FILES_BUSY.to_owned()));
        }
        *reading += 1;
        Ok(Self)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *READING.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        READ.notify_one();
    }
}

/// Reads the upload and drafts its query: the draft, what it was drafted from and what is shown,
/// and the warnings of the reader. It ends at the timeout, when the client left, or past the
/// query memory.
fn draft(
    engine: &Engine,
    upload: &Upload,
    namespace: &str,
    keys: &std::collections::HashMap<String, Option<String>>,
    timeout: Option<Duration>,
) -> Result<(crate::import_draft::Draft, [Sample; 2], Vec<String>), HttpError> {
    let reading = engine
        .with_upload(&upload.name, Arc::clone(&upload.bytes))
        .map_err(|e| HttpError::bad_request(e.to_string()))?;
    let _turn = Turn::take()?;
    let (reading, _deadline) = crate::with_deadline(&reading, timeout);
    let service = upload.service();
    let mut drafting = crate::import_draft::Drafting::new(crate::import_draft::Source {
        file: upload.file(),
        service: &service,
        namespace,
        keys,
        comma: upload.comma,
    });
    reading
        .fx_parts(&service, &mut |part| drafting.read(part, &[DRAFTED, SHOWN]))
        .map_err(|e| match e {
            tripletrail::Error::Request(e) => {
                HttpError(422, format!("The file cannot be read: {e}"))
            }
            e => e.into(),
        })?;
    let (draft, samples) = drafting.finish();
    let samples = samples
        .try_into()
        .map_err(|_| HttpError(500, "A sample is missing".to_owned()))?;
    Ok((draft, samples, reading.take_fx_warnings()))
}

/// The namespace the caller gives: an absolute IRI that a SPARQL `PREFIX` can hold.
fn checked_namespace(n: &str) -> Result<String, HttpError> {
    let n = n.trim();
    tripletrail::oxigraph::model::NamedNode::new(n)
        .map_err(|e| HttpError::bad_request(format!("namespace: {e}")))?;
    if n.contains(['<', '>', '"', ' ', '{', '}', '|', '\\', '^', '`']) {
        return Err(HttpError::bad_request("namespace: not an IRI"));
    }
    // Names are appended to it: one that ends in neither `/` nor `#` gets a `/`.
    let mut n = n.to_owned();
    if !n.ends_with(['/', '#']) {
        n.push('/');
    }
    Ok(n)
}

/// The schema the file names, if any, for the page to offer generating an ontology and shapes
/// from it (#276): an XML Schema (`xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation`), a
/// JSON Schema (`"$schema"`), or the file is an OpenAPI document. Read from its first 64 KiB.
/// Longest a schema tool may run for a request.
const SCHEMA_TIMEOUT: Duration = Duration::from_secs(120);

/// The tool that reads the uploaded file as a schema, by its name and what it holds.
fn schema_tool(name: &str, bytes: &[u8]) -> Option<crate::schema_tools::Tool> {
    use crate::schema_tools::Tool;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".xsd") {
        return Some(Tool::Xsd);
    }
    if lower.ends_with(".asn") || lower.ends_with(".asn1") {
        return Some(Tool::Asn1);
    }
    if !(lower.ends_with(".json") || lower.ends_with(".yaml") || lower.ends_with(".yml")) {
        return None;
    }
    match schema(bytes)?.get("kind")?.as_str()? {
        "openapi" => Some(Tool::OpenApi),
        "json-schema" => Some(Tool::JsonSchema),
        _ => None,
    }
}

/// A temporary folder, removed when dropped.
struct Folder(std::path::PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_folder() -> Result<Folder, HttpError> {
    let dir = std::env::temp_dir().join(format!("tripletrail-schema-upload-{}", random_id()?));
    std::fs::create_dir(&dir).map_err(|e| HttpError(500, e.to_string()))?;
    Ok(Folder(dir))
}

fn schema(bytes: &[u8]) -> Option<serde_json::Value> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(64 << 10)]);
    let quoted = |after: &str| -> Option<String> {
        let rest = after.trim_start().strip_prefix(['=', ':'])?.trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let rest = &rest[1..];
        Some(rest[..rest.find(quote)?].trim().to_owned())
    };
    for key in ["noNamespaceSchemaLocation", "schemaLocation"] {
        if let Some(at) = head.find(&format!(":{key}"))
            && let Some(v) = quoted(&head[at + key.len() + 1..])
        {
            // schemaLocation is pairs of namespace and location: the location is the last.
            let location = v.split_whitespace().last().unwrap_or_default().to_owned();
            return Some(serde_json::json!({ "kind": "xsd", "location": location }));
        }
    }
    if let Some(at) = head.find("\"$schema\"")
        && let Some(v) = quoted(&head[at + 9..])
    {
        return Some(serde_json::json!({ "kind": "json-schema", "location": v }));
    }
    let start = head.trim_start_matches('\u{feff}').trim_start();
    // Its first 200 bytes, cut at a character's boundary.
    let mut cut = start.len().min(200);
    while !start.is_char_boundary(cut) {
        cut -= 1;
    }
    let first = &start[..cut];
    if start.starts_with("openapi:")
        || start.starts_with("swagger:")
        || (start.starts_with('{')
            && (first.contains("\"openapi\"") || first.contains("\"swagger\"")))
    {
        return Some(serde_json::json!({ "kind": "openapi", "location": null }));
    }
    None
}

#[cfg(test)]
mod tests {
    /// #1733: the separator of a CSV file is what its header has most of, outside quotes.
    #[test]
    fn the_header_tells_the_separator() {
        let of = |text: &str, tab| super::csv_options(text.as_bytes(), tab);
        let plain = "csv.headers=true";
        assert_eq!(
            of("Code;Naam;Km\nS1;Ulberg;1,5\n", false),
            "csv.headers=true,csv.delimiter=;"
        );
        assert_eq!(
            of("code\tname\r\nS1\tUlberg", false),
            "csv.headers=true,csv.delimiter=%09"
        );
        assert_eq!(of("code,name\nS1,a;b;c;d\n", false), plain);
        assert_eq!(of("code,\"name; or; label\",km\n", false), plain);
        assert_eq!(of("\"a\nb;c;d\",e\n", false), plain);
        assert_eq!(of("code\n1;2\n", false), plain);
        assert_eq!(of("code\tname, in full, as written\n", true), plain);
        assert_eq!(
            of("code,name\n", true),
            "csv.headers=true,csv.delimiter=%2C"
        );
    }

    #[test]
    fn a_query_naming_the_file_reads_the_upload() {
        let q = "SERVICE <x-sparql-anything:location=a.csv,csv.headers=true> {} \
                 SERVICE <x-sparql-anything:location=a.csv> {} \
                 SERVICE <x-sparql-anything:from-archive=a.csv,location=x.csv> {} \
                 SERVICE <x-sparql-anything:location=a.csv.bak> {} \
                 SERVICE <x-sparql-anything:location=upload:a.csv> {}";
        assert_eq!(
            super::reads_upload(q, "a.csv"),
            "SERVICE <x-sparql-anything:location=upload:a.csv,csv.headers=true> {} \
             SERVICE <x-sparql-anything:location=upload:a.csv> {} \
             SERVICE <x-sparql-anything:from-archive=upload:a.csv,location=x.csv> {} \
             SERVICE <x-sparql-anything:location=a.csv.bak> {} \
             SERVICE <x-sparql-anything:location=upload:a.csv> {}"
        );
    }
}
