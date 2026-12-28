//! `/{ds}/api`: a JSON-LD REST API generated from the shapes the `rest-api` reader reads
//! (#143), the generated ones when the dataset has none of its own.
//!
//! - `GET /{ds}/api/v1`: the datasets, one per node shape with a target class.
//! - `GET /{ds}/api/v1/{dataset}`: a page of its records, filtered by `?{key}=value`, `q`
//!   (text in the label) and `bbox` (CRS84, when the shape has a geometry).
//! - `GET /{ds}/api/v1/{dataset}/{id}`: one record; `id` is the percent-encoded IRI.
//! - `GET /{ds}/api/openapi.json` (and `.yaml`): an OpenAPI 3.1 definition of the same.
//! - `POST /{ds}/api/batch`: many records written in one transaction (see [`batch`]).
//! - `POST /{ds}/api/import`: the rows of a CSV file as records (see [`import`]).
//!
//! A record has a key per property shape: `tts:key`, else the predicate's local name (see
//! [`property_keys`]). `sh:maxCount 1` gives one value,
//! otherwise a list; an IRI of a class that is a dataset a reference (`id`, `type`,
//! `label`); `rdf:langString` a language map; numbers and booleans JSON's own. Its
//! `@context` maps the keys back to the predicates (`@reverse` for an inverse path), so the
//! JSON is RDF. Records are written with `POST`, `PUT`, `PATCH` and `DELETE` (see
//! [`write`]).

mod batch;
mod by_time;
pub(crate) mod graphql;
mod import;
mod import_geometry;
pub(crate) mod kept;
mod refused;
pub(crate) mod search;
mod sentence;
mod shown;
pub(crate) mod write;
pub(crate) mod write_graphs;
pub(crate) use batch::{batch, batch_with};
pub(crate) use import::import;
pub(crate) use import_geometry::misplaced;
pub(crate) use write::{
    GeometryEdit, Method as WriteMethod, Request as WriteRequest, VIOLATIONS, flagged_write,
    percent_encode, write,
};

use crate::View;
use crate::admin::Entry;
use crate::api_security::Security;
use crate::ogc::{
    local_name, number, percent_decode, property_schema, run, sparql_path, subject, value,
};
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tripletrail::oxigraph::model::{
    Graph, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef,
};
use tripletrail::shapes::{Reader, common_datatype, datatypes_of};
use tripletrail::text::folded;

const SH: &str = "http://www.w3.org/ns/shacl#";
const TTS: &str = "http://w3id.org/tripletrail/shapes#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";
const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const JSON_LD: &str = "application/ld+json";
const JSON: &str = "application/json";
const GEOJSON: &str = "application/geo+json";
const CSV: &str = "text/csv; charset=utf-8";
const OPENAPI: &str = "application/vnd.oai.openapi+json;version=3.1";
const OPENAPI_YAML: &str = "application/vnd.oai.openapi;version=3.1";
const DEFAULT_LIMIT: usize = 100;
const MAX_LIMIT: usize = 10_000;
/// Values a record gives of one key at most; `truncated` says how many it has.
const MAX_VALUES: usize = 1_000;
/// Values one answer gives at most; a page that has more is refused (413).
const MAX_PAGE_VALUES: u64 = 200_000;
/// The records whose values are counted first (#884): when they have so many that the page
/// would have more than one and a half times [`MAX_PAGE_VALUES`] at the same rate, it is
/// refused at once.
const SAMPLE_RECORDS: usize = 100;
/// The records counted at a time after the sample, so a page past the cap is refused once
/// its values counted pass it, not after all of them are counted.
const COUNT_CHUNK: usize = 1_000;
/// Parameters of a list of records; any other is a key to filter on.
const LIST_PARAMS: &[&str] = &["f", "limit", "offset", "q", "bbox", "timeout"];
/// Keys a record uses itself: a property shape with one of them gets a `_` after it.
/// How deep embedded objects go: a record's values, and their values.
const EMBED_DEPTH: usize = 2;
const RESERVED: &[&str] = &["id", "type", "truncated", "@context"];

/// A dataset of the API: a node shape with a target class.
#[derive(Clone)]
pub(crate) struct ApiSet {
    slug: String,
    /// The name it had up to 1.0.0-rc.1, `work-order` for `WorkOrder` (#2008): it still answers
    /// to it, and nothing lists it.
    was: Option<String>,
    /// The node shape.
    node: Term,
    class: NamedNode,
    title: String,
    description: Option<String>,
    /// `tts:labelPath`, in SPARQL.
    label: Option<String>,
    /// The geometry ways (see [`crate::geometry_ways`]): what `bbox` filters on.
    pub(crate) geometry: Option<crate::geometry_ways::Ways>,
    instances: Option<u64>,
    /// `tts:iriTemplate` (#82): how a new record's IRI is made, with `{uuid}` and `{key}`.
    iri_template: Option<String>,
    fields: Vec<Field>,
    /// Whether its node shape is of a set with `tts:mostSpecificOnly` (#448).
    most_specific: bool,
    /// The classes of the other datasets, proper subclasses of this one's, whose instances it
    /// leaves out (#534): empty but for a dataset of such a set.
    excludes: Vec<NamedNode>,
}

impl ApiSet {
    /// The pattern that binds `f` (a variable or an IRI) to the dataset's records: the same
    /// membership as the map's and the OGC API's ([`crate::ogc::members_of`]).
    fn members(&self, f: &str) -> String {
        crate::ogc::members_of(f, &self.class, &self.excludes)
    }
}

/// A key of a record: a property shape.
#[derive(Clone)]
struct Field {
    key: String,
    /// The path, in SPARQL.
    path: String,
    /// The predicate when the path is one, or its inverse (`true`); else the key is left
    /// out of the `@context`.
    predicate: Option<(NamedNode, bool)>,
    /// `sh:maxCount 1`.
    single: bool,
    /// `sh:minCount` of 1 or more (#82), in a shape that is not generated (#576): a key a
    /// write that leaves it out is flagged for.
    required: bool,
    /// Its property shape is a generated one: records of the class have the key.
    generated: bool,
    /// `tts:inferred`: every value the data has is a kept entailment's (#1773).
    inferred: bool,
    datatype: Option<NamedNode>,
    /// Values are IRIs (`sh:nodeKind sh:IRI` or `sh:class`).
    iri: bool,
    /// `sh:class`.
    class: Option<NamedNode>,
    /// The datatypes of a number (#1715) or a date (#1839) whose values are of several, the
    /// narrowest first; `datatype` is then the one that says what they are. Empty for any other
    /// key.
    several: Vec<NamedNode>,
    /// Its names by language ([`crate::ogc::names_of`]); the schema's title is the first.
    names: Vec<(Option<String>, String)>,
    /// The JSON Schema of one value.
    schema: Value,
    /// `sh:in` of a shape that is not generated (#2019): the values a write is flagged for
    /// leaving. Empty when there is no such list.
    allowed: Vec<Term>,
    /// The keys of the values' node shape: blank nodes, and IRIs that are no dataset's
    /// records, are embedded objects with these keys.
    embed: Option<Arc<Vec<Field>>>,
    /// What its property shape asks of the values, for the messages of a refused write (#2244).
    asks: Vec<(&'static str, Vec<Term>)>,
}

impl Field {
    /// Whether its values are dates of several precisions: with and without a time (#1839), or
    /// years and months too (#2056).
    fn dates_and_times(&self) -> bool {
        crate::ogc::mixed_dates(&self.several)
    }

    fn lang(&self) -> bool {
        self.datatype
            .as_ref()
            .is_some_and(|d| d.as_str() == LANG_STRING)
    }

    /// Its name for a reader of `lang` (#1736), else its key.
    fn title(&self, lang: &str) -> &str {
        crate::ogc::name_for(&self.names, lang)
            .or_else(|| self.schema.get("title")?.as_str())
            .unwrap_or(&self.key)
    }
}

type Sets = Arc<Vec<ApiSet>>;
/// The datasets of one dataset per (grants' fingerprint, reader, profiles asked, #1367), with
/// the data version they were made for; kept on the dataset's entry (#1445).
pub(crate) type SetCache = HashMap<SetKey, (crate::ogc::DataVersion, Sets)>;
/// A grants' fingerprint, a reader and the profiles asked: what a dataset's kept datasets are
/// made for, besides the data version.
pub(crate) type SetKey = (Option<u64>, &'static str, Vec<String>);
/// Sets of grants whose datasets are kept, per dataset.
const SETS_KEPT: usize = 64;
/// The refreshes of a dataset's kept datasets that run at once (#1466). Past it a request makes
/// its own, as before: each refresh reads the dataset's profile on a thread outside the
/// request pool, and callers with many views or profiles would start one each.
const REFRESHES: usize = 4;

/// Roughly the heap bytes of a dataset's kept datasets (`readerCaches`, #1445).
pub(crate) fn sets_bytes(cache: &SetCache) -> usize {
    cache
        .iter()
        .map(|((_, _, profiles), (_, sets))| {
            64 + profiles.iter().map(String::capacity).sum::<usize>() + sets_heap(sets)
        })
        .sum()
}

/// Roughly the heap bytes of `sets`: each dataset with its keys and their JSON Schemas.
fn sets_heap(sets: &[ApiSet]) -> usize {
    sets.iter()
        .map(|s| {
            size_of::<ApiSet>()
                + s.slug.capacity()
                + s.was.as_ref().map_or(0, String::capacity)
                + s.title.capacity()
                + s.class.as_str().len()
                + s.label.as_ref().map_or(0, String::capacity)
                + s.description.as_ref().map_or(0, String::capacity)
                + s.excludes
                    .iter()
                    .map(|c| c.as_str().len() + 24)
                    .sum::<usize>()
                + s.fields.iter().map(field_heap).sum::<usize>()
        })
        .sum()
}

/// An IRI, or a literal's text.
fn term_text(t: &Term) -> &str {
    match t {
        Term::NamedNode(n) => n.as_str(),
        Term::Literal(l) => l.value(),
        _ => "",
    }
}

fn field_heap(f: &Field) -> usize {
    size_of::<Field>()
        + f.key.capacity()
        + f.path.capacity()
        + crate::memory::json_bytes(&f.schema)
        + f.allowed
            .iter()
            .chain(f.asks.iter().flat_map(|(_, terms)| terms))
            .map(|t| size_of::<Term>() + term_text(t).len())
            .sum::<usize>()
        + f.embed
            .as_ref()
            .map_or(0, |e| e.iter().map(field_heap).sum())
}

/// Answers `GET /{ds}/api/{rest}`; `base` is the absolute URL of `/{ds}/api`. `view`: the
/// graphs and rows the caller may read, when not all (#203); everything is read from those.
/// `accept`: the client's `Accept` media types, best first; `f` wins over them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn route(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    accept: &[String],
    security: Security,
) -> Result<Reply, HttpError> {
    let only = |allowed: &[&str]| -> Result<(), HttpError> {
        match params
            .0
            .iter()
            // `preview` (a preview's shapes) is read for every resource, by `PreviewScope`.
            .find(|(n, _)| n != "preview" && !allowed.contains(&n.as_str()))
        {
            Some((name, _)) => Err(HttpError::bad_request(format!(
                "Unknown parameter {name}: this resource takes {}",
                allowed.join(", ")
            ))),
            None => Ok(()),
        }
    };
    // JSON-LD unless `f` asks for another.
    let format = match params.get("f") {
        None => accept
            .iter()
            .find_map(|t| match t.as_str() {
                "application/ld+json" => Some(Format::LinkedData),
                "application/json" => Some(Format::Json),
                "application/geo+json" => Some(Format::GeoJson),
                "text/csv" => Some(Format::Csv),
                _ => None,
            })
            .unwrap_or(Format::LinkedData),
        Some("jsonld") => Format::LinkedData,
        Some("json") => Format::Json,
        Some("geojson") => Format::GeoJson,
        Some("csv") => Format::Csv,
        Some(f) => {
            return Err(HttpError(
                406,
                format!("Unsupported format {f}: one of jsonld, json, geojson, csv"),
            ));
        }
    };
    let linked = format == Format::LinkedData;
    match rest {
        [] | ["v1"] => {
            only(&["f"])?;
            let sets = sets(state, entry, view)?;
            let counts = search::rest_counts(state, entry, view, &sets)?;
            Ok(reply(
                false,
                &index(base, &sets, &counts, state.options.ui, state.options.tools),
            ))
        }
        ["openapi.json"] => {
            only(&[])?;
            let sets = sets(state, entry, view)?;
            Ok(Reply::bytes(
                200,
                OPENAPI,
                openapi(entry, base, &sets, security)
                    .to_string()
                    .into_bytes(),
            ))
        }
        ["openapi.yaml"] => {
            only(&[])?;
            let sets = sets(state, entry, view)?;
            let mut out = String::new();
            yaml_rust2::YamlEmitter::new(&mut out)
                .dump(&yaml(&openapi(entry, base, &sets, security)))
                .map_err(|e| HttpError(500, format!("Writing the YAML failed: {e:?}")))?;
            out.push('\n');
            Ok(Reply::bytes(200, OPENAPI_YAML, out.into_bytes()))
        }
        ["v1", slug] => {
            let (sets, _) = kept::record_sets(state, entry, view)?;
            let set = find(&sets, slug)?;
            let mut allowed = LIST_PARAMS.to_vec();
            allowed.extend(set.fields.iter().map(|f| f.key.as_str()));
            only(&allowed)?;
            let mut body = list(entry, &sets, set, params, None, base, timeout, view, linked)?;
            match format {
                Format::LinkedData | Format::Json => Ok(reply(linked, &body)),
                Format::GeoJson => {
                    let records = take_records(&mut body);
                    let mut collection = json!({ "type": "FeatureCollection", "features": features(entry, set, records, timeout, view)? });
                    for link in ["next", "prev"] {
                        if let Some(url) = body.get(link) {
                            collection[link] = url.clone();
                        }
                    }
                    Ok(Reply::bytes(
                        200,
                        GEOJSON,
                        collection.to_string().into_bytes(),
                    ))
                }
                Format::Csv => {
                    let records = take_records(&mut body);
                    let mut reply = Reply::bytes(200, CSV, csv(set, &records).into_bytes());
                    let links: Vec<String> = ["next", "prev"]
                        .iter()
                        .filter_map(|rel| {
                            Some(format!("<{}>; rel=\"{rel}\"", body.get(*rel)?.as_str()?))
                        })
                        .collect();
                    if !links.is_empty() {
                        reply.headers.push(("Link", links.join(", ")));
                    }
                    Ok(reply)
                }
            }
        }
        // The id is the percent-encoded IRI, its slashes too: the router drops empty path
        // segments, so `http://…` unencoded would lose a slash.
        ["v1", slug, id] => {
            only(&["f", "timeout"])?;
            let (sets, _) = kept::record_sets(state, entry, view)?;
            let set = find(&sets, slug)?;
            let iri = percent_decode(id)
                .and_then(|s| NamedNode::new(s).ok())
                .ok_or_else(|| HttpError(404, format!("No record {id}")))?;
            let is = format!(
                "SELECT ?f WHERE {{ VALUES ?f {{ {iri} }} {} }}",
                set.members("?f")
            );
            if run(entry, &is, timeout, view)?.is_empty() {
                return Err(HttpError(
                    404,
                    format!("No record {} in {slug}", iri.as_str()),
                ));
            }
            let mut records = records(entry, &sets, set, &[iri], None, timeout, view)?;
            match format {
                Format::GeoJson => {
                    let feature = features(entry, set, records, timeout, view)?
                        .pop()
                        .ok_or_else(|| crate::internal("a record without its feature"))?;
                    return Ok(Reply::bytes(200, GEOJSON, feature.to_string().into_bytes()));
                }
                Format::Csv => {
                    return Ok(Reply::bytes(200, CSV, csv(set, &records).into_bytes()));
                }
                _ => {}
            }
            let mut record = records
                .pop()
                .ok_or_else(|| crate::internal("a record not read back"))?;
            let tag = record_tag(&sets, set, &record);
            if linked && let Value::Object(map) = &mut record {
                let mut out = Map::new();
                out.insert("@context".into(), context(&sets, set));
                out.append(map);
                record = Value::Object(out);
            }
            let mut reply = reply(linked, &record);
            // A strong tag is of one representation: plain JSON gets its own.
            reply
                .headers
                .push(("ETag", if linked { tag } else { plain_tag(&tag) }));
            // Its references' labels are in the reader's language.
            reply.headers.push(("Vary", "Accept-Language".to_owned()));
            Ok(reply)
        }
        _ => Err(HttpError(404, "Not found".to_owned())),
    }
}

/// A record's `ETag`: from its keys' values, so it changes when any of them does, and a
/// write with `If-Match` is refused once the record changed since it was read. The labels of
/// its references are the reader's (#1775), so a record that shows any has a second part made
/// from all it shows, which [`tag_matches`] leaves aside: another reader's tag of the same
/// record will do.
fn record_tag(sets: &[ApiSet], set: &ApiSet, record: &Value) -> String {
    use sha2::{Digest, Sha256};
    let hex = |v: &Value| -> String {
        let digest = Sha256::digest(v.to_string().as_bytes());
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    };
    let mut bare = record.clone();
    if drop_labels(sets, &set.fields, &mut bare) {
        format!("\"{}.{}\"", hex(&bare), hex(record))
    } else {
        format!("\"{}\"", hex(record))
    }
}

/// Takes the labels of the references out of `object`, whose keys are `fields`; whether it had
/// any. A key `label` of an embedded object is a value, and stays.
fn drop_labels(sets: &[ApiSet], fields: &[Field], object: &mut Value) -> bool {
    let mut any = false;
    for f in fields {
        let refers = f.iri && reference(sets, f).is_some();
        let values = match object.get_mut(&f.key) {
            Some(Value::Array(values)) => values.iter_mut().collect(),
            Some(v) => vec![v],
            None => continue,
        };
        for v in values {
            // With a target dataset, an IRI is a reference; what is embedded has no `id`.
            if refers && v.get("id").is_some() {
                any |= v
                    .as_object_mut()
                    .is_some_and(|m| m.remove("label").is_some());
            } else if let Some(keys) = &f.embed {
                any |= drop_labels(sets, keys, v);
            }
        }
    }
    any
}

/// The `ETag` of a record as plain JSON (`f=json`), from its JSON-LD one.
fn plain_tag(tag: &str) -> String {
    format!("{}-json\"", tag.trim_end_matches('"'))
}

/// Whether `wanted`, one tag of an `If-Match`, is of the record as `tag` ([`record_tag`]) says
/// it is now, in any format and with any reader's labels.
fn tag_matches(wanted: &str, tag: &str) -> bool {
    fn values(tag: &str) -> Option<&str> {
        let tag = tag.strip_prefix('"')?.strip_suffix('"')?;
        let tag = tag.strip_suffix("-json").unwrap_or(tag);
        Some(tag.split_once('.').map_or(tag, |(values, _)| values))
    }
    values(wanted).is_some_and(|w| values(tag) == Some(w))
}

/// What an answer is written as (`f`).
#[derive(Clone, Copy, PartialEq)]
enum Format {
    LinkedData,
    Json,
    GeoJson,
    Csv,
}

fn take_records(body: &mut Value) -> Vec<Value> {
    match body.get_mut("records").map(Value::take) {
        Some(Value::Array(records)) => records,
        _ => Vec::new(),
    }
}

/// The records as GeoJSON features: the geometry is the value of the dataset's geometry
/// path (several as a collection), the rest of the record its properties.
fn features(
    entry: &Entry,
    set: &ApiSet,
    records: Vec<Value>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<Value>, HttpError> {
    let Some(ways) = &set.geometry else {
        return Err(HttpError::bad_request(format!(
            "{} has no geometry: its shape has no tts:geometry",
            set.slug
        )));
    };
    let ids: Vec<String> = records
        .iter()
        .filter_map(|r| Some(format!("<{}>", r.get("id")?.as_str()?)))
        .collect();
    let mut found: HashMap<String, Vec<Term>> = HashMap::new();
    if !ids.is_empty() {
        let query = format!(
            "SELECT DISTINCT ?f ?w WHERE {{ VALUES ?f {{ {} }} {} }}",
            ids.join(" "),
            ways.only("?f", &ids).pattern("?f", "?w")
        );
        for row in run(entry, &query, timeout, view)? {
            if let (Some(Term::NamedNode(f)), Some(w @ Term::Literal(_))) = (&row[0], &row[1]) {
                found
                    .entry(f.as_str().to_owned())
                    .or_default()
                    .push(w.clone());
            }
        }
    }
    Ok(records
        .into_iter()
        .map(|mut record| {
            let id = record
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let geoms: Vec<_> = found
                .remove(&id)
                .unwrap_or_default()
                .iter()
                .filter_map(tripletrail::geo::parse_wkt_literal)
                .collect();
            let mut parts: Vec<Value> = if let [one] = &geoms[..] {
                tripletrail::geo::as_geojson_value(one, None)
                    .into_iter()
                    .collect()
            } else {
                let mut texts: Vec<_> = geoms
                    .iter()
                    .filter_map(|g| tripletrail::geo::as_geojson(g))
                    .collect();
                texts.sort();
                texts.dedup();
                texts
                    .iter()
                    .filter_map(|t| serde_json::from_str(t).ok())
                    .collect()
            };
            let geometry = match parts.len() {
                0 => Value::Null,
                1 => parts.swap_remove(0),
                _ => json!({ "type": "GeometryCollection", "geometries": parts }),
            };
            if let Value::Object(map) = &mut record {
                map.remove("id");
            }
            json!({ "type": "Feature", "id": id, "geometry": geometry, "properties": record })
        })
        .collect())
}

/// The records as CSV: a column per key, `id` first. Several values are joined with ` | `,
/// a reference is its IRI, and a language string is `text@lang`.
fn csv(set: &ApiSet, records: &[Value]) -> String {
    fn text(value: &Value, lang: bool) -> Vec<String> {
        match value {
            Value::Null => Vec::new(),
            Value::String(s) => vec![s.clone()],
            Value::Array(values) => values.iter().flat_map(|v| text(v, lang)).collect(),
            Value::Object(map) if map.contains_key("id") => text(&map["id"], false),
            // An embedded blank node: its keys, as JSON.
            Value::Object(map) if !lang => vec![Value::Object(map.clone()).to_string()],
            Value::Object(map) => map
                .iter()
                .flat_map(|(lang, v)| {
                    text(v, false).into_iter().map(move |t| {
                        if lang == "@none" {
                            t
                        } else {
                            format!("{t}@{lang}")
                        }
                    })
                })
                .collect(),
            other => vec![other.to_string()],
        }
    }
    fn cell(out: &mut String, value: &str) {
        // A spreadsheet would run a cell that starts like a formula: such text gets a `'`
        // before it, numbers stay as they are.
        let formula =
            value.starts_with(['=', '+', '-', '@', '\t', '\r']) && value.parse::<f64>().is_err();
        let quoted;
        let value = if formula {
            quoted = format!("'{value}");
            quoted.as_str()
        } else {
            value
        };
        if value.contains([',', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&value.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(value);
        }
    }
    let mut columns: Vec<&str> = vec!["id", "type"];
    columns.extend(set.fields.iter().map(|f| f.key.as_str()));
    let mut out = String::new();
    for (i, column) in columns.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        cell(&mut out, column);
    }
    out.push_str("\r\n");
    for record in records {
        for (i, column) in columns.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let value = record
                .get(*column)
                .map(|v| text(v, i >= 2 && set.fields[i - 2].lang()))
                .unwrap_or_default()
                .join(" | ");
            cell(&mut out, &value);
        }
        out.push_str("\r\n");
    }
    out
}

fn reply(linked: bool, body: &Value) -> Reply {
    Reply::bytes(
        200,
        if linked { JSON_LD } else { JSON },
        body.to_string().into_bytes(),
    )
}

fn find<'a>(sets: &'a [ApiSet], slug: &str) -> Result<&'a ApiSet, HttpError> {
    lookup(sets, slug).ok_or_else(|| HttpError(404, format!("No class {slug}")))
}

