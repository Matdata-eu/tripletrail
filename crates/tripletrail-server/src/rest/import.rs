//! `POST /{ds}/api/import` (#1155): the rows of a CSV file as records of one REST dataset,
//! written through the batch ([`super::batch`]) in one transaction.
//!
//! ```json
//! { "dataset": "station",
//!   "csv": "id,Name,Code\nhttps://…#BXC,Brussels-Central,BXC\n,Halle,HAL\n",
//!   "columns": { "Name": "label", "Code": "code" } }
//! ```
//!
//! `columns` maps a column (by its header) to a key of the dataset, to `id`, or to `null` to
//! leave it out; a column it does not name maps to the key of the same name (case aside), and
//! is left out when there is none. A key of `rdf:langString`s takes `key@lang` (`label@nl`).
//! A row whose `id` is a record of the dataset changes it (as a `PATCH`: its empty cells
//! leave the keys as they are); any other row is a new record (a `POST`, with the `id` when
//! the row has one). A cell of a key that takes several values lists them separated by `|`.
//!
//! A cell that says what a CSV of the record says now changes nothing (#2419), so that a file
//! that was downloaded and not changed leaves the data as it was: also a value with a `|` in
//! it, or one of several texts by language. The report has the values that each other cell
//! replaces, all of them, as the row's `before`, and those of its empty cells as `kept`.
//!
//! A column of a link (a key whose values are records of another dataset) takes the records'
//! IRIs, or (#1495) a key of theirs that names them: `{"key": "from", "match": "code"}` looks
//! each cell up among the target dataset's records by that key (a single-valued key of literals,
//! [`match_keys`]). A value no record has, or more than one has, rejects its row.
//!
//! `geometry` (#1496) makes the records' geometry from a latitude and a longitude, an X and a
//! Y in a CRS, or WKT ([`super::import_geometry`]), written as the OGC API writes a feature's.
//!
//! `dry=true` reports what would be created, changed or rejected, with the records' shape
//! results, and writes nothing. Without it the rows are written, all or nothing.

use super::import_geometry::Columns;
use super::search::{csv_text, unguarded};
use super::write::GeometryEdit;
use super::{ApiSet, Field, find, reference, sets};
use crate::View;
use crate::admin::Entry;
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tripletrail::oxigraph::model::{NamedNode, Term};

/// Where a column goes.
#[derive(Debug, Clone, PartialEq)]
enum Target {
    Id,
    /// A key, and the language of its texts for a key of `rdf:langString`s.
    Key(String, Option<String>),
}