/// The dataset `slug` names: by its name, else by the one it had up to 1.0.0-rc.1 (#2008), where
/// no other dataset has that.
fn lookup<'a>(sets: &'a [ApiSet], slug: &str) -> Option<&'a ApiSet> {
    sets.iter()
        .find(|s| s.slug == slug)
        .or_else(|| sets.iter().find(|s| s.was.as_deref() == Some(slug)))
}

/// The dataset that `name` names ([`lookup`]) or that is of the class with that IRI.
fn lookup_class<'a>(sets: &'a [ApiSet], name: &str) -> Option<&'a ApiSet> {
    lookup(sets, name).or_else(|| sets.iter().find(|s| s.class.as_str() == name))
}

/// A key of a REST dataset, as the OGC API's writes map a feature's properties onto it (#1087).
pub(crate) struct WriteKey {
    pub(crate) key: String,
    /// The path, in SPARQL: a feature's property of the same path is this key.
    pub(crate) path: String,
    /// Whether a write may change it: its path is one predicate or the inverse of one.
    pub(crate) writable: bool,
    /// Its values are `rdf:langString`s, written as `{"language": "text"}`.
    pub(crate) lang: bool,
}

/// The slug and keys of the REST dataset of `class`, when the REST API has one.
pub(crate) fn write_keys(
    state: &State,
    entry: &Entry,
    view: &View,
    class: &NamedNode,
) -> Result<Option<(String, Vec<WriteKey>)>, HttpError> {
    let sets = sets(state, entry, view)?;
    Ok(sets.iter().find(|s| &s.class == class).map(|s| {
        let keys = s
            .fields
            .iter()
            .map(|f| WriteKey {
                key: f.key.clone(),
                path: f.path.clone(),
                writable: f.predicate.is_some(),
                lang: f.lang(),
            })
            .collect();
        (s.slug.clone(), keys)
    }))
}

/// `/{ds}/api/v1`: the datasets, each with the number of its records.
fn index(base: &str, sets: &[ApiSet], counts: &[Option<u64>], ui: bool, tools: bool) -> Value {
    let datasets: Vec<Value> = sets
        .iter()
        .zip(counts)
        .map(|(s, count)| {
            let mut d = json!({
                "id": s.slug,
                "title": s.title,
                "class": s.class.as_str(),
                "href": format!("{base}/v1/{}", s.slug),
            });
            if let Some(description) = &s.description {
                d["description"] = description.as_str().into();
            }
            if let Some(n) = count {
                d["count"] = (*n).into();
            }
            d
        })
        .collect();
    let mut out = json!({ "openapi": format!("{base}/openapi.json"), "datasets": datasets });
    if let Some((origin, ds)) = base.strip_suffix("/api").and_then(|b| b.rsplit_once('/')) {
        out["graphql"] = format!("{origin}/{ds}/graphql").into();
        // The API and GraphQL pages of the web UI, when the server has one; the tools app's
        // (#1489, #1493) when it has only that.
        if ui {
            out["docs"] = format!("{origin}/$/ui/api/{ds}").into();
            out["playground"] = format!("{origin}/$/ui/graphql/{ds}").into();
        } else if tools {
            out["docs"] = format!("{origin}/~/{ds}/api").into();
            out["playground"] = format!("{origin}/~/{ds}/graphql").into();
        }
    }
    out
}

thread_local! {
    /// The shape files of a preview (`POST /{ds}/tiles/preview`) that this thread's request
    /// reads in place of the dataset's own, set for the request by [`PreviewScope`].
    static PREVIEW: std::cell::RefCell<Option<Arc<Vec<tripletrail::shapes::SetFile>>>> =
        const { std::cell::RefCell::new(None) };
}

/// While it lives, the REST API, search and GraphQL of this thread's request read a preview's
/// shapes (`preview=<id>` on the request): made with [`PreviewScope::of`], ended when dropped.
pub(crate) struct PreviewScope(());

impl PreviewScope {
    /// The scope of `params`' `preview=` for `entry`, if it has one; an unknown or expired id
    /// is a 404.
    pub(crate) fn of(entry: &Entry, params: &Params) -> Result<Option<Self>, HttpError> {
        let Some(id) = params.get("preview") else {
            return Ok(None);
        };
        let files = crate::tiles::preview_files(entry, id)?;
        PREVIEW.with(|p| *p.borrow_mut() = Some(Arc::new(files)));
        Ok(Some(Self(())))
    }
}

impl Drop for PreviewScope {
    fn drop(&mut self) {
        PREVIEW.with(|p| *p.borrow_mut() = None);
    }
}

/// The datasets the `rest-api` reader reads, that `view` sees; kept until the data or the
/// shapes change.
fn sets(state: &State, entry: &Entry, view: &View) -> Result<Sets, HttpError> {
    sets_for(state, entry, view, Reader::RestApi)
}

/// The datasets of `reader`'s projection of the shapes (the REST API's, or GraphQL's).
fn sets_for(state: &State, entry: &Entry, view: &View, reader: Reader) -> Result<Sets, HttpError> {
    // A preview's shapes, made each time: a preview is looked at, not served at volume.
    if let Some(files) = PREVIEW.with(|p| p.borrow().clone()) {
        let shapes = crate::shapes::projected_with(state, entry, reader, view, &files)?;
        let mut sets = make_sets(&shapes, &Graph::new());
        file_most_specific(state, entry, view, &shapes, &mut sets)?;
        return Ok(Arc::new(sets));
    }
    let version = crate::ogc::data_version_for(state, entry, view);
    let profiles = crate::shapes::asked_profiles(reader)
        .into_iter()
        .map(NamedNode::into_string)
        .collect();
    let key = (view.fingerprint(), reader.name(), profiles);
    if let Some(version) = version
        && let Some((made_for, sets)) = entry
            .readers
            .sets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        && *made_for == version
    {
        return Ok(Arc::clone(sets));
    }
    // Kept for every request: not stopped with this one.
    let _outside = crate::stop::enter(None);
    let view = &View {
        stop: None,
        turns: false,
        ..view.clone()
    };
    let shapes = crate::shapes::projected(state, entry, reader, view)?;
    if reader == Reader::Search && view.fingerprint().is_none() {
        crate::ogc::index_text_facets(state, entry);
    }
    let declared = crate::shapes::declared(state, entry, reader)?.unwrap_or_default();
    let mut sets = make_sets(&shapes, &declared);
    leave_out_inferred(entry, view, &mut sets);
    file_most_specific(state, entry, view, &shapes, &mut sets)?;
    let sets = Arc::new(sets);
    if let Some(version) = version {
        let mut cache = entry.readers.sets.lock().unwrap_or_else(|e| e.into_inner());
        // Never over newer ones: a refresh (#1466) may end after a request made those.
        if cache
            .get(&key)
            .is_some_and(|(kept, _)| kept.1 == version.1 && kept.0 > version.0)
        {
            return Ok(sets);
        }
        if cache.len() >= SETS_KEPT && !cache.contains_key(&key) {
            cache.clear();
        }
        cache.insert(key, (version, Arc::clone(&sets)));
    }
    Ok(sets)
}