/// The import (see the module documentation).
#[allow(clippy::too_many_arguments)]
pub(crate) fn import(
    state: &State,
    entry: &Entry,
    params: &Params,
    timeout: Option<Duration>,
    view: &View,
    body: &[u8],
    options: &tripletrail::UpdateOptions,
    quota: &dyn Fn() -> Result<(), HttpError>,
) -> Result<Reply, HttpError> {
    if let Some((name, _)) = params
        .0
        .iter()
        .find(|(n, _)| !matches!(n.as_str(), "dry" | "timeout"))
    {
        return Err(HttpError::bad_request(format!(
            "Unknown parameter {name}: this resource takes dry, timeout"
        )));
    }
    let dry = match params.get("dry") {
        None | Some("false") => false,
        Some("true") => true,
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "dry is true or false, not {other}"
            )));
        }
    };
    let request: Map<String, Value> = match serde_json::from_slice(body) {
        Ok(Value::Object(map)) => map,
        Ok(_) => return Err(HttpError::bad_request(SHAPE)),
        Err(e) => return Err(HttpError::bad_request(format!("Unreadable JSON: {e}"))),
    };
    if let Some(key) = request.keys().find(|k| {
        !matches!(
            k.as_str(),
            "dataset" | "csv" | "columns" | "geometry" | "decimal" | "graph"
        )
    }) {
        return Err(HttpError::bad_request(format!(
            "Unknown key {key}: {SHAPE}"
        )));
    }
    let slug = request
        .get("dataset")
        .and_then(Value::as_str)
        .ok_or_else(|| HttpError::bad_request(SHAPE))?;
    let text = request
        .get("csv")
        .and_then(Value::as_str)
        .ok_or_else(|| HttpError::bad_request(SHAPE))?;
    let asked = match request.get("decimal") {
        None | Some(Value::Null) => None,
        Some(sign) => crate::decimal_comma::asked(Some(sign.as_str().unwrap_or("that")))?,
    };
    // The graph that the new records go to (#2417).
    let graph = match request.get("graph") {
        None | Some(Value::Null) => None,
        Some(Value::String(g)) => Some(g.as_str()),
        Some(_) => return Err(HttpError::bad_request("graph is a graph IRI")),
    };
    let columns = match request.get("columns") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(HttpError::bad_request(
                "columns maps a column's header to a key, id or null",
            ));
        }
    };
    let all = sets(state, entry, view)?;
    let set = find(&all, slug)?;
    let Csv {
        delimiter,
        headers,
        mut rows,
        lines,
    } = read_csv(text)?;
    if rows.is_empty() {
        return Err(HttpError::bad_request(
            "The CSV has no rows under its header",
        ));
    }
    if rows.len() > super::batch::MAX_OPERATIONS {
        return Err(HttpError(
            413,
            format!(
                "The CSV has {} rows: at most {} are imported at once, send it in parts",
                rows.len(),
                super::batch::MAX_OPERATIONS
            ),
        ));
    }
    if let Some(name) = columns.keys().find(|c| !headers.contains(c)) {
        return Err(HttpError::bad_request(format!(
            "columns names {name}, which is no column of the CSV"
        )));
    }
    let geometry = Columns::read(request.get("geometry"), &headers)?;
    let geometry_columns = geometry.as_ref().map(Columns::columns).unwrap_or_default();
    // The predicates a geometry is written through, as the OGC API's writes do (#1496).
    let steps = match &geometry {
        None => Vec::new(),
        Some(_) => set
            .geometry
            .as_ref()
            .and_then(|ways| ways.path())
            .and_then(crate::ogc::write::way_steps)
            .ok_or_else(|| {
                HttpError::bad_request(match &set.geometry {
                    None => format!("{} has no geometry: its shape has no tts:geometry", set.slug),
                    Some(_) => format!(
                        "{}'s geometry is read through a path that is not one or two properties: it cannot be written",
                        set.slug
                    ),
                })
            })?,
    };
    let targets = mapping(set, &headers, &columns, &geometry_columns)?;
    // Each row would be a record with nothing but its class (#2647).
    if geometry_columns.is_empty() && targets.iter().all(Option::is_none) {
        return Err(HttpError::bad_request(format!(
            "No column of the CSV goes to a key of {}, so there is nothing to import: its columns \
             are {}, its keys {}{}",
            set.slug,
            headers.join(", "),
            keys(set),
            if headers.iter().any(|h| h.contains('\t')) {
                ". The cells are separated by tabs: separate them by , or ;"
            } else {
                ""
            }
        )));
    }
    let matched = matching(&all, set, &headers, &columns, &targets)?;
    let commas = read_commas(set, delimiter, &headers, &mut rows, &targets, asked);
    // Each matched column's values, looked up once: value → the records that have it.
    let mut found: Vec<HashMap<String, Vec<String>>> = vec![HashMap::new(); headers.len()];
    for (c, m) in matched.iter().enumerate() {
        if let Some((target, key)) = m {
            let field = set_field(set, &targets[c]);
            let values: HashSet<&str> = rows
                .iter()
                .flat_map(|r| cells(field, r[c].trim()))
                .collect();
            found[c] = lookup(entry, target, key, values, timeout, view)?;
        }
    }
    let id_column = targets.iter().position(|t| t == &Some(Target::Id));
    // The rows' ids that are records of the dataset already: those rows change them.
    let existing = match id_column {
        Some(c) => existing(entry, set, rows.iter().map(|r| r[c].trim()), timeout, view)?,
        None => HashSet::new(),
    };
    // What the records have now of the keys the file gives (#2419).
    let given: Vec<&Field> = (set.fields.iter())
        .filter(|f| {
            (targets.iter()).any(|t| matches!(t, Some(Target::Key(key, _)) if *key == f.key))
        })
        .collect();
    let now = current(entry, &existing, &given, timeout, view)?;
    let mut before: Vec<Option<[Map<String, Value>; 2]>> = vec![None; rows.len()];
    let mut operations = Vec::with_capacity(rows.len());
    let mut actions = Vec::with_capacity(rows.len());
    // Rows whose matched links name no record, or more than one: rejected here (#1495).
    let mut unmatched: Vec<Option<Vec<Value>>> = vec![None; rows.len()];
    // Each operation's geometry, and each row's as WGS 84 WKT for the report (#1496).
    let mut edits: Vec<Option<GeometryEdit>> = Vec::with_capacity(rows.len());
    let mut shown: Vec<Option<String>> = vec![None; rows.len()];
    // The other cells of those rejected rows, to say what is wrong with them too (#2021).
    let mut rest: Vec<(usize, Value, Option<GeometryEdit>)> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut edit = None;
        if let Some(columns) = &geometry {
            match columns.geometry(row, &headers) {
                Ok(None) => {}
                Ok(Some((geom, wkt))) => {
                    edit = Some(GeometryEdit {
                        steps: steps.clone(),
                        geometry: Some(geom),
                    });
                    shown[i] = Some(wkt);
                }
                Err((value, message)) => {
                    unmatched[i].get_or_insert_with(Vec::new).push(json!({
                        "key": "geometry",
                        "value": value,
                        "message": message,
                    }));
                }
            }
        }
        let id = id_column.map(|c| row[c].trim()).filter(|id| !id.is_empty());
        let update = id.is_some_and(|id| existing.contains(id));
        // A geometry that the record has already is not written again (#2420).
        let mut placed = None;
        if update
            && let Some(GeometryEdit {
                steps,
                geometry: Some(new),
            }) = &edit
            && let Some(named) = id.and_then(|id| NamedNode::new(id).ok())
            && super::write::has_geometry(entry, view, &named, steps, new)?
        {
            edit = None;
            placed = shown[i].take();
        }
        let mut record = Map::new();
        // Each key's cells, with the language of the column.
        let mut texts: HashMap<&str, Vec<(Option<&str>, String)>> = HashMap::new();
        for (c, (cell, target)) in row.iter().zip(&targets).enumerate() {
            let Some(Target::Key(key, lang)) = target else {
                continue;
            };
            let cell = unguarded(cell.trim());
            if cell.is_empty() {
                continue;
            }
            let field = set.fields.iter().find(|f| &f.key == key);
            let resolved;
            let cell = match &matched[c] {
                Some((target, by)) => {
                    let mut iris = Vec::new();
                    let faults = unmatched[i].as_ref().map_or(0, Vec::len);
                    for v in cells(field, cell) {
                        match found[c].get(v).map(Vec::as_slice) {
                            Some([one]) => iris.push(one.clone()),
                            other => unmatched[i].get_or_insert_with(Vec::new).push(json!({
                                "key": key,
                                "value": v,
                                "message": match other.map_or(0, <[String]>::len) {
                                    0 => format!("no {} has {by} {v}", target.title),
                                    n => format!("{n} records of {} have {by} {v}", target.title),
                                },
                            })),
                        }
                    }
                    if unmatched[i].as_ref().map_or(0, Vec::len) > faults {
                        continue;
                    }
                    resolved = iris.join("|");
                    resolved.as_str()
                }
                None => cell,
            };
            texts
                .entry(key)
                .or_default()
                .push((lang.as_deref(), cell.to_owned()));
            let value = value(field, cell, lang.as_deref());
            match (record.get_mut(key), value) {
                // Two columns of one key of texts: one per language.
                (Some(Value::Object(old)), Value::Object(new)) => old.extend(new),
                (_, value) => {
                    record.insert(key.clone(), value);
                }
            }
        }
        if update {
            let (mut replaced, mut kept) = (Map::new(), Map::new());
            for field in &given {
                let held = id.and_then(|id| now.get(&(id.to_owned(), field.key.clone())));
                let held = held.map_or(&[][..], Vec::as_slice);
                let values = || Value::Array(held.iter().map(shown_value).collect());
                let Some(texts) = texts.get(field.key.as_str()) else {
                    if !held.is_empty() {
                        kept.insert(field.key.clone(), values());
                    }
                    continue;
                };
                if says(set, field, texts, held) {
                    record.remove(&field.key);
                    continue;
                }
                if let Some(Value::Object(by)) = record.get_mut(&field.key)
                    && field.lang()
                {
                    keep_languages(by, held);
                }
                replaced.insert(field.key.clone(), values());
            }
            if let Some(wkt) = placed {
                kept.insert("geometry".to_owned(), wkt.into());
            }
            before[i] = Some([replaced, kept]);
        }
        let mut op = json!({ "dataset": set.slug });
        if update {
            op["method"] = "PATCH".into();
            op["id"] = id.into();
        } else {
            op["method"] = "POST".into();
            if let Some(graph) = graph {
                op["graph"] = graph.into();
            }
            if let Some(id) = id {
                record.insert("id".into(), id.into());
            }
        }
        op["record"] = Value::Object(record);
        actions.push(if update { "update" } else { "create" });
        if unmatched[i].is_none() {
            operations.push(op);
            edits.push(edit);
        } else {
            rest.push((i, op, edit));
        }
    }
    let rejected_here = unmatched.iter().any(Option::is_some);
    let rest = if rest.is_empty() {
        HashMap::new()
    } else {
        let mut dry = Params(vec![("dry".to_owned(), "true".to_owned())]);
        if let Some(t) = params.get("timeout") {
            dry.0.push(("timeout".to_owned(), t.to_owned()));
        }
        let (mut of, mut ops, mut geometries) = (Vec::new(), Vec::new(), Vec::new());
        for (i, op, edit) in rest {
            of.push(i);
            ops.push(op);
            geometries.push(edit);
        }
        let body = json!({ "operations": ops }).to_string();
        // Only for its errors: a refusal of the whole batch is told by the one below, or on
        // the write.
        super::batch_with(
            state,
            entry,
            &dry,
            timeout,
            view,
            body.as_bytes(),
            options,
            quota,
            &geometries,
        )
        .ok()
        .and_then(|answer| serde_json::from_reader::<_, Value>(answer.body).ok())
        .and_then(|batch| batch["results"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|mut r| {
            let i = *of.get(r["index"].as_u64()? as usize)?;
            // Those for which the dataset refuses the row are not of its cells.
            match r["errors"].take() {
                Value::Array(errors) if r["refused"] != true => Some((i, errors)),
                _ => None,
            }
        })
        .collect::<HashMap<usize, Vec<Value>>>()
    };
    let batch_body = json!({ "operations": operations }).to_string();
    let mut batch_params = Params(Vec::new());
    // Nothing is written while a row is rejected here: the other rows are checked as a dry run.
    if dry || rejected_here {
        batch_params.0.push(("dry".to_owned(), "true".to_owned()));
    }
    if let Some(t) = params.get("timeout") {
        batch_params.0.push(("timeout".to_owned(), t.to_owned()));
    }
    // Every row rejected here: there is nothing for the batch to check.
    let (status, mut headers_out, mut batch) = if operations.is_empty() {
        (200, Vec::new(), json!({ "written": false, "results": [] }))
    } else {
        let answer = super::batch_with(
            state,
            entry,
            &batch_params,
            timeout,
            view,
            batch_body.as_bytes(),
            options,
            quota,
            &edits,
        )?;
        let mut body = Vec::new();
        let mut reader = answer.body;
        std::io::Read::read_to_end(&mut reader, &mut body)
            .map_err(|e| HttpError(500, e.to_string()))?;
        let batch: Value =
            serde_json::from_slice(&body).map_err(|e| HttpError(500, e.to_string()))?;
        (answer.status, answer.headers, batch)
    };
    let status = if rejected_here {
        merge_unmatched(&mut batch, &unmatched, &rest);
        // The batch's own refusal (401, 403, …) stays; else nothing was written: 422.
        if dry || status >= 400 { status } else { 422 }
    } else {
        status
    };
    let mut report = report(&batch, &actions, &lines, &headers, &targets, dry);
    if let Some(Value::Array(rows)) = report.get_mut("rows") {
        for row in rows {
            let i = row["row"].as_u64().unwrap_or(0) as usize;
            if let Some(Some(wkt)) = i.checked_sub(1).and_then(|i| shown.get(i)) {
                row["geometry"] = wkt.as_str().into();
            }
            if let Some(replaced) = i.checked_sub(1).and_then(|i| before.get_mut(i))
                && let Some([replaced, kept]) = replaced.take()
            {
                row["before"] = replaced.into();
                if !kept.is_empty() {
                    row["kept"] = kept.into();
                }
            }
        }
    }
    if let Some(Value::Array(columns)) = report.get_mut("columns") {
        for c in &geometry_columns {
            if let Some(column) = columns.get_mut(*c) {
                column["key"] = "geometry".into();
            }
        }
    }
    report["decimal"] = crate::decimal_comma::sign(commas.comma).into();
    if let Some(Value::Array(columns)) = report.get_mut("columns") {
        for c in &commas.columns {
            if let Some(column) = columns.get_mut(*c) {
                column["decimal"] = "comma".into();
            }
        }
    }
    if !commas.warnings.is_empty() {
        report["warnings"] = commas.warnings.into();
    }
    let mut reply = Reply::bytes(status, "application/json", report.to_string().into_bytes());
    reply.headers.append(&mut headers_out);
    Ok(reply)
}