/// The datasets of `reader` that `view` sees, as [`sets_for`] makes them, except after a write
/// (#1466): while the shapes are the same and only the store generation moved, new ones are
/// made on a thread, one at a time per key and [`REFRESHES`] per dataset, and the request waits
/// for them until `until`; past it, the ones kept from before the write answer. For lists that may lag a write by a moment,
/// such as the Search API's classes: making them again reads the whole dataset's profile
/// (seconds on a large one), which a request after each write of a dataset that is written to
/// often would otherwise wait for; a small dataset's are made well before `until`.
pub(crate) fn sets_kept_or_fresh(
    state: &Arc<State>,
    entry: &Arc<Entry>,
    view: &View,
    reader: Reader,
    until: std::time::Instant,
) -> Result<Sets, HttpError> {
    let version = crate::ogc::data_version_for(state, entry, view);
    if !view.may_lag() {
        return sets_for(state, entry, view, reader);
    }
    let previewing = PREVIEW.with(|p| p.borrow().is_some());
    let profiles: Vec<NamedNode> = crate::shapes::asked_profiles(reader);
    let key = (
        view.fingerprint(),
        reader.name(),
        profiles.iter().map(|p| p.as_str().to_owned()).collect(),
    );
    let kept = version.filter(|_| !previewing).and_then(|version| {
        let cache = entry.readers.sets.lock().unwrap_or_else(|e| e.into_inner());
        let (made_for, sets) = cache.get(&key)?;
        (made_for.1 == version.1 && made_for.0 < version.0).then(|| Arc::clone(sets))
    });
    let Some(kept) = kept else {
        return sets_for(state, entry, view, reader);
    };
    let started = {
        let mut refreshing = entry
            .readers
            .refreshing
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !refreshing.contains(&key) && refreshing.len() >= REFRESHES {
            drop(refreshing);
            return sets_for(state, entry, view, reader);
        }
        refreshing.insert(key.clone())
    };
    if started {
        // For every request: not stopped with this one.
        let (state, entry, view) = (Arc::clone(state), Arc::clone(entry), view.detached());
        let mine = key.clone();
        std::thread::spawn(move || {
            // Done, failed or panicked, the refresh is over: a key left behind would keep
            // the next write's refresh from starting.
            struct Over(Arc<Entry>, SetKey);
            impl Drop for Over {
                fn drop(&mut self) {
                    self.0
                        .readers
                        .refreshing
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&self.1);
                }
            }
            let _over = Over(Arc::clone(&entry), mine);
            let _profiles = crate::shapes::ProfileScope::of_checked(profiles);
            // Kept by `sets_for` for the version it read first: a write meanwhile leaves them
            // out of date, and the next request starts another refresh.
            let _ = sets_for(&state, &entry, &view, reader);
        });
    }
    let refreshing = || {
        entry
            .readers
            .refreshing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
    };
    while refreshing() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let made = version.and_then(|version| {
        let cache = entry.readers.sets.lock().unwrap_or_else(|e| e.into_inner());
        let (made_for, sets) = cache.get(&key)?;
        (made_for.1 == version.1 && made_for.0 >= version.0).then(|| Arc::clone(sets))
    });
    Ok(made.unwrap_or(kept))
}

/// Leaves out the classes that only a kept entailment gives instances (#2265): without a union
/// default graph no query, list or count sees those, and the class would look as if it lost its
/// records. A class that has a written shape stays.
fn leave_out_inferred(entry: &Entry, view: &View, sets: &mut Vec<ApiSet>) {
    let Some((graph, _)) = entry.engine.kept_entailment() else {
        return;
    };
    if entry.engine.union_default_graph() {
        return;
    }
    let has = |pattern: String| {
        crate::ogc::rows_of(
            &entry.engine,
            &format!("SELECT ?s WHERE {{ {pattern} }} LIMIT 1"),
            view,
        )
        .map(|rows| !rows.is_empty())
    };
    sets.retain(|s| {
        let generated = matches!(&s.node, Term::NamedNode(n)
            if n.as_str().starts_with("urn:tripletrail:shape:"));
        let class = &s.class;
        // Kept when a query fails: it is only then listed as before.
        !generated
            || has(format!("?s a {class}")).unwrap_or(true)
            || !has(format!("GRAPH {graph} {{ ?s a {class} }}")).unwrap_or(false)
    });
}

/// The classes each dataset of a set with `tts:mostSpecificOnly` leaves out (#448, #534):
/// those of the other datasets whose class is a proper subclass of its own, as the map's
/// collections do.
fn file_most_specific(
    state: &State,
    entry: &Entry,
    view: &View,
    shapes: &Graph,
    sets: &mut [ApiSet],
) -> Result<(), HttpError> {
    if !sets.iter().any(|s| s.most_specific) {
        return Ok(());
    }
    let shown: Vec<NamedNode> = sets.iter().map(|s| s.class.clone()).collect();
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    let excluded = crate::ogc::more_specific(entry, view, shapes, &shown, timeout)?;
    for s in sets.iter_mut().filter(|s| s.most_specific) {
        s.excludes = excluded.get(&s.class).cloned().unwrap_or_default();
    }
    Ok(())
}

/// A node shape's name, as the Shapes page names it (#1284): its `rdfs:label`, else its
/// `sh:name`, else its `skos:prefLabel`; a label without a language first. `None` when it has
/// none, and the caller names it by its key.
pub(crate) fn node_title(shapes: &Graph, node: NamedOrBlankNodeRef<'_>) -> Option<String> {
    [
        "http://www.w3.org/2000/01/rdf-schema#label",
        "http://www.w3.org/ns/shacl#name",
        "http://www.w3.org/2004/02/skos/core#prefLabel",
    ]
    .into_iter()
    .find_map(|p| {
        let p = NamedNode::new_unchecked(p);
        let texts: Vec<_> = shapes
            .objects_for_subject_predicate(node, &p)
            .filter_map(|o| match o {
                TermRef::Literal(l) if !l.value().trim().is_empty() => Some(l),
                _ => None,
            })
            .collect();
        texts
            .iter()
            .find(|l| l.language().is_none())
            .or_else(|| texts.iter().find(|l| l.language() == Some("en")))
            .or(texts.first())
            .map(|l| l.value().to_owned())
    })
}

/// The datasets of a projected shape graph: one per node shape with a target class, in slug
/// order; a slug taken twice keeps the first. `declared`: the shapes of the dataset's pack and
/// its own set, which tell what someone wrote of a generated property shape (see
/// [`write::own`]).
fn make_sets(shapes: &Graph, declared: &Graph) -> Vec<ApiSet> {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let tts = |local: &str| NamedNode::new_unchecked(format!("{TTS}{local}"));
    let text = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Option<String> {
        match shapes.object_for_subject_predicate(s, p)? {
            TermRef::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        }
    };
    let targets = crate::class_names::class_names(shapes);
    // The node shape of each target class: the first of them.
    let mut by_class: HashMap<NamedNode, NamedOrBlankNode> = HashMap::new();
    for named in &targets {
        by_class
            .entry(named.class.clone())
            .or_insert_with(|| named.node.clone());
    }
    let mut memo = Embeds::new();
    let mut out: Vec<ApiSet> = Vec::new();
    let mut taken = HashSet::new();
    let mut listed = HashSet::new();
    for named in &targets {
        let (node, class, shared) = (named.node.as_ref(), &named.class, named.shared);
        // A class that has a shape of its own is listed by that one.
        if shared && listed.contains(class) {
            continue;
        }
        let slug = named.name.clone();
        if slug.is_empty()
            || !slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
            || !taken.insert(slug.clone())
        {
            continue;
        }
        listed.insert(class.clone());
        let geometry = crate::geometry_ways::Ways::of(shapes, node);
        let label = shapes
            .object_for_subject_predicate(node, &tts("labelPath"))
            .and_then(|p| sparql_path(shapes, p));
        let fields = fields_of(shapes, declared, &by_class, &mut memo, node, 0);
        out.push(ApiSet {
            node: node.into_owned().into(),
            title: node_title(shapes, node)
                .filter(|_| !shared)
                .unwrap_or_else(|| slug.clone()),
            description: text(node, &sh("description")),
            slug,
            was: None,
            class: class.clone(),
            label,
            geometry,
            instances: text(node, &tts("instances"))
                .filter(|_| !shared)
                .and_then(|n| n.trim().parse().ok()),
            iri_template: text(node, &tts("iriTemplate")),
            fields,
            most_specific: matches!(
                shapes.object_for_subject_predicate(node, &tts("mostSpecificOnly")),
                Some(TermRef::Literal(l)) if l.value() == "true" || l.value() == "1"
            ),
            excludes: Vec::new(),
        });
    }
    // Of several classes or shapes with one name of before, the first had it.
    let mut before = HashSet::new();
    for named in targets.iter().filter(|n| n.own) {
        let was = kebab(local_name(named.class.as_str()));
        if was != named.name
            && !before.contains(&was)
            && let Some(set) = out.iter_mut().find(|s| s.slug == named.name)
            && set.class == named.class
        {
            before.insert(was.clone());
            set.was = Some(was);
        }
    }
    out.sort_by(|a, b| a.slug.cmp(&b.slug));
    out
}

/// The keys of the records of node shape `node` in `shapes`, as the API names them: for the
/// shapes editor's check of `tts:iriTemplate` (#1098).
pub(crate) fn record_keys(shapes: &Graph, node: NamedOrBlankNodeRef<'_>) -> Vec<String> {
    let none = Graph::new();
    fields_of(shapes, &none, &HashMap::new(), &mut HashMap::new(), node, 0)
        .into_iter()
        .map(|f| f.key)
        .collect()
}

/// A property shape of a node shape, for its key.
struct Keyed<'a> {
    shape: NamedOrBlankNodeRef<'a>,
    path_term: TermRef<'a>,
    /// The path, in SPARQL.
    path: String,
    /// Its `tts:key`.
    explicit: Option<String>,
}

/// The keys of a node shape's property shapes: each with its index in `properties`, in their
/// order. The same shapes give the same keys at every load, and a property shape without
/// `tts:key` takes no key from another, so adding one changes no key (#1753, #1755):
///
/// 1. `tts:key`, which every generated property shape has; the first of a key wins.
/// 2. Without it, a property shape of a path that has a key already adds none.
/// 3. For a property, its key in the generated shapes ([`tripletrail::shapes::property_key`]).
/// 4. For the inverse of a property, that with `_inverse` (#1735).
/// 5. For another path, its `sh:name` in lower camel case, else the key of its last step.
///
/// A property shape whose path and name give no key that is free is left out.
fn property_keys(shapes: &Graph, properties: &[Keyed<'_>]) -> Vec<(usize, String)> {
    let free = |mut key: String| {
        while RESERVED.contains(&key.as_str()) || LIST_PARAMS.contains(&key.as_str()) {
            key.push('_');
        }
        key
    };
    let mut taken: HashSet<String> = HashSet::new();
    let mut paths: HashSet<&str> = HashSet::new();
    let mut out: Vec<(usize, String)> = Vec::new();
    for (at, p) in properties.iter().enumerate() {
        if let Some(key) = &p.explicit {
            let key = free(key.clone());
            if taken.insert(key.clone()) {
                paths.insert(&p.path);
                out.push((at, key));
            }
        }
    }
    // Properties before their inverses, and those before other paths, whatever `sh:order` says.
    let rank = |t: TermRef<'_>| match t {
        TermRef::NamedNode(_) => 0,
        t if inverse_of(shapes, t).is_some() => 1,
        _ => 2,
    };
    for wanted in 0..3 {
        for (at, p) in properties.iter().enumerate() {
            if p.explicit.is_some()
                || rank(p.path_term) != wanted
                || paths.contains(p.path.as_str())
            {
                continue;
            }
            let name = (wanted == 2)
                .then(|| shape_name(shapes, p.shape))
                .flatten()
                .map(|n| camel(&n))
                .filter(|n| n.starts_with(|c: char| c.is_ascii_alphabetic()));
            let key = [name, path_key(shapes, p.path_term, 0)]
                .into_iter()
                .flatten()
                .map(free)
                .find(|k| !taken.contains(k));
            if let Some(key) = key {
                taken.insert(key.clone());
                paths.insert(&p.path);
                out.push((at, key));
            }
        }
    }
    out.sort_unstable();
    out
}

/// The property that `path` is the inverse of.
pub(crate) fn inverse_of<'a>(
    shapes: &'a Graph,
    path: TermRef<'a>,
) -> Option<oxigraph::model::NamedNodeRef<'a>> {
    let TermRef::BlankNode(b) = path else {
        return None;
    };
    match shapes
        .object_for_subject_predicate(b, &NamedNode::new_unchecked(format!("{SH}inversePath")))
    {
        Some(TermRef::NamedNode(n)) => Some(n),
        _ => None,
    }
}

/// The key a path gives: that of its last property, with `_inverse` when it is followed
/// backwards. `None` for alternatives, which have no one last property.
fn path_key(shapes: &Graph, path: TermRef<'_>, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let b = match path {
        TermRef::NamedNode(n) => return Some(tripletrail::shapes::property_key(n.as_str())),
        TermRef::BlankNode(b) => b,
        _ => return None,
    };
    if let Some(n) = inverse_of(shapes, path) {
        let key = tripletrail::shapes::property_key(n.as_str());
        return Some(format!("{key}_inverse"));
    }
    if let Some(steps) = crate::ogc::rdf_list(shapes, path) {
        return path_key(shapes, *steps.last()?, depth + 1);
    }
    ["zeroOrMorePath", "oneOrMorePath", "zeroOrOnePath"]
        .iter()
        .find_map(|p| {
            shapes.object_for_subject_predicate(b, &NamedNode::new_unchecked(format!("{SH}{p}")))
        })
        .and_then(|inner| path_key(shapes, inner, depth + 1))
}

/// A shape's `sh:name`: the one without a language, else the English one, else the first.
fn shape_name(shapes: &Graph, shape: NamedOrBlankNodeRef<'_>) -> Option<String> {
    shapes
        .objects_for_subject_predicate(shape, &NamedNode::new_unchecked(format!("{SH}name")))
        .filter_map(|o| match o {
            TermRef::Literal(l) if !l.value().trim().is_empty() => Some(l),
            _ => None,
        })
        .min_by_key(|l| {
            let rank = match l.language() {
                None => 0,
                Some("en") => 1,
                Some(_) => 2,
            };
            (rank, l.language().map(str::to_owned), l.value().to_owned())
        })
        .map(|l| l.value().to_owned())
}

/// The values that `sh:in` of the property shape `p` lists, when someone wrote that list:
/// the one of a generated property shape describes the data, unless `declared` has it too.
/// `None` without a list, or for one with values that a record cannot name.
fn allowed_values(
    shapes: &Graph,
    declared: &Graph,
    p: NamedOrBlankNodeRef<'_>,
) -> Option<Vec<Term>> {
    let list = NamedNode::new_unchecked(format!("{SH}in"));
    let head = shapes.object_for_subject_predicate(p, &list)?;
    if p.to_string().starts_with("<urn:tripletrail:shape:")
        && declared.object_for_subject_predicate(p, &list).is_none()
    {
        return None;
    }
    let values: Vec<Term> = crate::ogc::rdf_list(shapes, head)?
        .into_iter()
        .map(TermRef::into_owned)
        .collect();
    let named = |t: &Term| match t {
        Term::NamedNode(_) => true,
        Term::Literal(l) => l.language().is_none(),
        _ => false,
    };
    (!values.is_empty() && values.iter().all(named)).then_some(values)
}

/// Writes the values a shape allows into a key's JSON Schema, as its `enum` (#2019). Without
/// a datatype in the shapes, `type` is what those values are.
fn list_values(schema: &mut Value, allowed: &[Term]) {
    let values: Vec<Value> = allowed.iter().filter_map(value).collect();
    if values.is_empty() {
        return;
    }
    let mut kinds: BTreeSet<&str> = values
        .iter()
        .map(|v| match v {
            Value::Bool(_) => "boolean",
            Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
            Value::Number(_) => "number",
            _ => "string",
        })
        .collect();
    if kinds.contains("number") {
        kinds.remove("integer"); // which is a number too
    }
    let said = schema["type"].as_str().unwrap_or_default();
    let fits = kinds
        .iter()
        .all(|k| *k == said || (said == "number" && *k == "integer"));
    if !fits {
        schema["type"] = kinds.into_iter().collect::<Vec<_>>().into();
        if let Some([one]) = schema["type"].as_array().map(Vec::as_slice) {
            schema["type"] = one.clone();
        }
    }
    if allowed.iter().all(Term::is_named_node) {
        schema["format"] = "uri".into();
    }
    schema["enum"] = values.into();
}

/// The class of the records that the values of property shape `p` are by its `sh:node`: the
/// target class of that node shape, when it has records of its own.
fn class_of_node(
    shapes: &Graph,
    by_class: &HashMap<NamedNode, NamedOrBlankNode>,
    p: NamedOrBlankNodeRef<'_>,
) -> Option<NamedNode> {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let target = sh("targetClass");
    shapes
        .objects_for_subject_predicate(p, &sh("node"))
        .filter_map(subject)
        .flat_map(|node| shapes.objects_for_subject_predicate(node, &target))
        .filter_map(|c| match c {
            TermRef::NamedNode(c) => Some(c.into_owned()),
            _ => None,
        })
        .find(|c| by_class.contains_key(c))
}