const SHAPE: &str =
    "The body must be {\"dataset\": \"…\", \"csv\": \"…\", \"columns\": {\"header\": \"key\", …}}";

/// Reads the numbers with a decimal comma (#2014, #2100) in the columns whose key takes numbers:
/// when `asked` says so, or when it says nothing and one of those columns has nothing else (in a
/// file not separated by commas). A column with points too is left alone, as `1.234` beside `1,5`
/// may be a thousand.
fn read_commas(
    set: &ApiSet,
    delimiter: u8,
    headers: &[String],
    rows: &mut [Vec<String>],
    targets: &[Option<Target>],
    asked: Option<bool>,
) -> Commas {
    // The column, whether its key takes numbers, and its first number with a comma.
    let found: Vec<(usize, bool, String)> = targets
        .iter()
        .enumerate()
        .filter_map(|(c, target)| {
            let field = set_field(set, target).filter(|f| !f.iri)?;
            let kind = field.schema.get("type").and_then(Value::as_str);
            let cells = || rows.iter().map(|r| r[c].as_str());
            let example = crate::decimal_comma::example(delimiter, cells())?;
            Some((
                c,
                matches!(kind, Some("number" | "integer")),
                example.to_owned(),
            ))
        })
        .collect();
    let comma = asked.unwrap_or(delimiter != b',' && found.iter().any(|(_, number, _)| *number));
    let mut read = Vec::new();
    let mut example = None;
    if comma {
        for (c, target) in targets.iter().enumerate() {
            let Some(field) = set_field(set, target).filter(|f| !f.iri) else {
                continue;
            };
            let kind = field.schema.get("type").and_then(Value::as_str);
            if !matches!(kind, Some("number" | "integer")) {
                continue;
            }
            // Points between thousands are left out; others may be decimal ones.
            let groups = crate::decimal_comma::points_group(
                rows.iter().flat_map(|r| cells(Some(field), r[c].trim())),
            );
            if !groups && rows.iter().any(|r| r[c].contains('.')) {
                continue;
            }
            let mut any = false;
            for row in rows.iter_mut() {
                let values = cells(Some(field), row[c].trim());
                let first = values
                    .iter()
                    .find(|v| crate::decimal_comma::pointed(v).is_some());
                if let Some(first) = first {
                    example.get_or_insert_with(|| (*first).to_owned());
                    any = true;
                }
                if first.is_some() || (groups && row[c].contains('.')) {
                    row[c] = values
                        .iter()
                        .map(|v| {
                            crate::decimal_comma::pointed(v).unwrap_or_else(|| {
                                if groups {
                                    v.replace('.', "")
                                } else {
                                    (*v).to_owned()
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                        .join("|");
                }
            }
            if any {
                read.push(c);
            }
        }
    }
    let names = |columns: &mut dyn Iterator<Item = usize>| -> Vec<&str> {
        columns.map(|c| headers[c].as_str()).collect()
    };
    let mut warnings = Vec::new();
    if let Some(example) = &example {
        warnings.push(crate::decimal_comma::read_so(
            &names(&mut read.iter().copied()),
            example,
        ));
    }
    for (number, what) in [(true, "are refused"), (false, "stay text")] {
        let left: Vec<_> = found
            .iter()
            .filter(|(c, n, _)| *n == number && !read.contains(c))
            .collect();
        if let Some((_, _, example)) = left.first() {
            warnings.push(format!(
                "Numbers with a decimal comma in {}: they {what}. Write them with a point in the \
                 file ({} for {example}).",
                crate::decimal_comma::listed(&names(&mut left.iter().map(|(c, ..)| *c))),
                crate::decimal_comma::pointed(example).unwrap_or_default(),
            ));
        }
    }
    Commas {
        comma,
        columns: read,
        warnings,
    }
}

/// What [`read_commas`] did.
struct Commas {
    comma: bool,
    /// The columns with numbers read so.
    columns: Vec<usize>,
    warnings: Vec<String>,
}

/// The field of a column's key.
fn set_field<'a>(set: &'a ApiSet, target: &Option<Target>) -> Option<&'a Field> {
    match target {
        Some(Target::Key(key, _)) => set.fields.iter().find(|f| &f.key == key),
        _ => None,
    }
}

/// A cell's values: several, separated by `|`, for a key that takes several.
fn cells<'a>(field: Option<&Field>, cell: &'a str) -> Vec<&'a str> {
    if field.is_some_and(|f| !f.single) && cell.contains('|') {
        cell.split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect()
    } else if cell.is_empty() {
        Vec::new()
    } else {
        vec![cell]
    }
}

/// The keys of a dataset that a link column can name its records by (#1495): single-valued
/// keys of literals, each one property.
pub(crate) fn match_keys(set: &ApiSet) -> impl Iterator<Item = &Field> {
    set.fields
        .iter()
        .filter(|f| f.single && !f.iri && f.embed.is_none() && f.predicate.is_some())
}

/// Per column, the dataset and key its links are matched by, from `{"key", "match"}` in
/// `columns` (#1495); None for the records' IRIs.
fn matching<'a>(
    all: &'a [ApiSet],
    set: &ApiSet,
    headers: &[String],
    columns: &Map<String, Value>,
    targets: &[Option<Target>],
) -> Result<Vec<Option<(&'a ApiSet, String)>>, HttpError> {
    let mut out = Vec::with_capacity(headers.len());
    for (header, t) in headers.iter().zip(targets) {
        let by = columns
            .get(header)
            .and_then(|c| c.get("match"))
            .map(|m| {
                m.as_str().map(str::to_owned).ok_or_else(|| {
                    HttpError::bad_request(format!("The column {header}'s match is a key's name"))
                })
            })
            .transpose()?
            .filter(|m| !matches!(m.as_str(), "id" | "iri"));
        let Some(by) = by else {
            out.push(None);
            continue;
        };
        let field = set_field(set, t);
        let target = field
            .filter(|f| f.iri)
            .and_then(|f| reference(all, f))
            .ok_or_else(|| {
                HttpError::bad_request(format!(
                    "The column {header} is matched by {by}, but its key is no link to records"
                ))
            })?;
        if !match_keys(target).any(|f| f.key == by) {
            let keys: Vec<&str> = match_keys(target).map(|f| f.key.as_str()).collect();
            return Err(HttpError::bad_request(format!(
                "{} records cannot be matched by {by}: they can by {}",
                target.title,
                if keys.is_empty() {
                    "their IRIs only".to_owned()
                } else {
                    format!("iri, {}", keys.join(", "))
                }
            )));
        }
        out.push(Some((target, by)));
    }
    Ok(out)
}

const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";

/// The records of `target` whose key `by` has one of `values` (as text): value → their IRIs.
fn lookup(
    entry: &Entry,
    target: &ApiSet,
    by: &str,
    values: HashSet<&str>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<String, Vec<String>>, HttpError> {
    let Some(field) = target.fields.iter().find(|f| f.key == by) else {
        return Ok(HashMap::new());
    };
    let values: Vec<&str> = values.into_iter().collect();
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    // A key of one datatype: each value as that literal, which the store joins on its index.
    // Texts by language (or a key of no known datatype) are compared by their text, which
    // reads every value of the key, so those keep to that, and so do keys of several.
    let exact = field
        .datatype
        .as_ref()
        .filter(|_| !field.lang() && field.several.is_empty());
    for chunk in values.chunks(500) {
        let query = match exact {
            Some(dt) => {
                let pairs: Vec<String> = chunk
                    .iter()
                    .map(|v| {
                        let text = crate::json_string(v);
                        if dt.as_str() == XSD_STRING {
                            format!("({text} {text})")
                        } else {
                            format!("({text} {text}^^{dt})")
                        }
                    })
                    .collect();
                format!(
                    "SELECT DISTINCT ?v ?r WHERE {{ VALUES (?v ?x) {{ {} }} ?r {} ?x . FILTER(isIRI(?r)) {} }}",
                    pairs.join(" "),
                    field.path,
                    target.members("?r")
                )
            }
            None => {
                let list: Vec<String> = chunk.iter().map(|v| crate::json_string(v)).collect();
                format!(
                    "SELECT DISTINCT ?v ?r WHERE {{ VALUES ?v {{ {} }} ?r {} ?x . FILTER(isIRI(?r) && STR(?x) = ?v) {} }}",
                    list.join(" "),
                    field.path,
                    target.members("?r")
                )
            }
        };
        for row in crate::ogc::run(entry, &query, timeout, view)? {
            if let (
                Some(Some(tripletrail::oxigraph::model::Term::Literal(v))),
                Some(Some(tripletrail::oxigraph::model::Term::NamedNode(r))),
            ) = (row.first(), row.get(1))
            {
                out.entry(v.value().to_owned())
                    .or_default()
                    .push(r.as_str().to_owned());
            }
        }
    }
    Ok(out)
}

/// The batch's results with the rows rejected before it (#1495) put back in their places, and
/// every other row marked as not written because of them (424), as the batch marks them.
fn merge_unmatched(
    batch: &mut Value,
    unmatched: &[Option<Vec<Value>>],
    rest: &HashMap<usize, Vec<Value>>,
) {
    let sent: Vec<Value> = batch["results"].as_array().cloned().unwrap_or_default();
    let mut sent = sent.into_iter();
    let results: Vec<Value> = unmatched
        .iter()
        .enumerate()
        .map(|(i, errors)| match errors {
            Some(errors) => json!({
                "index": i,
                "status": 422,
                // Not what the link or geometry left out here would have given.
                "errors": errors
                    .iter()
                    .chain(rest.get(&i).into_iter().flatten().filter(|e| {
                        errors.iter().all(|own| own["key"] != e["key"])
                    }))
                    .collect::<Vec<_>>(),
                "message": if errors.iter().all(|e| e["key"] == "geometry") {
                    "The geometry cannot be read"
                } else if errors.iter().all(|e| e["key"] != "geometry") {
                    "A link names no record, or more than one"
                } else {
                    "The geometry cannot be read, and a link names no record or more than one"
                },
            }),
            None => {
                let mut r = sent.next().unwrap_or_else(|| json!({}));
                r["index"] = i.into();
                if r["status"].as_u64().is_none_or(|s| s < 400) {
                    r["status"] = 424.into();
                }
                r
            }
        })
        .collect();
    batch["results"] = Value::Array(results);
    batch["written"] = false.into();
}

/// A CSV file.
#[derive(Debug)]
struct Csv {
    /// What separates its cells.
    delimiter: u8,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    /// The lines where its rows start.
    lines: Vec<u64>,
}

/// The CSV's header, its rows (each as long as the header) and the line in the file where each
/// row starts. Empty lines and cells over several lines make that line differ from the row's
/// number.
fn read_csv(text: &str) -> Result<Csv, HttpError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // A spreadsheet's export in some locales separates cells with `;`.
    let first = text.lines().next().unwrap_or("");
    let delimiter = if first.matches(';').count() > first.matches(',').count() {
        b';'
    } else {
        b','
    };
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(text.as_bytes());
    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| HttpError::bad_request(format!("The CSV's header cannot be read: {e}")))?
        .iter()
        .map(|h| h.trim().to_owned())
        .collect();
    if headers.iter().all(String::is_empty) {
        return Err(HttpError::bad_request("The CSV has no header"));
    }
    let mut seen = HashSet::new();
    if let Some(twice) = headers.iter().find(|h| !h.is_empty() && !seen.insert(*h)) {
        return Err(HttpError::bad_request(format!(
            "The CSV has two columns {twice}: name each column once"
        )));
    }
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| match e.position() {
            Some(at) => {
                HttpError::bad_request(format!("Line {} of the CSV cannot be read: {e}", at.line()))
            }
            None => HttpError::bad_request(format!("The CSV cannot be read: {e}")),
        })?;
        let line = record.position().map_or(0, |at| first_line(text, at));
        if record.len() > headers.len() {
            return Err(HttpError::bad_request(format!(
                "Line {line} of the CSV has {} cells, more than its header's {}",
                record.len(),
                headers.len()
            )));
        }
        let mut row: Vec<String> = record.iter().map(str::to_owned).collect();
        row.resize(headers.len(), String::new());
        if row.iter().all(|c| c.trim().is_empty()) {
            continue;
        }
        rows.push(row);
        lines.push(line);
    }
    Ok(Csv {
        delimiter,
        headers,
        rows,
        lines,
    })
}