/// The embedded keys of node shapes, by shape and depth.
type Embeds = HashMap<(NamedOrBlankNode, usize), Option<Arc<Vec<Field>>>>;

/// The keys of a node shape's records, one per property shape (in `sh:order`). Below
/// [`EMBED_DEPTH`], a key whose values have a node shape (`sh:node`, or the shape of its
/// `sh:class`) gets that shape's keys, for the values it embeds.
fn fields_of(
    shapes: &Graph,
    declared: &Graph,
    by_class: &HashMap<NamedNode, NamedOrBlankNode>,
    memo: &mut Embeds,
    node: NamedOrBlankNodeRef<'_>,
    depth: usize,
) -> Vec<Field> {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let tts = |local: &str| NamedNode::new_unchecked(format!("{TTS}{local}"));
    let text = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Option<String> {
        match shapes.object_for_subject_predicate(s, p)? {
            TermRef::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        }
    };
    let order = |s: NamedOrBlankNodeRef<'_>| -> i64 {
        text(s, &sh("order"))
            .and_then(|o| o.trim().parse().ok())
            .unwrap_or(i64::MAX)
    };
    let mut properties: Vec<_> = shapes
        .objects_for_subject_predicate(node, &sh("property"))
        .filter_map(subject)
        .collect();
    // A blank node's label changes at every load: its path and name order it (#1753).
    properties.sort_by_cached_key(|p| {
        let stable = match p {
            NamedOrBlankNodeRef::NamedNode(n) => (false, n.as_str().to_owned(), None),
            NamedOrBlankNodeRef::BlankNode(_) => {
                let path = shapes.object_for_subject_predicate(*p, &sh("path"));
                (
                    true,
                    path.and_then(|t| sparql_path(shapes, t))
                        .unwrap_or_default(),
                    shape_name(shapes, *p),
                )
            }
        };
        (order(*p), stable, p.to_string())
    });
    let properties: Vec<Keyed<'_>> = properties
        .into_iter()
        .filter_map(|shape| {
            let path_term = shapes.object_for_subject_predicate(shape, &sh("path"))?;
            Some(Keyed {
                shape,
                path_term,
                path: sparql_path(shapes, path_term)?,
                explicit: text(shape, &tts("key")),
            })
        })
        .collect();
    let keys = property_keys(shapes, &properties);
    // Only a shape of the dataset's own (or its pack's): a write is checked against those,
    // while a generated shape's `sh:minCount` only says that every record has the key now, and
    // asks nothing of a write (#576).
    let requires = |p: NamedOrBlankNodeRef<'_>| {
        !p.to_string().starts_with("<urn:tripletrail:shape:")
            && text(p, &sh("minCount"))
                .and_then(|n| n.trim().parse::<u64>().ok())
                .is_some_and(|n| n >= 1)
    };
    // A second property shape of the same path, such as a constraint shape's that joined the
    // class's own (#658), makes the key required when it does.
    let required_paths: HashSet<&str> = properties
        .iter()
        .filter(|p| requires(p.shape))
        .map(|p| p.path.as_str())
        .collect();
    // The values a shape of the dataset's own lists, like the required keys (#2019): those the
    // generated shape found in the data are no rule. Of several lists of a path, what all have.
    let mut allowed_at: HashMap<&str, Vec<Term>> = HashMap::new();
    for p in &properties {
        let Some(list) = allowed_values(shapes, declared, p.shape) else {
            continue;
        };
        match allowed_at.entry(p.path.as_str()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(list);
            }
            std::collections::hash_map::Entry::Occupied(mut e) => {
                e.get_mut().retain(|t| list.contains(t));
                // The shapes come in no fixed order, so neither list's order can be kept.
                e.get_mut().sort_by_cached_key(ToString::to_string);
            }
        }
    }
    let mut fields: Vec<Field> = Vec::new();
    for (at, key) in keys {
        let Keyed {
            shape: p,
            path_term,
            path,
            ..
        } = &properties[at];
        let (p, path_term, path) = (*p, *path_term, path.clone());
        let required = required_paths.contains(path.as_str());
        let predicate = match path_term {
            TermRef::NamedNode(n) => Some((n.into_owned(), false)),
            TermRef::BlankNode(b) => {
                match shapes.object_for_subject_predicate(b, &sh("inversePath")) {
                    Some(TermRef::NamedNode(n)) => Some((n.into_owned(), true)),
                    _ => None,
                }
            }
            _ => None,
        };
        let named = |p2: &str| match shapes.object_for_subject_predicate(p, &sh(p2)) {
            Some(TermRef::NamedNode(n)) => Some(n.into_owned()),
            _ => None,
        };
        let datatypes = datatypes_of(shapes, p);
        let allowed = allowed_at.get(path.as_str()).cloned().unwrap_or_default();
        // A link says its class with `sh:class`, or with the node shape its values have
        // (`sh:node`), as those drawn in the Shapes page's Diagram did (#2207).
        let class = named("class").or_else(|| {
            let kind = named("nodeKind");
            let resources = kind.is_none_or(|k| k == sh("IRI") || k == sh("BlankNodeOrIRI"));
            (resources && datatypes.is_empty())
                .then(|| class_of_node(shapes, by_class, p))
                .flatten()
        });
        // The values of an inverse path are resources too: the subjects (#1735). So are those
        // of a list of IRIs, where nothing else says what the values are.
        let iri = class.is_some()
            || (datatypes.is_empty()
                && named("nodeKind").is_none()
                && !allowed.is_empty()
                && allowed.iter().all(Term::is_named_node))
            || named("nodeKind").is_some_and(|k| k == sh("IRI"))
            || predicate.as_ref().is_some_and(|(_, inverse)| *inverse);
        // The shape of the values: `sh:node` when it has keys, else their class's.
        let value_shape = shapes
            .objects_for_subject_predicate(p, &sh("node"))
            .filter_map(subject)
            .find(|s| {
                shapes
                    .object_for_subject_predicate(*s, &sh("property"))
                    .is_some()
            })
            .map(NamedOrBlankNodeRef::into_owned)
            .or_else(|| {
                // IRIs of a class with a node shape are references to its records.
                let iris_only = named("nodeKind").is_some_and(|k| k == sh("IRI"));
                if iris_only {
                    return None;
                }
                class.as_ref().and_then(|c| by_class.get(c)).cloned()
            });
        let embed = match value_shape {
            Some(s) if depth < EMBED_DEPTH => {
                let known = memo.get(&(s.clone(), depth + 1)).cloned();
                match known {
                    Some(known) => known,
                    None => {
                        let nested =
                            fields_of(shapes, declared, by_class, memo, s.as_ref(), depth + 1);
                        let nested = (!nested.is_empty()).then(|| Arc::new(nested));
                        memo.insert((s, depth + 1), nested.clone());
                        nested
                    }
                }
            }
            _ => None,
        };
        let mut schema = property_schema(shapes, p, &key);
        list_values(&mut schema, &allowed);
        fields.push(Field {
            schema,
            allowed,
            names: crate::ogc::names_of(shapes, p),
            key,
            path,
            predicate,
            single: text(p, &sh("maxCount")).is_some_and(|n| n.trim() == "1"),
            required,
            generated: p.to_string().starts_with("<urn:tripletrail:shape:"),
            inferred: text(p, &tts("inferred")).is_some_and(|b| b == "true"),
            datatype: common_datatype(&datatypes),
            several: if datatypes.len() > 1 {
                datatypes
            } else {
                Vec::new()
            },
            iri,
            class,
            embed,
            asks: sentence::parameters_of(
                shapes,
                properties
                    .iter()
                    .filter(|other| other.path == properties[at].path)
                    .map(|other| other.shape),
            ),
        });
    }
    fields
}

/// A regular expression that finds `text` regardless of case and accents, as the full-text
/// index folds them ([`folded`]): `Köln` → `k[oòóô…]ln`, with room for a combining accent after
/// each letter, and `ss` finding `ß`.
fn accent_free(text: &str) -> String {
    /// Combining accents, any number of them.
    const ACCENTS: &str = "[\u{300}-\u{36f}]*";
    /// The accented letters that fold to a letter, or to two (`ß`).
    static ALIKE: OnceLock<HashMap<String, String>> = OnceLock::new();
    let alike = ALIKE.get_or_init(|| {
        let mut alike: HashMap<String, String> = HashMap::new();
        for c in ('\u{c0}'..='\u{24f}')
            .chain('\u{370}'..='\u{3ff}')
            .chain('\u{1e00}'..='\u{1fff}')
            .filter(|c| c.is_lowercase())
        {
            let base = folded(&c.to_string());
            if !base.chars().eq([c]) {
                alike.entry(base).or_default().push(c);
            }
        }
        alike
    });
    let one = |c: char| {
        let mut out = String::new();
        if let Some(letters) = alike.get(c.encode_utf8(&mut [0; 4]) as &str) {
            out.extend(['[', c]);
            out.push_str(letters);
            out.push(']');
        } else {
            // Only the meta characters: in the regex engine `\<` and `\>` are word boundaries.
            if "\\.+*?()|[]{}^$".contains(c) {
                out.push('\\');
            }
            out.push(c);
        }
        if c.is_alphabetic() {
            out.push_str(ACCENTS);
        }
        out
    };
    let mut out = String::new();
    let text = folded(text);
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let two = rest.peek().map(|next| format!("{c}{next}"));
        match two.as_ref().and_then(|two| Some((two, alike.get(two)?))) {
            Some((two, letters)) => {
                let plain: String = two.chars().map(one).collect();
                out.push_str(&format!("(?:{plain}|[{letters}]{ACCENTS})"));
                rest.next();
            }
            None => out.push_str(&one(c)),
        }
    }
    out
}