/// The line where a record's cells start: the reader's position is where it began reading,
/// before the empty lines it skipped.
fn first_line(text: &str, at: &csv::Position) -> u64 {
    let skipped = text.as_bytes()[(at.byte() as usize).min(text.len())..]
        .iter()
        .take_while(|b| matches!(b, b'\r' | b'\n'))
        .filter(|b| **b == b'\n')
        .count();
    at.line() + skipped as u64
}

/// Where each column goes: as `columns` says, else to the key of the same name (case aside).
fn mapping(
    set: &ApiSet,
    headers: &[String],
    columns: &Map<String, Value>,
    geometry: &[usize],
) -> Result<Vec<Option<Target>>, HttpError> {
    let mut out = Vec::with_capacity(headers.len());
    for (i, header) in headers.iter().enumerate() {
        // A column of the geometry (#1496) goes there only.
        if geometry.contains(&i) {
            if columns.get(header).is_some_and(|v| !v.is_null()) {
                return Err(HttpError::bad_request(format!(
                    "The column {header} makes the geometry: map it to null in columns, or leave it out"
                )));
            }
            out.push(None);
            continue;
        }
        let target = match columns.get(header) {
            Some(Value::Null) => None,
            Some(Value::String(name)) => Some(target(set, name).ok_or_else(|| {
                HttpError::bad_request(format!(
                    "{name} (for the column {header}) is no key of {}: its keys are {}",
                    set.slug,
                    keys(set)
                ))
            })?),
            // A link matched by a key of its records (#1495): `{"key": …, "match": …}`.
            Some(Value::Object(o)) if o.get("key").is_some_and(Value::is_string) => {
                let name = o["key"].as_str().unwrap_or_default();
                Some(target(set, name).ok_or_else(|| {
                    HttpError::bad_request(format!(
                        "{name} (for the column {header}) is no key of {}: its keys are {}",
                        set.slug,
                        keys(set)
                    ))
                })?)
            }
            Some(_) => {
                return Err(HttpError::bad_request(format!(
                    "The column {header} maps to a key's name, id, null or {{\"key\": …, \"match\": …}}"
                )));
            }
            None => target(set, header).or_else(|| {
                set.fields
                    .iter()
                    .find(|f| f.key.eq_ignore_ascii_case(header))
                    .map(|f| Target::Key(f.key.clone(), None))
                    .or_else(|| header.eq_ignore_ascii_case("id").then_some(Target::Id))
            }),
        };
        if let Some(Target::Key(key, _)) = &target
            && set
                .fields
                .iter()
                .any(|f| &f.key == key && f.predicate.is_none())
        {
            return Err(HttpError::bad_request(format!(
                "{key} is read-only (its path is not one property), so the column {header} cannot be written"
            )));
        }
        if target.is_some() && out.contains(&target) {
            return Err(HttpError::bad_request(format!(
                "Two columns map to {}: map one of them to null",
                match &target {
                    Some(Target::Id) => "id".to_owned(),
                    Some(Target::Key(k, Some(l))) => format!("{k}@{l}"),
                    Some(Target::Key(k, None)) => k.clone(),
                    None => unreachable!(),
                }
            )));
        }
        out.push(target);
    }
    Ok(out)
}

/// `id`, a key, or `key@lang` for a key of texts by language.
fn target(set: &ApiSet, name: &str) -> Option<Target> {
    if name == "id" {
        return Some(Target::Id);
    }
    if let Some(field) = set.fields.iter().find(|f| f.key == name) {
        return Some(Target::Key(field.key.clone(), None));
    }
    let (key, lang) = name.rsplit_once('@')?;
    let field = set.fields.iter().find(|f| f.key == key && f.lang())?;
    (!lang.is_empty()).then(|| Target::Key(field.key.clone(), Some(lang.to_owned())))
}

fn keys(set: &ApiSet) -> String {
    let names: Vec<&str> = set
        .fields
        .iter()
        .filter(|f| f.predicate.is_some())
        .map(|f| f.key.as_str())
        .collect();
    if names.is_empty() {
        "none that can be written".to_owned()
    } else {
        names.join(", ")
    }
}

/// A cell as the JSON value of its key: texts by language for a key of `rdf:langString`s, a
/// list for a key of several values (`|` between them), a reference for an embedded object.
fn value(field: Option<&Field>, cell: &str, lang: Option<&str>) -> Value {
    let several = field.is_some_and(|f| !f.single) && cell.contains('|');
    let parts: Vec<&str> = if several {
        cell.split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect()
    } else {
        vec![cell]
    };
    if field.is_some_and(Field::lang) {
        let texts: Vec<Value> = parts.iter().map(|p| Value::from(*p)).collect();
        let texts = if several {
            Value::Array(texts)
        } else {
            texts.into_iter().next().unwrap_or(Value::Null)
        };
        let mut map = Map::new();
        map.insert(lang.unwrap_or("@none").to_owned(), texts);
        return Value::Object(map);
    }
    let one = |p: &str| -> Value {
        match field {
            Some(f) if f.embed.is_some() && !f.iri => json!({ "id": p }),
            _ => Value::from(p),
        }
    };
    if several {
        Value::Array(parts.into_iter().map(one).collect())
    } else {
        one(cell)
    }
}