/// `OperationalPoint` → `operational-point`.
fn kebab(name: &str) -> String {
    let mut out = String::new();
    let mut previous_lower = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && previous_lower {
                out.push('-');
            }
            previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
            previous_lower = false;
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// A name as a key: `is open` → `isOpen`, `Track gauge (mm)` → `trackGaugeMm`. Empty when it has
/// no ASCII letter or digit.
fn camel(name: &str) -> String {
    let mut out = String::new();
    for (i, w) in kebab(name).split('-').enumerate() {
        if i == 0 {
            out.push_str(w);
        } else {
            let mut chars = w.chars();
            if let Some(c) = chars.next() {
                out.push(c.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

/// The JSON-LD `@context` of a dataset's records.
fn context(sets: &[ApiSet], set: &ApiSet) -> Value {
    let mut ctx = Map::new();
    ctx.insert("@version".into(), 1.1.into());
    ctx.insert("id".into(), "@id".into());
    ctx.insert("type".into(), json!({ "@id": "@type", "@type": "@id" }));
    key_terms(sets, &set.fields, &mut ctx);
    Value::Object(ctx)
}

/// The `@context` terms of `fields`; an embedding key's has those of its objects' keys.
fn key_terms(sets: &[ApiSet], fields: &[Field], ctx: &mut Map<String, Value>) {
    for field in fields {
        let Some((predicate, inverse)) = &field.predicate else {
            continue;
        };
        let mut term = Map::new();
        term.insert(
            if *inverse { "@reverse" } else { "@id" }.into(),
            predicate.as_str().into(),
        );
        let mut scoped = Map::new();
        if let Some(keys) = &field.embed {
            key_terms(sets, keys, &mut scoped);
        }
        if field.lang() {
            term.insert("@container".into(), "@language".into());
        } else if field.iri {
            term.insert("@type".into(), "@id".into());
            if reference(sets, field).is_some() {
                // A reference's label is for reading, not a statement (and so is an embedded
                // object's `label` beside it).
                scoped.insert("label".into(), Value::Null);
            }
        } else if let Some(d) = &field.datatype {
            // JSON's own numbers and booleans, and plain strings, need no type.
            // Values of several datatypes have no one type to give.
            let native = !field.several.is_empty()
                || ["string", "boolean", "integer", "double"]
                    .iter()
                    .any(|t| d.as_str() == format!("{XSD}{t}"));
            if !native {
                term.insert("@type".into(), d.as_str().into());
            }
        }
        if !scoped.is_empty() {
            term.insert("@context".into(), Value::Object(scoped));
        }
        ctx.insert(field.key.clone(), Value::Object(term));
    }
}

/// The dataset an IRI field refers to: the one of its `sh:class`.
fn reference<'a>(sets: &'a [ApiSet], field: &Field) -> Option<&'a ApiSet> {
    let class = field.class.as_ref()?;
    sets.iter().find(|s| &s.class == class)
}

/// The path to the labels of what a field links to: that of its class, or for a link without one
/// class, whose values may be records of several (#2208), any class's.
fn label_path(sets: &[ApiSet], field: &Field) -> Option<String> {
    if let Some(target) = reference(sets, field) {
        return target.label.clone();
    }
    if !field.iri || field.embed.is_some() {
        return None;
    }
    let paths: BTreeSet<&str> = sets.iter().filter_map(|s| s.label.as_deref()).collect();
    match paths.len() {
        0 => None,
        1 => paths.first().map(|p| (*p).to_owned()),
        _ => {
            let any: Vec<&str> = paths.into_iter().collect();
            Some(format!("({})", any.join("|")))
        }
    }
}

/// `…/v1/{dataset}`: a page of records, in the store's order.
#[allow(clippy::too_many_arguments)]
fn list(
    entry: &Entry,
    sets: &[ApiSet],
    set: &ApiSet,
    params: &Params,
    only: Option<&HashSet<String>>,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    linked: bool,
) -> Result<Value, HttpError> {
    let limit = number(params, "limit", DEFAULT_LIMIT, 1)?.min(MAX_LIMIT);
    let offset = number(params, "offset", 0, 0)?;
    let mut filter = String::new();
    for (i, (name, wanted)) in params.0.iter().enumerate() {
        let Some(field) = set.fields.iter().find(|f| &f.key == name) else {
            continue;
        };
        filter.push_str(&format!(
            " ?f {} ?q{i} . FILTER({})",
            field.path,
            crate::numbers::one_of(&format!("?q{i}"), &[wanted.as_str()])
        ));
    }
    if let Some(q) = params.get("q").filter(|q| !q.trim().is_empty()) {
        let Some(label) = &set.label else {
            return Err(HttpError::bad_request(format!(
                "{} has no label to search: its shape has no tts:labelPath",
                set.slug
            )));
        };
        let pattern = crate::json_string(&accent_free(q.trim()));
        filter.push_str(&format!(
            " ?f {label} ?label . FILTER(REGEX(STR(?label), {pattern}, \"i\"))"
        ));
    }
    // `bbox=4,50,5,51`, or a parameter per number, as some clients send a list (#2003).
    let window: Vec<&str> = params
        .0
        .iter()
        .filter(|(name, _)| name == "bbox")
        .map(|(_, value)| value.as_str())
        .collect();
    if !window.is_empty() {
        let Some(geometry) = &set.geometry else {
            return Err(HttpError::bad_request(format!(
                "{} has no geometry to filter on",
                set.slug
            )));
        };
        let wkt = crate::ogc::crs84_bbox(&window.join(","))?;
        filter.push_str(&format!(
            " {}",
            geometry.near(entry, view, "?f", &wkt).filtered(
                "?f",
                "?w",
                &format!("FILTER(<{GEOF}sfIntersects>(?w, \"{wkt}\"^^<{WKT}>))")
            )
        ));
    }
    let query = format!(
        "SELECT DISTINCT ?f WHERE {{ {} FILTER(isIRI(?f)) {filter} }} LIMIT {} OFFSET {offset}",
        set.members("?f"),
        limit + 1,
    );
    let rows = run(entry, &query, timeout, view)?;
    let more = rows.len() > limit;
    let order: Vec<NamedNode> = rows
        .into_iter()
        .take(limit)
        .filter_map(|row| match row.into_iter().next().flatten() {
            Some(Term::NamedNode(f)) => Some(f),
            _ => None,
        })
        .collect();
    let records = records(entry, sets, set, &order, only, timeout, view)?;
    let url = format!("{base}/v1/{}", set.slug);
    let page = |offset: usize| {
        let mut query = form_urlencoded::Serializer::new(String::new());
        for (name, value) in &params.0 {
            if name != "offset" {
                query.append_pair(name, value);
            }
        }
        if offset > 0 {
            query.append_pair("offset", &offset.to_string());
        }
        let query = query.finish();
        if query.is_empty() {
            url.clone()
        } else {
            format!("{url}?{query}")
        }
    };
    let mut body = Map::new();
    if linked {
        body.insert("@context".into(), context(sets, set));
        body.insert("@graph".into(), Value::Array(records));
    } else {
        body.insert("records".into(), Value::Array(records));
    }
    // Not in the `@context`: links, not statements.
    if more {
        body.insert("next".into(), page(offset + limit).into());
    }
    if offset > 0 {
        body.insert("prev".into(), page(offset.saturating_sub(limit)).into());
    }
    Ok(Value::Object(body))
}

/// The records of `order`, in that order.
fn records(
    entry: &Entry,
    sets: &[ApiSet],
    set: &ApiSet,
    order: &[NamedNode],
    only: Option<&HashSet<String>>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<Value>, HttpError> {
    let mut found: HashMap<(NamedNode, usize), Vec<Term>> = HashMap::new();
    // How many values a key has, where it has more than are given.
    let mut cut: HashMap<(NamedNode, usize), u64> = HashMap::new();
    let plan = Plan::of(&set.fields, only);
    if !order.is_empty() && !plan.is_empty() {
        // First how many values each key has, so that no record's key brings more than
        // MAX_VALUES values into memory, and no page more than MAX_PAGE_VALUES. Counted a
        // chunk of records at a time (#884): a page past the cap is refused once the values
        // counted pass it, or at once when the first records have so many that the page
        // would have more than 1.5 times the cap at their rate.
        let mut big: HashSet<(NamedNode, usize)> = HashSet::new();
        let mut big_counts: Vec<(NamedNode, usize, u64)> = Vec::new();
        // Records with a predicate of more than MAX_VALUES values, wanted or not: their keys
        // are read one by one, not with all of their predicates (#883).
        let mut heavy: HashSet<NamedNode> = HashSet::new();
        let mut total: u64 = 0;
        let mut counted = 0;
        while counted < order.len() {
            let size = if counted == 0 {
                SAMPLE_RECORDS
            } else {
                COUNT_CHUNK
            };
            let chunk: Vec<&NamedNode> = order[counted..(counted + size).min(order.len())]
                .iter()
                .collect();
            let counts = plan.union(set, &chunk, &[], &|_, _| true).map(|union| {
                format!("SELECT ?f ?k ?p (COUNT(*) AS ?n) WHERE {{ {union} }} GROUP BY ?f ?k ?p")
            });
            let rows = match counts {
                Some(counts) => run(entry, &counts, timeout, view)?,
                None => Vec::new(),
            };
            for row in rows {
                let (Some(Term::NamedNode(f)), Some(Term::Literal(k)), Some(Term::Literal(n))) =
                    (&row[0], &row[1], &row[3])
                else {
                    continue;
                };
                let (Ok(k), Ok(n)) = (k.value().parse::<i64>(), n.value().parse::<u64>()) else {
                    continue;
                };
                let p = match &row[2] {
                    Some(Term::NamedNode(p)) => Some(p),
                    _ => None,
                };
                if n > MAX_VALUES as u64 && k < 0 {
                    heavy.insert(f.clone());
                }
                for &i in plan.keys(k, p) {
                    total += n.min(MAX_VALUES as u64);
                    if n > MAX_VALUES as u64 {
                        big.insert((f.clone(), i));
                        big_counts.push((f.clone(), i, n));
                    }
                }
            }
            counted += chunk.len();
            let fit = (MAX_PAGE_VALUES * counted as u64 / total.max(1)).max(1);
            if total > MAX_PAGE_VALUES {
                let have = if counted < order.len() {
                    format!("The first {counted} of these records have {total} values")
                } else {
                    format!("These records have {total} values")
                };
                return Err(HttpError(
                    413,
                    format!(
                        "{have}: more than {MAX_PAGE_VALUES} in one answer. Ask for fewer (limit={}).",
                        fit.min(order.len() as u64)
                    ),
                ));
            }
            let about = total * order.len() as u64 / counted as u64;
            if counted < order.len() && about > MAX_PAGE_VALUES * 3 / 2 {
                return Err(HttpError(
                    413,
                    format!(
                        "The first {counted} of these {} records have {total} values, about {about} for all of them: more than {MAX_PAGE_VALUES} in one answer. Ask for fewer (limit={}).",
                        order.len(),
                        // Below their rate: the first records may have fewer than the rest.
                        (fit * 2 / 3).max(1)
                    ),
                ));
            }
        }
        // Then the values, a chunk of records at a time, as they come: rows of predicates no
        // key wants are dropped.
        for chunk in order.chunks(COUNT_CHUNK) {
            let light: Vec<&NamedNode> = chunk.iter().filter(|f| !heavy.contains(*f)).collect();
            let one_by_one: Vec<&NamedNode> = chunk.iter().filter(|f| heavy.contains(*f)).collect();
            let keep = |f: &NamedNode, i: usize| !big.contains(&(f.clone(), i));
            let Some(union) = plan.union(set, &light, &one_by_one, &keep) else {
                continue;
            };
            let query = format!("SELECT ?f ?k ?p ?v WHERE {{ {union} }}");
            crate::ogc::each_row(entry, &query, timeout, view, |row| {
                let (Some(Term::NamedNode(f)), Some(Term::Literal(k)), Some(v)) =
                    (&row[0], &row[1], &row[3])
                else {
                    return;
                };
                let Ok(k) = k.value().parse::<i64>() else {
                    return;
                };
                let p = match &row[2] {
                    Some(Term::NamedNode(p)) => Some(p),
                    _ => None,
                };
                for &i in plan.keys(k, p) {
                    found.entry((f.clone(), i)).or_default().push(v.clone());
                }
            })?;
        }
        // A key with too many values gives the first MAX_VALUES, in SPARQL's order.
        for (f, k, n) in big_counts {
            let mut read = Vec::new();
            for row in run(
                entry,
                &format!(
                    "SELECT ?v WHERE {{ VALUES ?f {{ {f} }} ?f {} ?v }} ORDER BY ?v LIMIT {MAX_VALUES}",
                    set.fields[k].path
                ),
                timeout,
                view,
            )? {
                if let Some(v) = row.into_iter().next().flatten() {
                    read.push(v);
                }
            }
            found.insert((f.clone(), k), read);
            cut.insert((f, k), n);
        }
    }
    // The values of the embedded objects, level by level.
    let mut nested: HashMap<usize, Nested> = HashMap::new();
    let mut budget = MAX_PAGE_VALUES;
    for (k, field) in set.fields.iter().enumerate() {
        let Some(keys) = &field.embed else { continue };
        let parents: Vec<&NamedNode> = order
            .iter()
            .filter(|f| found.contains_key(&((*f).clone(), k)))
            .collect();
        if parents.is_empty() {
            continue;
        }
        let records: Vec<String> = parents.iter().map(|f| f.to_string()).collect();
        let start = format!("VALUES ?f {{ {} }}", records.join(" "));
        let step = (field.path.clone(), embeds(sets, field));
        let level = embedded(
            entry,
            sets,
            &start,
            &[step],
            keys,
            &mut budget,
            timeout,
            view,
        )?;
        nested.insert(k, level);
    }
    let mut pairs: Vec<(&Field, &[Term])> = found
        .iter()
        .map(|((_, k), terms)| (&set.fields[*k], terms.as_slice()))
        .collect();
    for (k, level) in &nested {
        if let Some(keys) = &set.fields[*k].embed {
            level.pairs(keys, &mut pairs);
        }
    }
    let labels = labels(entry, sets, &pairs, timeout, view)?;
    Ok(order
        .iter()
        .map(|f| {
            let mut record = Map::new();
            record.insert("id".into(), f.as_str().into());
            record.insert("type".into(), set.class.as_str().into());
            let mut truncated = Map::new();
            for (k, field) in set.fields.iter().enumerate() {
                let Some(mut terms) = found.remove(&(f.clone(), k)) else {
                    continue;
                };
                // In the values' own order: the order rows come in follows the store's term
                // ids, which other graphs' data moves (#203).
                terms.sort_by_cached_key(Term::to_string);
                terms.dedup();
                if let Some(v) = field_value(sets, field, &terms, &labels, nested.get(&k)) {
                    record.insert(field.key.clone(), v);
                }
                if let Some(n) = cut.get(&(f.clone(), k)) {
                    truncated.insert(field.key.clone(), (*n).into());
                }
            }
            // Not in the `@context`: how many values the keys cut short have.
            if !truncated.is_empty() {
                record.insert("truncated".into(), Value::Object(truncated));
            }
            Value::Object(record)
        })
        .collect())
}

/// How a page reads its records' keys (#883). A key whose path is one predicate comes from
/// one pattern over all of a record's predicates, and a key whose path is two predicates
/// from one pattern per first predicate, rather than one pattern each: a pattern costs about
/// the same whether it reads one predicate or all of them, and a dataset can have a hundred
/// keys and more. Other paths are read one by one. `?k` tells the parts apart: a key's own
/// pattern binds its index, [`DIRECT`] the predicates, `-2 - j` the `j`-th first step.
struct Plan {
    /// The keys whose path is one predicate, by that predicate.
    direct: HashMap<NamedNode, Vec<usize>>,
    /// The keys whose path is two predicates: per first predicate, by the second.
    steps: Vec<(NamedNode, HashMap<NamedNode, Vec<usize>>)>,
    /// The other keys, each read by its own path.
    paths: Vec<usize>,
    /// Every key's index, to give one key as a slice.
    all: Vec<usize>,
}

const DIRECT: i64 = -1;

impl Plan {
    /// The plan of `fields`, or of those of them whose key is in `only`.
    fn of(fields: &[Field], only: Option<&HashSet<String>>) -> Self {
        let mut plan = Plan {
            direct: HashMap::new(),
            steps: Vec::new(),
            paths: Vec::new(),
            all: (0..fields.len()).collect(),
        };
        for (i, field) in fields.iter().enumerate() {
            if only.is_some_and(|only| !only.contains(&field.key)) {
                continue;
            }
            let iris: Option<Vec<NamedNode>> = field
                .path
                .strip_prefix('<')
                .and_then(|p| p.strip_suffix('>'))
                .map(|p| p.split(">/<").map(NamedNode::new).collect::<Result<_, _>>())
                .and_then(Result::ok)
                .filter(|iris: &Vec<NamedNode>| {
                    iris.iter().all(|n| !n.as_str().contains(['<', '>']))
                });
            match iris.as_deref() {
                Some([p]) => plan.direct.entry(p.clone()).or_default().push(i),
                Some([first, second]) => {
                    let j = match plan.steps.iter().position(|(f, _)| f == first) {
                        Some(j) => j,
                        None => {
                            plan.steps.push((first.clone(), HashMap::new()));
                            plan.steps.len() - 1
                        }
                    };
                    plan.steps[j].1.entry(second.clone()).or_default().push(i);
                }
                _ => plan.paths.push(i),
            }
        }
        plan
    }

    fn is_empty(&self) -> bool {
        self.direct.is_empty() && self.steps.is_empty() && self.paths.is_empty()
    }

    /// The keys a row with `?k` and `?p` gives a value of.
    fn keys(&self, k: i64, p: Option<&NamedNode>) -> &[usize] {
        let by = match k {
            DIRECT => &self.direct,
            k if k < DIRECT => match self.steps.get((DIRECT - k - 1) as usize) {
                Some((_, by)) => by,
                None => return &[],
            },
            k => return self.all.get(k as usize..=k as usize).unwrap_or(&[]),
        };
        p.and_then(|p| by.get(p)).map_or(&[], Vec::as_slice)
    }

    /// The patterns that bind `?f ?k ?p ?v` for the keys of the `light` records, all of
    /// whose predicates are read, and of the `one_by_one` records, whose keys are read one
    /// by one; `keep` says which of a record's keys. None when there is nothing to read.
    fn union(
        &self,
        set: &ApiSet,
        light: &[&NamedNode],
        one_by_one: &[&NamedNode],
        keep: &dyn Fn(&NamedNode, usize) -> bool,
    ) -> Option<String> {
        let values = |records: &[&NamedNode]| -> String {
            let records: Vec<String> = records.iter().map(|f| f.to_string()).collect();
            format!("VALUES ?f {{ {} }}", records.join(" "))
        };
        let mut branches = Vec::new();
        if !light.is_empty() {
            let light = values(light);
            if !self.direct.is_empty() {
                branches.push(format!("{{ {light} ?f ?p ?v BIND({DIRECT} AS ?k) }}"));
            }
            for (j, (first, _)) in self.steps.iter().enumerate() {
                branches.push(format!(
                    "{{ {light} ?f {first} ?m . ?m ?p ?v BIND({} AS ?k) }}",
                    DIRECT - 1 - j as i64
                ));
            }
        }
        let grouped = self
            .direct
            .values()
            .chain(self.steps.iter().flat_map(|(_, by)| by.values()))
            .flatten();
        let own = |i: usize, records: &[&NamedNode]| -> Option<String> {
            let records: Vec<&NamedNode> = records.iter().copied().filter(|f| keep(f, i)).collect();
            (!records.is_empty()).then(|| {
                format!(
                    "{{ {} ?f {} ?v BIND({i} AS ?k) }}",
                    values(&records),
                    set.fields[i].path
                )
            })
        };
        let mut sorted: Vec<usize> = grouped.copied().collect();
        sorted.sort_unstable();
        branches.extend(sorted.into_iter().filter_map(|i| own(i, one_by_one)));
        let all: Vec<&NamedNode> = light.iter().chain(one_by_one).copied().collect();
        branches.extend(self.paths.iter().filter_map(|&i| own(i, &all)));
        (!branches.is_empty()).then(|| branches.join(" UNION "))
    }
}

/// The labels of the records that the values of `pairs` refer to, by their dataset's label
/// path.
fn labels(
    entry: &Entry,
    sets: &[ApiSet],
    pairs: &[(&Field, &[Term])],
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<NamedNode, String>, HttpError> {
    let mut wanted: BTreeMap<String, HashSet<NamedNode>> = BTreeMap::new();
    for (field, terms) in pairs {
        let Some(path) = label_path(sets, field) else {
            continue;
        };
        let iris = wanted.entry(path).or_default();
        iris.extend(terms.iter().filter_map(|t| match t {
            Term::NamedNode(n) => Some(n.clone()),
            _ => None,
        }));
    }
    let mut out: HashMap<NamedNode, String> = HashMap::new();
    for (path, iris) in wanted {
        for (iri, label) in labels_at(entry, &path, iris, timeout, view)? {
            // Of two datasets' label paths, the first in text order.
            match out.get(&iri) {
                Some(kept) if *kept <= label => {}
                _ => {
                    out.insert(iri, label);
                }
            }
        }
    }
    Ok(out)
}

/// The label of each of `iris` that has one at `path`: the one that suits the view's reader
/// best ([`crate::tiles::label_rank`], as on the map), and of several as good the first in
/// text order, whatever order rows come in (#1775).
fn labels_at(
    entry: &Entry,
    path: &str,
    iris: impl IntoIterator<Item = NamedNode>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<NamedNode, String>, HttpError> {
    let mut iris: Vec<_> = iris.into_iter().map(|n| n.to_string()).collect();
    iris.sort();
    iris.dedup();
    let mut best: HashMap<NamedNode, (u8, String)> = HashMap::new();
    for chunk in iris.chunks(1000) {
        let query = format!(
            "SELECT ?r ?l WHERE {{ VALUES ?r {{ {} }} ?r {path} ?l }}",
            chunk.join(" ")
        );
        for row in run(entry, &query, timeout, view)? {
            if let (Some(Term::NamedNode(r)), Some(Term::Literal(l))) = (&row[0], &row[1]) {
                let rank = crate::tiles::label_rank(l.language(), view.language());
                match best.get(r) {
                    Some((n, kept)) if (*n, kept.as_str()) <= (rank, l.value()) => {}
                    _ => {
                        best.insert(r.clone(), (rank, l.value().to_owned()));
                    }
                }
            }
        }
    }
    Ok(best.into_iter().map(|(r, (_, l))| (r, l)).collect())
}

/// A field's JSON value from its terms (sorted, not empty). `nested`: the values of the
/// objects it embeds.
fn field_value(
    sets: &[ApiSet],
    field: &Field,
    terms: &[Term],
    labels: &HashMap<NamedNode, String>,
    nested: Option<&Nested>,
) -> Option<Value> {
    if field.lang() {
        let mut map: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for t in terms {
            if let Term::Literal(l) = t {
                let lang = l.language().unwrap_or("@none");
                map.entry(tripletrail::language::format_language_tag(lang).into_owned())
                    .or_default()
                    .push(l.value().into());
            }
        }
        let map: Map<String, Value> = map
            .into_iter()
            .map(|(lang, mut v)| {
                let v = if v.len() == 1 {
                    v.swap_remove(0)
                } else {
                    Value::Array(v)
                };
                (lang, v)
            })
            .collect();
        return (!map.is_empty()).then_some(Value::Object(map));
    }
    let target = if field.iri {
        reference(sets, field)
    } else {
        None
    };
    let mut values: Vec<Value> = Vec::new();
    for t in terms {
        let embedded = match t {
            Term::BlankNode(_) => true,
            Term::NamedNode(_) => target.is_none(),
            _ => false,
        };
        if let (true, Some(keys)) = (embedded, &field.embed) {
            let mut object = Map::new();
            if let Term::NamedNode(n) = t {
                object.insert("id".into(), n.as_str().into());
            }
            let types: Vec<Value> = nested
                .and_then(|level| level.values.get(&(t.clone(), keys.len())))
                .into_iter()
                .flatten()
                .filter_map(|c| match c {
                    Term::NamedNode(c) => Some(c.as_str().into()),
                    _ => None,
                })
                .collect();
            match types.len() {
                0 => {}
                1 => {
                    object.insert("type".into(), types[0].clone());
                }
                _ => {
                    object.insert("type".into(), Value::Array(types));
                }
            }
            for (j, key) in keys.iter().enumerate() {
                let Some(level) = nested else { break };
                let Some(inner) = level.values.get(&(t.clone(), j)) else {
                    continue;
                };
                if let Some(v) = field_value(sets, key, inner, labels, level.children.get(&j)) {
                    object.insert(key.key.clone(), v);
                }
            }
            values.push(Value::Object(object));
            continue;
        }
        values.extend(match (t, target) {
            (Term::NamedNode(n), Some(target)) => {
                let mut r = json!({ "id": n.as_str(), "type": target.class.as_str() });
                if let Some(label) = labels.get(n) {
                    r["label"] = label.as_str().into();
                }
                Some(r)
            }
            _ => value(t),
        });
    }
    match values.len() {
        0 => None,
        1 if field.single => values.into_iter().next(),
        _ => Some(Value::Array(values)),
    }
}

/// The values of embedded objects: by object and key (an index into the embedding field's
/// keys, or its number of keys for the objects' types), sorted; and those of the objects
/// they embed, by key.
#[derive(Default)]
struct Nested {
    values: HashMap<(Term, usize), Vec<Term>>,
    children: HashMap<usize, Nested>,
}

impl Nested {
    /// Every key with its values, at this level and below.
    fn pairs<'a>(&'a self, keys: &'a [Field], out: &mut Vec<(&'a Field, &'a [Term])>) {
        for ((_, j), terms) in &self.values {
            // Past the keys: the objects' types.
            if let Some(key) = keys.get(*j) {
                out.push((key, terms.as_slice()));
            }
        }
        for (j, child) in &self.children {
            if let Some(inner) = &keys[*j].embed {
                child.pairs(inner, out);
            }
        }
    }
}

/// The filter on the values of a field that it embeds: blank nodes, and IRIs too when they
/// are no dataset's records.
fn embeds(sets: &[ApiSet], field: &Field) -> &'static str {
    if field.iri && reference(sets, field).is_some() {
        "FILTER(isBlank(?b))"
    } else {
        "FILTER(!isLiteral(?b))"
    }
}

/// The values of the objects reached from `start` (a pattern that binds `?f`) by `steps`
/// (a path each, with the filter on what it reaches, as `?b`): of their `keys`, and of the
/// objects these embed in turn. `budget` is how many more values may be read.
#[allow(clippy::too_many_arguments)]
fn embedded(
    entry: &Entry,
    sets: &[ApiSet],
    start: &str,
    steps: &[(String, &'static str)],
    keys: &[Field],
    budget: &mut u64,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Nested, HttpError> {
    let mut chain = String::new();
    let mut from = "?f".to_owned();
    for (i, (path, filter)) in steps.iter().enumerate() {
        let to = format!("?b{i}");
        chain.push_str(&format!(
            " {from} {path} {to} . {}",
            filter.replace("?b", &to)
        ));
        from = to;
    }
    // The objects' types come as key `keys.len()`.
    let mut branches: Vec<String> = keys
        .iter()
        .enumerate()
        .map(|(j, key)| format!("{{ {from} {} ?v BIND({j} AS ?j) }}", key.path))
        .collect();
    branches.push(format!("{{ {from} a ?v BIND({} AS ?j) }}", keys.len()));
    let query = format!(
        "SELECT DISTINCT {from} ?j ?v WHERE {{ {start}{chain} {} }} LIMIT {}",
        branches.join(" UNION "),
        *budget + 1
    );
    let mut level = Nested::default();
    let rows = run(entry, &query, timeout, view)?;
    if rows.len() as u64 > *budget {
        return Err(HttpError(
            413,
            format!(
                "These records' embedded objects have more than {MAX_PAGE_VALUES} values in one answer. Ask for fewer (limit)."
            ),
        ));
    }
    *budget -= rows.len() as u64;
    for row in rows {
        let (Some(b), Some(Term::Literal(j)), Some(v)) = (&row[0], &row[1], &row[2]) else {
            continue;
        };
        if let Ok(j) = j.value().parse::<usize>() {
            level
                .values
                .entry((b.clone(), j))
                .or_default()
                .push(v.clone());
        }
    }
    for terms in level.values.values_mut() {
        terms.sort_by_cached_key(Term::to_string);
        terms.dedup();
    }
    for (j, key) in keys.iter().enumerate() {
        let Some(inner) = &key.embed else { continue };
        if !level.values.keys().any(|(_, k)| *k == j) {
            continue;
        }
        let mut deeper = steps.to_vec();
        deeper.push((key.path.clone(), embeds(sets, key)));
        let child = embedded(entry, sets, start, &deeper, inner, budget, timeout, view)?;
        level.children.insert(j, child);
    }
    Ok(level)
}

/// The JSON Schema of a key's value (a list where it may have many).
fn key_schema(sets: &[ApiSet], field: &Field) -> Value {
    let reference = field.iri && reference(sets, field).is_some();
    let one = if field.lang() {
        json!({ "type": "object", "description": "Text by language tag",
                "additionalProperties": { "oneOf": [ { "type": "string" }, { "type": "array", "items": { "type": "string" } } ] } })
    } else if let Some(keys) = &field.embed {
        let mut properties = Map::new();
        properties.insert("id".into(), json!({ "type": "string", "format": "uri" }));
        properties.insert("type".into(), json!({ "type": "string", "format": "uri" }));
        for key in keys.iter() {
            properties.insert(key.key.clone(), key_schema(sets, key));
        }
        let object = json!({
            "type": "object",
            "description": "An embedded object: a blank node, or a resource that is no dataset's record",
            "properties": properties,
        });
        if reference {
            json!({ "oneOf": [ { "$ref": "#/components/schemas/Reference" }, object ] })
        } else {
            object
        }
    } else if reference {
        json!({ "$ref": "#/components/schemas/Reference" })
    } else {
        field.schema.clone()
    };
    if field.single || field.lang() {
        one
    } else {
        json!({ "type": "array", "items": one })
    }
}

/// The JSON Schema of a key's value in the body of a write (#2004): what
/// [`write`] takes, which is what a record gives and shorter forms of it.
fn input_schema(sets: &[ApiSet], field: &Field) -> Value {
    if field.lang() {
        return key_schema(sets, field);
    }
    let mut iri =
        json!({ "type": "string", "format": "uri", "description": "The IRI of a resource" });
    if let Some(values) = field.schema.get("enum") {
        iri["enum"] = values.clone();
    }
    let link = json!({
        "type": "object",
        "description": "A link to a resource, as a record gives it: only id is read",
        "required": ["id"],
        "properties": {
            "id": { "type": "string", "format": "uri" },
            "type": { "type": "string", "format": "uri" },
            "label": { "type": "string" },
        },
    });
    let mut forms = Vec::new();
    if field.iri {
        forms.push(iri);
    }
    if field.iri || field.embed.is_some() {
        forms.push(link);
    }
    if let Some(keys) = &field.embed {
        let mut properties = Map::new();
        properties.insert(
            "type".into(),
            json!({ "type": "string", "format": "uri", "description": "Its class; may be left out" }),
        );
        for key in keys.iter().filter(|k| k.predicate.is_some()) {
            properties.insert(key.key.clone(), input_schema(sets, key));
        }
        forms.push(json!({
            "type": "object",
            "description": "A new embedded object",
            "properties": properties,
        }));
    }
    let one = match forms.len() {
        0 => field.schema.clone(),
        1 => forms.remove(0),
        _ => json!({ "anyOf": forms }),
    };
    if field.single {
        one
    } else {
        json!({ "anyOf": [ { "type": "array", "items": one }, one ] })
    }
}

/// Every object of a definition that says nothing about its keys, as one that may have any:
/// client generators read a bare `"type": "object"` as an object without keys (#2004).
fn open_objects(schema: &mut Value) {
    match schema {
        Value::Object(map) => {
            if map.get("type").is_some_and(|t| t == "object")
                && ![
                    "properties",
                    "additionalProperties",
                    "allOf",
                    "anyOf",
                    "oneOf",
                ]
                .iter()
                .any(|k| map.contains_key(*k))
            {
                map.insert("additionalProperties".into(), true.into());
            }
            map.values_mut().for_each(open_objects);
        }
        Value::Array(values) => values.iter_mut().for_each(open_objects),
        _ => {}
    }
}

/// JSON as YAML, keys in the same order.
fn yaml(value: &Value) -> yaml_rust2::Yaml {
    use yaml_rust2::Yaml;
    match value {
        Value::Null => Yaml::Null,
        Value::Bool(b) => Yaml::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Yaml::Integer(i),
            None => Yaml::Real(n.to_string()),
        },
        Value::String(s) => Yaml::String(s.clone()),
        Value::Array(values) => Yaml::Array(values.iter().map(yaml).collect()),
        Value::Object(map) => Yaml::Hash(
            map.iter()
                .map(|(k, v)| (Yaml::String(k.clone()), yaml(v)))
                .collect(),
        ),
    }
}

/// An OpenAPI 3.1 definition of the API, from the same datasets.
fn openapi(entry: &Entry, base: &str, sets: &[ApiSet], security: Security) -> Value {
    let param = |name: &str, place: &str, schema: Value, description: &str| json!({ "name": name, "in": place, "required": place == "path", "schema": schema, "description": description });
    let error = json!({ "description": "An error (RFC 9457)", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } });
    let mut paths = Map::new();
    let mut schemas = Map::new();
    schemas.insert(
        "Reference".into(),
        json!({
            "type": "object",
            "description": "A record of another dataset",
            "required": ["id", "type"],
            "properties": {
                "id": { "type": "string", "format": "uri" },
                "type": { "type": "string", "format": "uri" },
                "label": { "type": "string" },
            },
        }),
    );
    paths.insert(
        "/v1".into(),
        json!({ "get": {
            "operationId": "datasets",
            "summary": "The datasets",
            "responses": { "200": { "description": "The datasets", "content": { JSON: { "schema": { "type": "object" } } } } },
        }}),
    );
    // Asked with a format the API has not: 406 (#1305).
    let unsupported = json!({ "description": "A format f does not name (RFC 9457)", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } });
    let timeout = param(
        "timeout",
        "query",
        json!({ "type": "string", "examples": ["30", "500ms", "2m"] }),
        "How long the request may take: seconds, or with ms, s or m; never more than the server's timeout",
    );
    // The query parameters of a write of one record, as it takes them (#1430).
    let write_params = |method: WriteMethod| -> Vec<Value> {
        write::params_of(method)
            .iter()
            .map(|name| match *name {
                "graph" => param("graph", "query", json!({ "type": "string", "format": "uri" }), "The named graph to write it to, when the default graph is the union of all graphs"),
                "dry" => param("dry", "query", json!({ "type": "boolean", "default": false }), "true: every check of the write, and nothing written; the answer (200) says what would be"),
                "timeout" => param("timeout", "query", json!({ "type": "string", "examples": ["30", "500ms", "2m"] }), "How long each query of the write may take (reading the record, checking it): seconds, or with ms, s or m; never more than the server's timeout"),
                other => param(other, "query", json!({ "type": "string" }), other),
            })
            .collect()
    };
    // A dry run's answer (#82): what the write would do.
    let dry_run = json!({ "description": "With dry=true: what the write would do, and nothing written", "content": { JSON: { "schema": {
        "type": "object",
        "properties": {
            "dry": { "type": "boolean" },
            "id": { "type": "string", "format": "uri" },
            "created": { "type": "boolean" },
            "violations": { "type": "array", "items": { "type": "object" } },
            "referencedBy": { "type": "integer", "description": "With dry=true, for a DELETE: the links to the record it leaves" },
            "stays": { "type": "object", "description": "With dry=true, what the write leaves behind. For a DELETE, when the record keeps values that the class's fields don't show: the classes it stays in (class, title) and how many values. For any write, nested: how many nested blank nodes lose their link from the record and stay, because something else links to them or they have triples in a graph the caller may not change" },
        },
    } } } });
    let forbidden = json!({ "description": "The write changes a graph the caller may not write, or row-level rules limit what the caller sees of the dataset (RFC 9457)", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } });
    // The names of the schemas of the writes' bodies, besides the records' own.
    let mut taken: HashSet<String> = sets.iter().map(|s| schema_name(&s.slug)).collect();
    let mut free = |mut name: String| {
        while !taken.insert(name.clone()) {
            name.push('_');
        }
        name
    };
    for set in sets {
        // GeoJSON only for a dataset with a geometry (else 400).
        let format = if set.geometry.is_some() {
            param(
                "f",
                "query",
                json!({ "type": "string", "enum": ["jsonld", "json", "geojson", "csv"] }),
                "jsonld (the default); json, without @context; geojson; csv",
            )
        } else {
            param(
                "f",
                "query",
                json!({ "type": "string", "enum": ["jsonld", "json", "csv"] }),
                "jsonld (the default); json, without @context; csv",
            )
        };
        // The answers in the formats besides JSON(-LD): GeoJSON and CSV (#1305).
        let others = |geojson: &str| {
            let mut m = Map::new();
            if set.geometry.is_some() {
                m.insert(
                    GEOJSON.into(),
                    json!({ "schema": { "type": "object", "description": geojson } }),
                );
            }
            m.insert("text/csv".into(), json!({ "schema": { "type": "string", "description": "A header row of id, type and the keys, then a row per record" } }));
            m
        };
        let name = schema_name(&set.slug);
        let mut properties = Map::new();
        properties.insert("id".into(), json!({ "type": "string", "format": "uri" }));
        properties.insert("type".into(), json!({ "type": "string", "format": "uri" }));
        // The body of a POST or PUT, and of a PATCH, where null takes a key's values away.
        let mut input = Map::new();
        input.insert("id".into(), json!({ "type": "string", "format": "uri", "description": "The record's IRI. A new record without one is given one" }));
        input.insert("type".into(), json!({ "type": "string", "format": "uri", "description": "The dataset's class; may be left out", "examples": [set.class.as_str()] }));
        let mut change = input.clone();
        for field in &set.fields {
            let mut schema = key_schema(sets, field);
            if field.predicate.is_some() {
                let given = input_schema(sets, field);
                change.insert(
                    field.key.clone(),
                    json!({ "anyOf": [ given, { "type": "null" } ] }),
                );
                input.insert(field.key.clone(), given);
            } else {
                schema["readOnly"] = true.into();
            }
            properties.insert(field.key.clone(), schema);
        }
        let mut record = json!({
            "type": "object",
            "title": set.title,
            "required": ["id", "type"],
            "properties": properties,
        });
        if let Some(d) = &set.description {
            record["description"] = d.as_str().into();
        }
        schemas.insert(name.clone(), record);
        let input_name = free(format!("{name}Input"));
        schemas.insert(
            input_name.clone(),
            json!({
                "type": "object",
                "description": format!("{}: a record to write. Every key may be left out", set.title),
                "properties": input,
            }),
        );
        let change_name = free(format!("{name}Patch"));
        schemas.insert(
            change_name.clone(),
            json!({
                "type": "object",
                "description": format!("{}: the keys to change; null removes a key's values", set.title),
                "properties": change,
            }),
        );
        let mut list_params = vec![
            format.clone(),
            param(
                "limit",
                "query",
                json!({ "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT }),
                "Records per page",
            ),
            param(
                "offset",
                "query",
                json!({ "type": "integer", "minimum": 0, "default": 0 }),
                "Records to skip",
            ),
        ];
        list_params.push(timeout.clone());
        if set.label.is_some() {
            list_params.push(param(
                "q",
                "query",
                json!({ "type": "string" }),
                "Text the label contains, regardless of case",
            ));
        }
        if set.geometry.is_some() {
            list_params.push(param(
                "bbox",
                "query",
                json!({ "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 6 }),
                "Records whose geometry meets this box (CRS84): min lon, min lat, max lon, max lat",
            ));
            // One parameter with commas, as the endpoint reads it: by default a list is sent as
            // a parameter per number (#2003).
            if let Some(bbox) = list_params.last_mut() {
                bbox["style"] = "form".into();
                bbox["explode"] = false.into();
            }
        }
        for field in &set.fields {
            list_params.push(param(
                &field.key,
                "query",
                json!({ "type": "string" }),
                "Records with this value (as text; an IRI for references)",
            ));
        }
        let page = json!({
            "type": "object",
            "properties": {
                "@context": { "type": "object" },
                "@graph": { "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") } },
                "records": { "type": "array", "items": { "$ref": format!("#/components/schemas/{name}") }, "description": "With f=json, instead of @graph" },
                "next": { "type": "string", "format": "uri" },
                "prev": { "type": "string", "format": "uri" },
            },
        });
        let mut page_content = Map::new();
        page_content.insert(JSON_LD.into(), json!({ "schema": page }));
        page_content.insert(JSON.into(), json!({ "schema": page }));
        page_content.extend(others("A FeatureCollection of the page's records"));
        let mut one_content = Map::new();
        let one = json!({ "$ref": format!("#/components/schemas/{name}") });
        one_content.insert(JSON_LD.into(), json!({ "schema": one }));
        one_content.insert(JSON.into(), json!({ "schema": one }));
        one_content.extend(others("The record as a Feature"));
        let if_match = param(
            "If-Match",
            "header",
            json!({ "type": "string" }),
            "The ETag the record was read with: the write is refused (412) when it changed since",
        );
        // The record's id and its ETag, then the write's query parameters (#1430).
        let on_record = |method: WriteMethod| -> Vec<Value> {
            let mut list = vec![
                param(
                    "id",
                    "path",
                    json!({ "type": "string" }),
                    "The record's IRI, percent-encoded",
                ),
                if_match.clone(),
            ];
            list.extend(write_params(method));
            list
        };
        let record_ref = json!({ "$ref": format!("#/components/schemas/{name}") });
        let input_ref = json!({ "$ref": format!("#/components/schemas/{input_name}") });
        let change_ref = json!({ "$ref": format!("#/components/schemas/{change_name}") });
        let body = json!({ "required": true, "content": { JSON: { "schema": input_ref }, JSON_LD: { "schema": input_ref } } });
        let written = json!({ JSON_LD: { "schema": record_ref } });
        // A PUT or PATCH answers 200 with the record, or with dry=true the dry run's JSON.
        let with_dry = |written: &Value| {
            let mut content = written.clone();
            content[JSON] = dry_run["content"][JSON].clone();
            content
        };
        let problem = json!({ "description": "A key cannot be written: unknown, read-only, or a value that is not of its datatype; or the write adds a violation of the shapes, to a dataset set to refuse those (onViolation)", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } });
        let refused = json!({ "description": "The write adds a violation of the shapes, to a dataset set to refuse those (onViolation)", "content": problem["content"] });
        // A record that breaks its shapes is written and flagged, unless the dataset refuses it.
        let flagged = json!({ "TripleTrail-Violations": { "description": "How many violations of the dataset's own shapes the record as written has (a dry run lists them in violations)", "schema": { "type": "integer" } } });
        paths.insert(
            format!("/v1/{}", set.slug),
            json!({
                "get": {
                    "operationId": format!("list-{}", set.slug),
                    "summary": format!("{}: records", set.title),
                    "parameters": list_params,
                    "responses": {
                        "200": { "description": "A page of records", "content": page_content },
                        "400": error,
                        "406": unsupported,
                    },
                },
                "post": {
                    "operationId": format!("create-{}", set.slug),
                    "summary": format!("{}: a new record, its IRI in id", set.title),
                    "parameters": write_params(WriteMethod::Create),
                    "requestBody": body,
                    "responses": {
                        "200": dry_run,
                        "201": { "description": "The record as written", "content": written, "headers": flagged },
                        "400": error,
                        "403": forbidden,
                        "409": error,
                        "422": problem,
                    },
                },
            }),
        );
        paths.insert(
            format!("/v1/{}/{{id}}", set.slug),
            json!({ "get": {
                "operationId": format!("get-{}", set.slug),
                "summary": format!("{}: one record", set.title),
                "parameters": [
                    param("id", "path", json!({ "type": "string" }), "The record's IRI, percent-encoded"),
                    format,
                    timeout,
                ],
                "responses": {
                    "200": { "description": "The record", "content": one_content },
                    "404": error,
                    "406": unsupported,
                },
            },
            "put": {
                "operationId": format!("replace-{}", set.slug),
                "summary": format!("{}: replace the record's keys (a key left out loses its values), or make the record", set.title),
                "parameters": on_record(WriteMethod::Replace),
                "requestBody": body,
                "responses": {
                    "200": { "description": "The record as written; with dry=true, what the write would do (JSON)", "content": with_dry(&written), "headers": flagged },
                    "201": { "description": "The record, made", "content": written, "headers": flagged },
                    "400": error,
                    "403": forbidden,
                    "412": error,
                    "422": problem,
                },
            },
            "patch": {
                "operationId": format!("change-{}", set.slug),
                "summary": format!("{}: change the keys in the body (null removes a key's values)", set.title),
                "parameters": on_record(WriteMethod::Change),
                "requestBody": { "required": true, "content": { "application/merge-patch+json": { "schema": change_ref }, JSON: { "schema": change_ref } } },
                "responses": {
                    "200": { "description": "The record as written; with dry=true, what the write would do (JSON)", "content": with_dry(&written), "headers": flagged },
                    "400": error,
                    "403": forbidden,
                    "404": error,
                    "412": error,
                    "422": problem,
                },
            },
            "delete": {
                "operationId": format!("delete-{}", set.slug),
                "summary": format!("{}: remove the record's type and keys", set.title),
                "parameters": on_record(WriteMethod::Delete),
                "responses": { "200": dry_run, "204": { "description": "Removed" }, "400": error, "403": forbidden, "404": error, "412": error, "422": refused },
            }}),
        );
    }
    schemas.insert(
        "Problem".into(),
        json!({
            "type": "object",
            "description": "Why a request was refused (RFC 9457); a refused write's or a dry run's violations are items of errors",
            "properties": {
                "type": { "type": "string" },
                "title": { "type": "string" },
                "status": { "type": "integer" },
                "detail": { "type": "string" },
                "resultCount": { "type": "integer", "description": "How many violations a refused write adds; errors lists at most 100" },
                "truncated": { "type": "boolean", "description": "Whether errors leaves some out" },
                "errors": { "type": "array", "items": { "type": "object", "properties": {
                    "key": { "type": "string" },
                    "focusNode": { "type": "string", "format": "uri", "description": "The resource that breaks the shape, for a refused write; left out when the caller may not read it" },
                    "judgedNode": { "type": "string", "format": "uri", "description": "The resource the write affected, when it is another one" },
                    "resultPath": { "type": "string", "description": "The path of the shape, as in SPARQL, when it is not of a key" },
                    "value": {},
                    "constraint": { "type": "string", "description": "The SHACL constraint, as sh:minCount" },
                    "message": { "type": "string" },
                    "shape": { "type": "string" },
                } } },
            },
        }),
    );
    let mut tags = vec![json!({ "name": "Datasets", "description": "The datasets of the API" })];
    for set in sets {
        let mut tag = json!({ "name": set.title });
        if let Some(d) = &set.description {
            tag["description"] = d.as_str().into();
        }
        tags.push(tag);
    }
    // A tag per dataset, and a description of each operation (as linters ask).
    for (path, item) in paths.iter_mut() {
        let set = path
            .strip_prefix("/v1/")
            .map(|p| p.split('/').next().unwrap_or(p));
        let tag = set
            .and_then(|slug| sets.iter().find(|s| s.slug == slug))
            .map_or("Datasets".to_owned(), |s| s.title.clone());
        let one = path.ends_with("{id}");
        let Value::Object(item) = item else { continue };
        for (method, op) in item.iter_mut() {
            let description = match (method.as_str(), set.is_some(), one) {
                ("get", false, _) => {
                    "The datasets of the API, one per node shape with a target class, with their URLs."
                }
                ("get", true, false) => {
                    "A page of the dataset's records, in the store's order, filtered by the parameters. The answer links the next and previous pages."
                }
                ("post", ..) => {
                    "Makes a record, with its IRI as id. It is validated against the dataset's own shapes first."
                }
                ("get", true, true) => "One record, with its ETag.",
                ("put", ..) => {
                    "Replaces the record's writable keys, validated against the dataset's own shapes first. A key the body leaves out loses its values. What a read of the record does not give stays, or the write is refused (422)."
                }
                ("patch", ..) => {
                    "Changes the keys in the body (JSON Merge Patch), validated against the dataset's own shapes first."
                }
                ("delete", ..) => "Removes the record's type and the values of its writable keys.",
                _ => continue,
            };
            if let Value::Object(op) = op {
                op.insert("description".into(), description.into());
                op.insert("tags".into(), json!([tag]));
            }
        }
    }
    // Many records in one transaction (#1152).
    let refused = json!({ "type": "boolean", "description": "true: the dataset refuses writes that add a violation of its shapes (onViolation), and this adds one" });
    let others = json!({ "type": "array", "items": { "type": "object" }, "description": "The violations of a refused write that are of none of its records" });
    let result = json!({
        "type": "object",
        "required": ["index", "status"],
        "properties": {
            "index": { "type": "integer", "description": "The operation's place in the batch, from 0" },
            "status": { "type": "integer", "description": "What the operation's own request answers: 201, 200 or 204 when written; its error; 424 when another operation failed" },
            "id": { "type": "string", "format": "uri" },
            "created": { "type": "boolean", "description": "With dry=true" },
            "etag": { "type": "string" },
            "record": { "type": "object", "description": "The record as written (not for a DELETE)" },
            "violations": { "type": "array", "items": { "type": "object" }, "description": "Shape results of the record as written: flagged, not refused" },
            "referencedBy": { "type": "integer", "description": "With dry=true, for a DELETE: the links to the record it leaves" },
            "stays": { "type": "object", "description": "With dry=true, what the write leaves behind. For a DELETE, when the record keeps values that the class's fields don't show: the classes it stays in (class, title) and how many values. For any write, nested: how many nested blank nodes lose their link from the record and stay, because something else links to them or they have triples in a graph the caller may not change" },
            "message": { "type": "string" },
            "refused": refused,
            "errors": { "type": "array", "items": { "type": "object" }, "description": "What is wrong per key (422), or the violations for which the dataset refuses the operation" },
        },
    });
    schemas.insert("BatchResult".into(), result);
    let batch_answer = |description: &str| {
        json!({ "description": description, "content": { JSON: { "schema": {
        "type": "object",
        "required": ["written", "results"],
        "properties": {
            "written": { "type": "boolean" },
            "dry": { "type": "boolean" },
            "detail": { "type": "string" },
            "refused": refused,
            "resultCount": { "type": "integer", "description": "How many violations a refused write adds; at most 100 are listed" },
            "errors": others,
            "results": { "type": "array", "items": { "$ref": "#/components/schemas/BatchResult" } },
        },
    } } } })
    };
    paths.insert(
        "/batch".into(),
        json!({ "post": {
            "operationId": "batch",
            "summary": "Write many records in one transaction",
            "description": format!("Creates (POST), replaces (PUT), changes (PATCH) and deletes (DELETE) up to {} records of any dataset in one transaction, each as its own request would. All or nothing: when one operation cannot be written, nothing is, the answer has that operation's status and the others say 424. A record is written by one operation at most.", batch::MAX_OPERATIONS),
            "tags": ["Datasets"],
            "parameters": [
                { "name": "dry", "in": "query", "description": "true: check the batch and write nothing", "schema": { "type": "boolean" } },
                { "name": "timeout", "in": "query", "description": "The longest each query of the batch may take (reading the records, checking them), as for a query; not a bound on the whole batch", "schema": { "type": "string" } },
            ],
            "requestBody": { "required": true, "content": { JSON: { "schema": {
                "type": "object",
                "required": ["operations"],
                "properties": { "operations": { "type": "array", "maxItems": batch::MAX_OPERATIONS, "items": {
                    "type": "object",
                    "required": ["method", "dataset"],
                    "properties": {
                        "method": { "enum": ["POST", "PUT", "PATCH", "DELETE"] },
                        "dataset": { "type": "string", "description": "The dataset, as in /v1/{dataset}" },
                        "id": { "type": "string", "format": "uri", "description": "The record's IRI (not encoded); for PUT, PATCH and DELETE" },
                        "record": { "type": "object", "description": "The body its own request would send, as the dataset's …Input (or, for a PATCH, …Patch) schema says; not for DELETE" },
                        "ifMatch": { "type": "string", "description": "The ETag the record must still have, as If-Match" },
                        "graph": { "type": "string", "format": "uri", "description": "For a POST on a union default graph: where the new record goes" },
                    },
                } } },
            } } } },
            "responses": {
                "200": batch_answer("Every operation written (or, with dry=true, writable)"),
                "400": batch_answer("The body or an operation is not well formed"),
                "403": batch_answer("An operation changes a graph the caller may not write"),
                "404": batch_answer("An operation names a dataset or record that does not exist"),
                "409": batch_answer("An operation conflicts with a record, or two write the same record"),
                "412": batch_answer("A record changed since its ETag was read"),
                "413": { "description": "More operations than a batch takes" },
                "422": batch_answer("A record's keys cannot be written, or the dataset refuses the batch for its shapes"),
            },
        }}),
    );
    // The rows of a CSV file as records (#1155).
    let import_answer = |description: &str| {
        json!({ "description": description, "content": { JSON: { "schema": {
        "type": "object",
        "required": ["written", "rows"],
        "properties": {
            "dry": { "type": "boolean" },
            "written": { "type": "boolean" },
            "detail": { "type": "string" },
            "refused": refused,
            "resultCount": { "type": "integer", "description": "How many violations a refused write adds; at most 100 are listed" },
            "errors": others,
            "columns": { "type": "array", "items": { "type": "object", "properties": {
                "column": { "type": "string" }, "key": { "type": ["string", "null"] },
                "decimal": { "enum": ["comma"], "description": "Its numbers were read with a decimal comma" } } } },
            "decimal": { "enum": ["comma", "point"], "description": "The decimal sign that the numbers were read with" },
            "warnings": { "type": "array", "items": { "type": "string" } },
            "created": { "type": "integer" },
            "updated": { "type": "integer" },
            "rejected": { "type": "integer" },
            "flagged": { "type": "integer", "description": "Shape results of the records, flagged, not refused" },
            "rows": { "type": "array", "items": { "type": "object", "properties": {
                "row": { "type": "integer", "description": "The row, from 1 under the header" },
                "line": { "type": "integer", "description": "Its line in the file" },
                "action": { "enum": ["create", "update", "reject"] },
                "status": { "type": "integer" },
                "id": { "type": "string", "format": "uri" },
                "message": { "type": "string" },
                "refused": refused,
                "errors": { "type": "array", "items": { "type": "object" } },
                "violations": { "type": "array", "items": { "type": "object" } },
            } } },
        },
    } } } })
    };
    paths.insert(
        "/import".into(),
        json!({ "post": {
            "operationId": "import",
            "summary": "Create or change records from a CSV file",
            "description": format!("Writes the rows of a CSV file (a header line, up to {} rows, `,` or `;` between cells) as records of one dataset, in one transaction, through the batch. Each column goes to the key `columns` names, else to the key of its name; a row whose id is a record changes it (PATCH), any other row is a new record (POST). Several values of a key are separated by `|` in a cell.", batch::MAX_OPERATIONS),
            "tags": ["Datasets"],
            "parameters": [
                { "name": "dry", "in": "query", "description": "true: report what each row would do and write nothing", "schema": { "type": "boolean" } },
                { "name": "timeout", "in": "query", "description": "As for the batch", "schema": { "type": "string" } },
            ],
            "requestBody": { "required": true, "content": { JSON: { "schema": {
                "type": "object",
                "required": ["dataset", "csv"],
                "properties": {
                    "dataset": { "type": "string", "description": "The dataset, as in /v1/{dataset}" },
                    "csv": { "type": "string", "description": "The file's text" },
                    "columns": { "type": "object", "description": "Per column header: a key, key@lang for a key of texts by language, id, or null to leave it out", "additionalProperties": { "type": ["string", "null"] } },
                    "graph": { "type": "string", "format": "uri", "description": "The named graph that the new records go to, when the default graph is the union of all graphs; without it, the default graph" },
                    "decimal": { "type": "string", "enum": ["comma", "point"], "description": "The decimal sign of the numbers in the file; found from them when left out" },
                },
            } } } },
            "responses": {
                "200": import_answer("Every row written (or, with dry=true, writable)"),
                "400": { "description": "The body, the CSV or the mapping is not well formed" },
                "403": import_answer("A row changes a graph the caller may not write"),
                "404": { "description": "No such dataset" },
                "409": import_answer("A row conflicts with a record, or two rows write the same record"),
                "413": { "description": "More rows than an import takes" },
                "422": import_answer("A row's values cannot be written, or the dataset refuses the rows for its shapes"),
            },
        }}),
    );
    let mut definition = json!({
        "openapi": "3.1.0",
        "info": {
            "title": format!("{}: REST API", entry.name),
            "version": "1",
            "description": "Generated from the dataset's shapes (the rest-api reader).",
            "contact": { "name": entry.name, "url": base },
        },
        "servers": [ { "url": base } ],
        "tags": tags,
        "paths": paths,
        "components": { "schemas": schemas },
    });
    open_objects(&mut definition);
    security.describe(
        &mut definition,
        &json!({ "$ref": "#/components/schemas/Problem" }),
    );
    definition
}

/// A schema name OpenAPI accepts: `operational-point` → `OperationalPoint`.
fn schema_name(slug: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in slug.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(if upper { c.to_ascii_uppercase() } else { c });
            upper = false;
        } else {
            upper = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{camel, kebab, schema_name};

    /// What is kept for every request is not made short by the client that first asks for it
    /// (ent#251): the same collections and classes come out when that client has left.
    #[test]
    fn a_client_that_left_leaves_what_is_kept_whole() {
        use crate::stop::{Stop, enter};
        use tripletrail::oxigraph::io::RdfFormat;
        use tripletrail::shapes::Reader;
        // Stations have a geometry of their own, and a link to one that has another: the
        // second way is left out once a query says that no station needs it.
        let ttl: String = (0..50)
            .map(|i| {
                format!(
                    "<urn:s{i}> a <urn:Station> ; <urn:next> <urn:s{}> ; \
                     <http://www.opengis.net/ont/geosparql#hasGeometry> <urn:g{i}> .\n\
                     <urn:g{i}> <http://www.opengis.net/ont/geosparql#asWKT> \
                     \"POINT({i} 1)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n",
                    (i + 1) % 50
                )
            })
            .collect();
        let made = |left: bool| {
            let engine = tripletrail::Engine::new_tripletrail();
            engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
            let server = crate::Server::bind(
                "127.0.0.1:0",
                vec![("kg".to_owned(), engine)],
                crate::Options::default(),
            )
            .unwrap();
            let state = std::sync::Arc::clone(&server.state);
            let entry = std::sync::Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
            let (stop, _) = Stop::new(None);
            let _answering = enter(Some(std::sync::Arc::clone(&stop)));
            if left {
                stop.gone();
            }
            let view = crate::View::of(&crate::Context::default());
            let sets = super::sets_for(&state, &entry, &view, Reader::Search).unwrap();
            let (collections, _) =
                crate::ogc::collections_for(&state, &entry, Reader::Map).unwrap();
            assert!(!sets.is_empty() && !collections.is_empty());
            let ways: Vec<String> = collections
                .iter()
                .map(|c| c.geometry.pattern("?f", "?g"))
                .collect();
            (sets.len(), ways)
        };
        let whole = made(false);
        assert!(!whole.1.iter().any(|w| w.contains("UNION")), "{whole:?}");
        assert_eq!(made(true), whole);
    }

    /// After a write, the Search API's classes are made again on a thread (#1466): a request
    /// waits a moment for them, and past that answers those kept from before the write; one
    /// refresh runs at a time, and a later request has the class the write added.
    #[test]
    fn the_class_list_after_a_write_is_the_kept_one_until_it_is_made_again() {
        use std::sync::Arc;
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                 ex:a a ex:Station ; rdfs:label \"Aalst\" .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine)],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let classes = || -> Vec<String> {
            let r = ureq::get(&format!("{base}/kg/search/classes"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            let body: serde_json::Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
            body["classes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["class"].as_str().unwrap().to_owned())
                .collect()
        };
        let station = "http://example.com/Station".to_owned();
        let depot = "http://example.com/Depot".to_owned();
        assert_eq!(classes(), std::slice::from_ref(&station));
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let key: super::SetKey = (None, tripletrail::shapes::Reader::Search.name(), Vec::new());
        let refreshing = || entry.readers.refreshing.lock().unwrap().contains(&key);
        // As while a refresh runs that takes longer than a request waits: none other starts,
        // and the kept classes answer.
        entry.readers.refreshing.lock().unwrap().insert(key.clone());
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string("INSERT DATA { <http://example.com/d> a <http://example.com/Depot> }")
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(
            classes(),
            std::slice::from_ref(&station),
            "the kept classes"
        );
        assert_eq!(
            classes(),
            std::slice::from_ref(&station),
            "no refresh of its own"
        );
        // Once that refresh is over, the next request starts one, which a dataset this small
        // finishes while the request waits.
        entry.readers.refreshing.lock().unwrap().remove(&key);
        let now = classes();
        assert!(now.contains(&depot) && now.contains(&station), "{now:?}");
        assert!(!refreshing());
        // With as many refreshes of other keys running as may run at once, a request makes
        // the classes itself and starts none.
        let others: Vec<super::SetKey> = (0..super::REFRESHES)
            .map(|i| (Some(i as u64 + 1), "other", Vec::new()))
            .collect();
        entry.readers.refreshing.lock().unwrap().extend(others);
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Authorization", "Bearer t")
            .set("Content-Type", "application/sparql-update")
            .send_string("INSERT DATA { <http://example.com/y> a <http://example.com/Yard> }")
            .unwrap();
        assert_eq!(r.status(), 200);
        let now = classes();
        assert!(
            now.contains(&"http://example.com/Yard".to_owned()),
            "{now:?}"
        );
        assert!(!refreshing());
        assert_eq!(
            entry.readers.refreshing.lock().unwrap().len(),
            super::REFRESHES
        );
    }

    #[test]
    fn names() {
        assert_eq!(kebab("OperationalPoint"), "operational-point");
        assert_eq!(kebab("SoL_Track"), "so-l-track");
        assert_eq!(camel("is open"), "isOpen");
        assert_eq!(camel("Track gauge (mm)"), "trackGaugeMm");
        assert_eq!(camel("Name"), "name");
        assert_eq!(camel("opName"), "opName");
        assert_eq!(camel("名"), "");
        assert_eq!(schema_name("operational-point"), "OperationalPoint");
        assert_eq!(super::accent_free("<->"), "<->");
    }

    /// `q` finds a label whatever the case and accents of either (#1769).
    #[test]
    fn a_label_is_found_without_its_accents() {
        let finds = |q: &str, label: &str| {
            regex::RegexBuilder::new(&super::accent_free(q))
                .case_insensitive(true)
                .size_limit(1_000_000)
                .build()
                .unwrap()
                .is_match(label)
        };
        for (q, label) in [
            ("koln (h", "Köln (Hbf)"),
            ("KÖLN", "Koln"),
            ("liege", "Lie\u{300}ge"),
            ("lie\u{300}ge", "Liège"),
            ("strasse", "Große Straße"),
            ("Straße", "STRASSE"),
            ("aero", "Ærøskøbing"),
            ("ærø", "Aeroskobing"),
            ("angstrom", "Ångström"),
            ("μαρμαρο", "μάρμαρο"),
        ] {
            assert!(finds(q, label), "{q} in {label}");
        }
        assert!(!finds("koln", "Kln"));
        assert!(!finds("a.b", "axb"));
        // A whole sentence stays well under the evaluator's limit for a pattern.
        assert!(finds(&"é".repeat(200), &"e".repeat(200)));
    }

    /// A page reads its records' keys with a few patterns whatever their number (#883): one
    /// for the keys of one predicate, one per first predicate of the keys of two, and one per
    /// other key; and only the keys asked for.
    /// The keys of a node shape's property shapes, each with its path in short.
    fn keys_of(properties: &str) -> Vec<(String, String)> {
        use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
        use tripletrail::oxigraph::model::{Graph, Triple};
        let shapes = format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.org/> .
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .
             ex:S a sh:NodeShape ; sh:targetClass ex:C ; sh:property {properties} ."
        );
        let mut graph = Graph::new();
        for quad in RdfParser::from_format(RdfFormat::Turtle).for_slice(shapes.as_bytes()) {
            graph.insert(&Triple::from(quad.unwrap()));
        }
        let mut keys: Vec<_> = super::make_sets(&graph, &Graph::new())[0]
            .fields
            .iter()
            .map(|f| {
                (
                    f.key.clone(),
                    f.path
                        .replace("http://example.org/", "")
                        .replace(['<', '>'], ""),
                )
            })
            .collect();
        keys.sort();
        keys
    }

    // #1735, #1753, #1755: the same key at every load, whatever the blank nodes are called.
    #[test]
    fn a_property_has_one_key_that_no_other_shape_changes() {
        let pairs = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(k, p)| ((*k).to_owned(), (*p).to_owned()))
                .collect()
        };
        for _ in 0..20 {
            assert_eq!(
                keys_of(
                    "[ sh:path ( ex:geo ex:wkt ) ; sh:name \"the location\" ] , [ sh:path ( ex:geo ex:crs ) ] ,
                     [ sh:path [ sh:alternativePath ( ex:a ex:b ) ] ] , [ sh:path ex:isOpen ] ,
                     [ sh:path [ sh:inversePath ex:from ] ; sh:name \"starts\" ] , [ sh:path ex:from ] ,
                     [ sh:path [ sh:zeroOrMorePath ex:part-of ] ] , [ sh:path ex:limit ]"
                ),
                pairs(&[
                    ("crs", "geo/crs"),
                    ("from", "from"),
                    ("from_inverse", "^(from)"),
                    ("isOpen", "isOpen"),
                    ("limit_", "limit"),
                    ("part-of", "(part-of)*"),
                    ("theLocation", "geo/wkt"),
                ])
            );
        }
        // A shape without a key adds none for a path that has one, and takes none: here the
        // paths' own keys are `wkt` (its name is taken) and none at all.
        let with = keys_of(
            "[ sh:path ex:isOpen ; tts:key \"open\" ; sh:order 9 ] , [ sh:path ex:isOpen ; sh:order 1 ] ,
             [ sh:path ex:name ; tts:key \"name\" ; sh:order 9 ] ,
             [ sh:path ( ex:geo ex:wkt ) ; sh:name \"Name\" ; sh:order 0 ] ,
             [ sh:path ( ex:other ex:name ) ; sh:order 0 ]",
        );
        assert_eq!(
            with,
            pairs(&[("name", "name"), ("open", "isOpen"), ("wkt", "geo/wkt")])
        );
    }

    #[test]
    fn a_page_reads_its_keys_in_a_few_patterns() {
        use super::{DIRECT, Plan, make_sets};
        use std::collections::HashSet;
        use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
        use tripletrail::oxigraph::model::{Graph, NamedNode, Triple};
        let shapes = r#"
            @prefix sh: <http://www.w3.org/ns/shacl#> .
            @prefix ex: <http://example.org/> .
            ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ;
              sh:property [ sh:path ex:name ] , [ sh:path ex:length ] , [ sh:path ex:gauge ] ,
                [ sh:path ( ex:system ex:voltage ) ] , [ sh:path ( ex:system ex:current ) ] ,
                [ sh:path [ sh:inversePath ex:track ] ] ,
                [ sh:path [ sh:alternativePath ( ex:a ex:b ) ] ; sh:name "a or b" ] .
        "#;
        let mut graph = Graph::new();
        for quad in RdfParser::from_format(RdfFormat::Turtle).for_slice(shapes.as_bytes()) {
            graph.insert(&Triple::from(quad.unwrap()));
        }
        let sets = make_sets(&graph, &Graph::new());
        let set = &sets[0];
        let key = |path: &str| {
            let path = path.replace("ex:", "http://example.org/");
            set.fields
                .iter()
                .position(|f| f.path.contains(&path))
                .unwrap()
        };
        let ex = |l: &str| NamedNode::new_unchecked(format!("http://example.org/{l}"));
        let records = [ex("t1"), ex("t2")];
        let records: Vec<&NamedNode> = records.iter().collect();
        let plan = Plan::of(&set.fields, None);
        let union = plan.union(set, &records, &[], &|_, _| true).unwrap();
        assert_eq!(union.matches(" UNION ").count() + 1, 4, "{union}");
        assert_eq!(plan.keys(DIRECT, Some(&ex("gauge"))), [key("ex:gauge")]);
        assert_eq!(
            plan.keys(DIRECT - 1, Some(&ex("current"))),
            [key("ex:current")]
        );
        assert!(plan.keys(DIRECT, Some(&ex("other"))).is_empty());
        assert_eq!(plan.keys(key("^") as i64, None), [key("^")]);
        // A record read key by key, without the key it has too many values of.
        let union = plan
            .union(set, &[], &records[..1], &|_, k| k != key("ex:name"))
            .unwrap();
        assert_eq!(union.matches(" UNION ").count() + 1, 6, "{union}");
        // Only the keys asked for.
        let only: HashSet<String> = [set.fields[key("ex:name")].key.clone()].into();
        let plan = Plan::of(&set.fields, Some(&only));
        let union = plan.union(set, &records, &[], &|_, _| true).unwrap();
        assert_eq!(union.matches(" UNION ").count(), 0, "{union}");
        assert!(Plan::of(&set.fields, Some(&HashSet::new())).is_empty());
    }
}