/// The values that the records `ids` have of `fields`, by the record's IRI and the key.
fn current(
    entry: &Entry,
    ids: &HashSet<String>,
    fields: &[&Field],
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<(String, String), Vec<Term>>, HttpError> {
    let mut found: HashMap<(String, String), Vec<Term>> = HashMap::new();
    let iris: Vec<String> = ids.iter().map(|id| format!("<{id}>")).collect();
    for field in fields {
        for chunk in iris.chunks(200) {
            let query = format!(
                "SELECT DISTINCT ?s ?v WHERE {{ VALUES ?s {{ {} }} ?s {} ?v }} ORDER BY ?s ?v",
                chunk.join(" "),
                field.path
            );
            for row in crate::ogc::run(entry, &query, timeout, view)? {
                if let [Some(Term::NamedNode(s)), Some(v)] = &row[..] {
                    found
                        .entry((s.as_str().to_owned(), field.key.clone()))
                        .or_default()
                        .push(v.clone());
                }
            }
        }
    }
    Ok(found)
}

/// Whether the cells of a key (each with its column's language) say what the record has:
/// `held`, as a CSV of it writes them, in any order.
fn says(set: &ApiSet, field: &Field, texts: &[(Option<&str>, String)], held: &[Term]) -> bool {
    let parts = |text: &str| -> Vec<String> {
        let mut parts: Vec<String> = text
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        parts.sort_unstable();
        parts
    };
    let csv = |held: &mut dyn Iterator<Item = &Term>| {
        let texts: Vec<String> = held.map(csv_text).collect();
        parts(&texts.join("|"))
    };
    // A CSV's `label` is one of the record's labels, in the reader's language.
    let label = set.label.as_ref() == Some(&field.path);
    texts.iter().all(|(lang, text)| match lang {
        None => {
            parts(text) == csv(&mut held.iter())
                || (label && held.iter().any(|t| csv_text(t).trim() == text))
        }
        Some(lang) => {
            parts(text)
                == csv(&mut (held.iter()).filter(|t| language(t).eq_ignore_ascii_case(lang)))
        }
    })
}

/// The language of a text, or `@none`, as a record has it.
fn language(term: &Term) -> &str {
    match term {
        Term::Literal(l) => l.language().unwrap_or("@none"),
        _ => "@none",
    }
}

/// Adds the texts of `held` in the languages that `by` does not name, when it names languages
/// only: a write of the key replaces those of every language, and the file says nothing of them.
fn keep_languages(by: &mut Map<String, Value>, held: &[Term]) {
    if by.contains_key("@none") {
        return;
    }
    let mut others: Map<String, Value> = Map::new();
    for term in held {
        let lang = language(term);
        if by.keys().any(|k| k.eq_ignore_ascii_case(lang)) {
            continue;
        }
        if let Value::Array(texts) = others.entry(lang).or_insert_with(|| json!([])) {
            texts.push(csv_text(term).into());
        }
    }
    by.extend(others);
}

/// A value that a cell replaces, as the report has it: a resource as `{"iri": …}`.
fn shown_value(term: &Term) -> Value {
    match term {
        Term::NamedNode(n) => json!({ "iri": n.as_str() }),
        other => csv_text(other).into(),
    }
}

/// The ids among `ids` that are records of `set`.
fn existing<'a>(
    entry: &Entry,
    set: &ApiSet,
    ids: impl Iterator<Item = &'a str>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashSet<String>, HttpError> {
    let iris: Vec<String> = ids
        .filter(|id| !id.is_empty())
        .filter_map(|id| tripletrail::oxigraph::model::NamedNode::new(id).ok())
        .map(|n| n.to_string())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut found = HashSet::new();
    for chunk in iris.chunks(200) {
        let query = format!(
            "SELECT ?f WHERE {{ VALUES ?f {{ {} }} {} }}",
            chunk.join(" "),
            set.members("?f")
        );
        for row in crate::ogc::run(entry, &query, timeout, view)? {
            if let Some(Some(Term::NamedNode(n))) = row.first() {
                found.insert(n.as_str().to_owned());
            }
        }
    }
    Ok(found)
}

/// The import's answer, from the batch's: per row (its line in the file) what it does or why
/// it cannot be written, and the totals.
fn report(
    batch: &Value,
    actions: &[&str],
    lines: &[u64],
    headers: &[String],
    targets: &[Option<Target>],
    dry: bool,
) -> Value {
    let results = batch["results"].as_array().cloned().unwrap_or_default();
    let written = batch["written"].as_bool().unwrap_or(false);
    let failed = results
        .iter()
        .any(|r| r["status"].as_u64().is_some_and(|s| s >= 400));
    let (mut created, mut updated, mut rejected) = (0, 0, 0);
    let rows: Vec<Value> = results
        .iter()
        .map(|r| {
            let i = r["index"].as_u64().unwrap_or(0) as usize;
            let status = r["status"].as_u64().unwrap_or(0);
            let action = actions.get(i).copied().unwrap_or("create");
            let mut row = json!({
                "row": i + 1,
                "line": lines.get(i).copied().unwrap_or(0),
                "status": status
            });
            if status >= 400 && status != 424 {
                rejected += 1;
                row["action"] = "reject".into();
                row["message"] = r["message"].clone();
                if let Some(errors) = r.get("errors") {
                    row["errors"] = errors.clone();
                }
            } else {
                if action == "update" {
                    updated += 1;
                } else {
                    created += 1;
                }
                row["action"] = action.into();
                if status == 424 {
                    row["message"] = "Not written: another row cannot be".into();
                }
            }
            if r["refused"] == true {
                // In a dry run, which rejects no row for it.
                row["errors"] = r["errors"].clone();
            }
            for key in ["id", "violations", "refused"] {
                if let Some(v) = r.get(key) {
                    row[key] = v.clone();
                }
            }
            row
        })
        .collect();
    let columns: Vec<Value> = headers
        .iter()
        .zip(targets)
        .map(|(h, t)| {
            json!({ "column": h, "key": match t {
                None => Value::Null,
                Some(Target::Id) => "id".into(),
                Some(Target::Key(k, None)) => k.as_str().into(),
                Some(Target::Key(k, Some(l))) => format!("{k}@{l}").into(),
            } })
        })
        .collect();
    let flagged: usize = rows
        .iter()
        .map(|r| r["violations"].as_array().map_or(0, Vec::len))
        .sum();
    let mut out = json!({
        "dry": dry,
        "written": written,
        "columns": columns,
        "created": created,
        "updated": updated,
        "rejected": rejected,
        "flagged": flagged,
        "rows": rows,
    });
    if failed {
        out["detail"] = format!(
            "{rejected} row{} cannot be written, so nothing {}",
            if rejected == 1 { "" } else { "s" },
            if dry { "would be" } else { "was" }
        )
        .into();
    }
    // Refused for the shapes of the dataset, also where no row is to blame for it.
    if batch["refused"] == true {
        for key in ["refused", "errors", "detail", "resultCount"] {
            if let Some(v) = batch.get(key) {
                out[key] = v.clone();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_semicolon_csv_with_a_bom_and_quotes_is_read() {
        let Csv {
            headers: h,
            rows,
            lines,
            ..
        } = read_csv("\u{feff}id;Name\n;\"Halle; Zuid\"\n\n;Gent\n").unwrap();
        assert_eq!(h, ["id", "Name"]);
        assert_eq!(rows, [vec!["", "Halle; Zuid"], vec!["", "Gent"]]);
        assert_eq!(lines, [2, 4]);
    }

    #[test]
    fn short_rows_are_padded_and_long_ones_refused() {
        let Csv { rows, .. } = read_csv("a,b,c\n1\n").unwrap();
        assert_eq!(rows, [vec!["1", "", ""]]);
        let e = read_csv("a,b\n1,2,3\n").unwrap_err();
        assert!(e.1.contains("Line 2"), "{}", e.1);
        let e = read_csv("a,a\n1,2\n").unwrap_err();
        assert!(e.1.contains("two columns a"), "{}", e.1);
    }

    #[test]
    fn a_row_keeps_its_line_after_empty_lines_and_cells_over_several_lines() {
        let text = "a,b\n\n1,\"two\nlines\"\n,\n\n3,4\n5,6,7\n";
        let e = read_csv(text).unwrap_err();
        assert!(e.1.contains("Line 8 "), "{}", e.1);
        let Csv { rows, lines, .. } = read_csv(&text.replace(",7", "")).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(lines, [3, 7, 8]);
    }
}
