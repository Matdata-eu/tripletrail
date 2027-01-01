//! OGC API – Features Part 4 (#1087): features created, replaced, changed and deleted, so a
//! GIS such as QGIS can edit a collection.
//!
//! - `POST …/collections/{c}/items`: a new feature (201, `Location`).
//! - `PUT …/items/{id}`: the feature replaced: a property the body leaves out loses its values.
//! - `PATCH …/items/{id}`: JSON Merge Patch of the feature: only the properties it names, `null`
//!   removing one; a `geometry` replaces the feature's.
//! - `DELETE …/items/{id}` (204).
//! - `OPTIONS` on the items and on a feature: `Allow` lists the methods this caller may use. On
//!   the items, `TripleTrail-Stored-Crs` names the CRS that a new feature's geometry is stored
//!   in, when that is not CRS84 (#2517).
//!
//! A write is a write of the REST API ([`crate::rest`]) on the record of the same class: the
//! same keys, access checks, shape checks (`TripleTrail-Violations`), audit log and `dry=true`.
//! A property is the REST key of the same path; one whose value is what the feature already
//! has is left alone, so a client that sends every property back (QGIS does) changes only what
//! the user changed, and the values a feature shows in another form (a language-tagged text as
//! its text) are kept. The geometry is written through the collection's first geometry way
//! when it is one predicate or two (`geo:hasGeometry/geo:asWKT`), in the CRS of the literal it
//! replaces, or of the class's geometries ([`crate::class_crs`]). A geometry the same
//! as the feature's, to the centimetre, is not written again.
//!
//! A feature's `ETag` is made from its properties and geometry; `If-Match` with an older one
//! is refused (412).

use super::{
    Chosen, Collection, OutCrs, Stored, feature_url, features, find, geometries, map_coordinates,
};
use crate::View;
use crate::admin::Entry;
use crate::rest::{GeometryEdit, WriteMethod, WriteRequest};
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Value, json};
use std::time::Duration;
use tripletrail::oxigraph::model::{NamedNode, Term};

/// A Part 4 request.
pub(crate) struct Edit<'a> {
    /// `Create` (POST), `Replace` (PUT), `Change` (PATCH) or `Delete`.
    pub(crate) method: WriteMethod,
    pub(crate) body: &'a [u8],
    pub(crate) options: &'a tripletrail::UpdateOptions,
    pub(crate) if_match: Option<&'a str>,
    /// `Content-Crs`: the CRS of the body's coordinates (CRS84 when absent).
    pub(crate) content_crs: Option<&'a str>,
}

/// What a caller may write through the OGC API (#1087, #2199). `OPTIONS`, the OpenAPI
/// definition and the conformance classes all ask this.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writes {
    /// Nothing.
    None,
    /// New features and values, removing none (`sg:appendAllGraphs`, #1520).
    Add,
    /// Every Part 4 write, in one graph at least.
    All,
}

/// The `Allow` of `OPTIONS` on `…/ogc/{rest}`: reads, and the `writes` the caller may do.
pub(crate) fn allow(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    view: &View,
    writes: Writes,
) -> Result<String, HttpError> {
    let (id, item) = match rest {
        ["collections", id, "items"] => (*id, false),
        ["collections", id, "items", _, ..] => (*id, true),
        _ => return Ok("GET, HEAD, OPTIONS".to_owned()),
    };
    let collection = find(state, entry, id, view)?;
    let writes = if writes != Writes::None && writable(state, entry, view, &collection)? {
        writes
    } else {
        Writes::None
    };
    Ok(methods(writes, item).join(", "))
}

/// The `TripleTrail-Stored-Crs` of `OPTIONS` on a collection's items (#2517): the CRS, other
/// than CRS84, that the geometry of a new feature is stored in and may be given in.
pub(crate) fn new_feature_crs(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<(&'static str, String)>, HttpError> {
    let ["collections", id, "items"] = rest else {
        return Ok(None);
    };
    let collection = find(state, entry, id, view)?;
    let stored = Stored::new_in(entry, &collection, timeout, view)?;
    Ok(stored.map(|s| (super::STORED_CRS, format!("<{}>", s.crs.iri()))))
}

/// The query parameters a write takes, with each one's JSON type and what it does: what
/// [`write`] accepts and the OpenAPI definition lists (#1429).
pub(crate) const PARAMS: [(&str, &str, &str); 2] = [
    (
        "dry",
        "boolean",
        "true: every check of the write, and nothing written; the answer says what would be",
    ),
    (
        "timeout",
        "number",
        "Seconds: a shorter timeout than the server's (never a longer one)",
    ),
];

/// The methods of a collection's items (`item` false) or of one feature: the reads, and the
/// writes when the caller's writes reach the collection. The `Allow` of `OPTIONS` and the
/// operations of the OpenAPI definition (#1429).
pub(crate) fn methods(writes: Writes, item: bool) -> &'static [&'static str] {
    match (writes, item) {
        (Writes::None, _) => &["GET", "HEAD", "OPTIONS"],
        (_, false) => &["GET", "HEAD", "OPTIONS", "POST"],
        // A `PATCH` can add a value; a `PUT` or a `DELETE` removes some.
        (Writes::Add, true) => &["GET", "HEAD", "OPTIONS", "PATCH"],
        (Writes::All, true) => &["GET", "HEAD", "OPTIONS", "PUT", "PATCH", "DELETE"],
    }
}

/// Whether a writer's features of `collection` may be written: its class is in the REST API,
/// through which they are, and its geometry is read through one or two predicates.
pub(crate) fn writable(
    state: &State,
    entry: &Entry,
    view: &View,
    collection: &Collection,
) -> Result<bool, HttpError> {
    Ok(writable_way(collection).is_some()
        && crate::rest::write_keys(state, entry, view, &collection.class)?.is_some())
}

/// The collections whose geometry a write may change (#1156): each one's class and id.
pub(crate) fn editable(
    state: &State,
    entry: &Entry,
    view: &View,
) -> Result<Vec<(NamedNode, String)>, HttpError> {
    Ok(super::collections(state, entry, view)?
        .iter()
        .filter(|c| writable_way(c).is_some())
        .map(|c| (c.class.clone(), c.id.clone()))
        .collect())
}

/// The predicates of the collection's first geometry way, when it is one or two.
pub(super) fn writable_way(collection: &Collection) -> Option<Vec<NamedNode>> {
    way_steps(collection.geometry.path()?)
}

/// The predicates of a geometry way's path (`<P>` or `<P1>/<P2>`), when it is one or two: the
/// way a write changes a geometry (also the CSV import's, #1496).
pub(crate) fn way_steps(path: &str) -> Option<Vec<NamedNode>> {
    let mut steps = Vec::new();
    let mut rest = path;
    loop {
        let inner = rest.strip_prefix('<')?;
        let end = inner.find('>')?;
        steps.push(NamedNode::new(&inner[..end]).ok()?);
        rest = &inner[end + 1..];
        if rest.is_empty() {
            break;
        }
        rest = rest.strip_prefix('/')?;
    }
    (steps.len() <= 2).then_some(steps)
}

/// A feature as it is now, in CRS84 with all its properties, or `None` when the collection has
/// no such feature.
fn current(
    entry: &Entry,
    collection: &Collection,
    iri: &NamedNode,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Value>, HttpError> {
    read(entry, collection, iri, &Chosen::All, timeout, view)
}

/// A feature with the properties `chosen` gives, in CRS84; `None` when the collection has no
/// such feature.
fn read(
    entry: &Entry,
    collection: &Collection,
    iri: &NamedNode,
    chosen: &Chosen,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Value>, HttpError> {
    let ask = format!(
        "SELECT ?x WHERE {{ BIND(1 AS ?x) {} }} LIMIT 1",
        collection.members(&iri.to_string())
    );
    if super::run(entry, &ask, timeout, view)?.is_empty() {
        return Ok(None);
    }
    let order = std::slice::from_ref(iri);
    let mut geometries = geometries(entry, collection, order, false, timeout, view)?;
    let feature = features(
        entry,
        collection,
        order,
        &mut geometries,
        "",
        timeout,
        view,
        (chosen, "en", None),
    )?
    .pop();
    Ok(feature)
}

/// The `ETag` of a feature as [`current`] reads it.
fn tag_of(feature: &Value) -> String {
    use sha2::{Digest, Sha256};
    let body = json!([feature["geometry"], feature["properties"]]);
    let digest = Sha256::digest(body.to_string().as_bytes());
    let hex: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{hex}\"")
}

/// The `ETag` of the feature `iri` of `collection`.
pub(super) fn feature_tag(
    entry: &Entry,
    collection: &Collection,
    iri: &NamedNode,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<String>, HttpError> {
    Ok(current(entry, collection, iri, timeout, view)?.map(|f| tag_of(&f)))
}

/// Answers a Part 4 write to `…/ogc/{rest}` (see the module documentation).
#[allow(clippy::too_many_arguments)]
pub(crate) fn write(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    edit: &Edit<'_>,
) -> Result<Reply, HttpError> {
    let (id, fid) = match (edit.method, rest) {
        (WriteMethod::Create, ["collections", id, "items"]) => (*id, None),
        (_, ["collections", id, "items", first, more @ ..])
            if edit.method != WriteMethod::Create =>
        {
            let fid = std::iter::once(*first)
                .chain(more.iter().copied())
                .collect::<Vec<_>>()
                .join("/");
            (*id, Some(fid))
        }
        (WriteMethod::Create, ["collections", _, "items", ..]) => {
            return Err(HttpError(
                405,
                "POST adds a feature to the items; PUT, PATCH or DELETE change this one".to_owned(),
            ));
        }
        (_, ["collections", _, "items"]) => {
            return Err(HttpError(
                405,
                "PUT, PATCH and DELETE change one feature (…/items/{id}); POST adds one".to_owned(),
            ));
        }
        _ => return Err(HttpError(405, "Only features can be written".to_owned())),
    };
    for (name, _) in &params.0 {
        if !PARAMS.iter().any(|(p, _, _)| p == name) {
            let taken: Vec<&str> = PARAMS.iter().map(|(p, _, _)| *p).collect();
            return Err(HttpError::bad_request(format!(
                "Unknown parameter {name}: this resource takes {}",
                taken.join(", ")
            )));
        }
    }
    let collection = find(state, entry, id, view)?;
    let Some((slug, keys)) = crate::rest::write_keys(state, entry, view, &collection.class)? else {
        return Err(HttpError(
            405,
            format!(
                "{} is not in the REST API, through which its features are written",
                collection.id
            ),
        ));
    };
    // The feature as GET names it in its 404 (#1429): decoded.
    let fid = fid.map(|fid| super::percent_decode(&fid).unwrap_or(fid));
    let iri = match &fid {
        Some(fid) => Some(
            collection
                .feature_iri(fid)
                .ok_or_else(|| HttpError(404, format!("No feature {fid}")))?,
        ),
        None => None,
    };
    // The CRS that the feature is stored in is one of its own (#2220), and a new feature has
    // that of its class (#2517).
    let stored = match (&iri, edit.content_crs) {
        (Some(iri), Some(_)) => Stored::of(entry, &collection, iri, timeout, view)?,
        (None, Some(_)) => Stored::new_in(entry, &collection, timeout, view)?,
        _ => None,
    };
    let as_stored = stored
        .as_ref()
        .filter(|s| edit.content_crs.is_some_and(|given| s.is_named(given)));
    let crs = if as_stored.is_some() {
        OutCrs::Crs84
    } else {
        content_crs(edit.content_crs).map_err(|e| super::or_as_stored(e, stored.as_ref()))?
    };
    let feature = if edit.method == WriteMethod::Delete {
        Map::new()
    } else {
        match serde_json::from_slice(edit.body) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err(HttpError::bad_request("The body must be a GeoJSON feature")),
            Err(e) => return Err(HttpError::bad_request(format!("Unreadable JSON: {e}"))),
        }
    };
    if let Some(kind) = feature.get("type")
        && kind != "Feature"
    {
        return Err(HttpError::bad_request(format!(
            "The body must be a GeoJSON feature, not a {kind}"
        )));
    }
    // What the feature is now: what a property that is the same as before leaves alone.
    let now = match &iri {
        Some(iri) => current(entry, &collection, iri, timeout, view)?,
        None => None,
    };
    if let (Some(iri), None) = (&iri, &now) {
        return Err(HttpError(
            404,
            format!("No feature {} in {}", iri.as_str(), collection.id),
        ));
    }
    let now_properties = now
        .as_ref()
        .and_then(|f| f["properties"].as_object().cloned())
        .unwrap_or_default();
    // A client that read the items without `properties` got the collection's facets, with
    // IRIs as their labels: a value it sends back as it read it is no change either, and a
    // PUT of those alone leaves the other properties as they are.
    let default = Chosen::of(&Params(Vec::new()), &collection)?;
    let default_keys: Vec<String> = default
        .patterns(&collection)
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let shown = match (&iri, &default) {
        (Some(iri), Chosen::Facets) => read(entry, &collection, iri, &default, timeout, view)?
            .and_then(|f| f["properties"].as_object().cloned())
            .unwrap_or_default(),
        _ => Map::new(),
    };
    let mut record = Map::new();
    let mut problems = Vec::new();
    // POST: the feature's own id, when it gives one.
    if let (None, Some(given)) = (&iri, feature.get("id")) {
        match given
            .as_str()
            .and_then(|s| collection.feature_iri(s))
            .filter(|n| n.as_str().contains(':'))
        {
            Some(n) => {
                record.insert("id".into(), n.as_str().into());
            }
            None => problems.push(
                json!({ "key": "id", "value": given, "message": "Give the id as an IRI, or none" }),
            ),
        }
    }
    let given = match feature.get("properties") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(other) => {
            return Err(HttpError::bad_request(format!(
                "properties must be an object, not {other}"
            )));
        }
    };
    let key_of = |property: &str| -> Option<&crate::rest::WriteKey> {
        let (_, path) = collection.properties.iter().find(|(k, _)| k == property)?;
        keys.iter().find(|k| &k.path == path)
    };
    for (property, value) in &given {
        if now_properties.get(property) == Some(value) || shown.get(property) == Some(value) {
            continue;
        }
        if value.is_null() && !now_properties.contains_key(property) {
            continue;
        }
        let Some(key) = key_of(property) else {
            problems.push(json!({ "key": property, "value": value, "message": format!("{} has no property {property}", collection.id) }));
            continue;
        };
        if !key.writable {
            problems.push(json!({ "key": property, "value": value, "message": "The path of this property is not one predicate: it is read-only" }));
            continue;
        }
        let value = if key.lang {
            text_by_language(entry, iri.as_ref(), &key.path, value, timeout, view)?
        } else {
            value.clone()
        };
        record.insert(key.key.clone(), value);
    }
    // PUT: a property the body leaves out loses its values, of those the client read.
    if edit.method == WriteMethod::Replace {
        let read_all = given.keys().any(|k| !default_keys.contains(k));
        for property in now_properties.keys() {
            if !given.contains_key(property)
                && (read_all || default_keys.contains(property))
                && let Some(key) = key_of(property).filter(|k| k.writable)
            {
                // Not null, which would take the values that the feature does not show (#2002).
                let none = if key.lang { json!({}) } else { json!([]) };
                record.insert(key.key.clone(), none);
            }
        }
    }
    if !problems.is_empty() {
        return Ok(Reply::bytes(
            422,
            super::PROBLEM,
            json!({ "title": "The feature cannot be written", "status": 422, "errors": problems })
                .to_string()
                .into_bytes(),
        ));
    }
    // The geometry: written when it is given and is not the feature's own.
    let geometry = match (edit.method, feature.get("geometry")) {
        (WriteMethod::Delete, _) | (WriteMethod::Change, None) => None,
        (_, given) => {
            let given = given.cloned().unwrap_or(Value::Null);
            let (parsed, same) = match as_stored {
                Some(stored) if !given.is_null() => {
                    let geom = stored.read(&given).ok_or_else(|| not_geojson(&given))?;
                    if let Some(why) = crate::rest::misplaced(&geom) {
                        return Err(HttpError(422, format!("The geometry {why}")));
                    }
                    let same = stored.geom.as_ref().is_some_and(|old| {
                        geom.geometry == old.geometry && (geom.zm.is_none() || geom.zm == old.zm)
                    });
                    (Some(geom), same)
                }
                _ => {
                    let parsed = parse_geometry(&given, crs)?;
                    let same = match (&parsed, now.as_ref().map(|f| &f["geometry"])) {
                        (None, None | Some(Value::Null)) => true,
                        (Some((json, _)), Some(old)) => same_geometry(json, old),
                        _ => false,
                    };
                    // What the feature has already may be anywhere.
                    if !same {
                        in_degrees(&given, crs)?;
                    }
                    (parsed.map(|(_, g)| g), same)
                }
            };
            if same {
                None
            } else {
                let steps = writable_way(&collection).ok_or_else(|| {
                    HttpError(
                        422,
                        format!(
                            "{}'s geometry is read through a path that is not one or two \
                             predicates: it is read-only",
                            collection.id
                        ),
                    )
                })?;
                Some(GeometryEdit {
                    steps,
                    geometry: parsed,
                })
            }
        }
    };
    let rest_method = match edit.method {
        WriteMethod::Replace => WriteMethod::Change,
        m => m,
    };
    let encoded = iri
        .as_ref()
        .map(|i| crate::rest::percent_encode(i.as_str()));
    let path: Vec<&str> = match &encoded {
        Some(e) => vec!["v1", slug.as_str(), e.as_str()],
        None => vec!["v1", slug.as_str()],
    };
    let body = Value::Object(record).to_string();
    let check = || -> Result<(), HttpError> {
        let (Some(wanted), Some(iri)) = (edit.if_match, &iri) else {
            return Ok(());
        };
        let tag = feature_tag(entry, &collection, iri, timeout, view)?;
        let matches = wanted.split(',').map(str::trim).any(|w| match &tag {
            Some(tag) => w == "*" || w.strip_prefix("W/").unwrap_or(w) == tag,
            None => false,
        });
        match (matches, tag) {
            (true, _) => Ok(()),
            (false, Some(tag)) => Err(HttpError(
                412,
                format!("The feature changed since it was read: its ETag is now {tag}"),
            )),
            (false, None) => Err(HttpError(412, "The feature is gone".to_owned())),
        }
    };
    let rest_base = base
        .strip_suffix("/ogc")
        .map_or_else(|| base.to_owned(), |b| format!("{b}/api"));
    // An earlier read of the feature in `If-Match` is checked by `check`, against the feature.
    let mut reply = crate::rest::write(
        state,
        entry,
        &path,
        params,
        &rest_base,
        timeout,
        view,
        &WriteRequest {
            method: rest_method,
            body: body.as_bytes(),
            options: edit.options,
            if_match: None,
            precondition: Some(&check),
            geometry,
        },
    )?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut reply.body, &mut bytes)
        .map_err(|e| crate::internal(&format!("reading a write's answer: {e}")))?;
    let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    // A dry run, a refusal and a delete answer as the REST API does.
    if !matches!(reply.status, 200 | 201) || answer["dry"] == true {
        let mut again = Reply::bytes(
            reply.status,
            reply.content_type.as_deref().unwrap_or("text/plain"),
            bytes,
        );
        again.content_type = reply.content_type;
        again.headers = reply.headers;
        return Ok(again);
    }
    let written = answer["id"]
        .as_str()
        .and_then(|s| NamedNode::new(s).ok())
        .ok_or_else(|| crate::internal("a written record without its id"))?;
    let feature = current(entry, &collection, &written, timeout, view)?
        .ok_or_else(|| crate::internal("a written feature not read back"))?;
    let mut out = feature.clone();
    // In the CRS of the request, also as the feature is stored.
    let stored = match as_stored {
        Some(before) => {
            Stored::of(entry, &collection, &written, timeout, view)?.filter(|s| s.crs == before.crs)
        }
        None => None,
    };
    if let Some(stored) = &stored {
        out["geometry"] = stored.json();
    } else if let Some(geometry) = out.get_mut("geometry") {
        super::reproject(geometry, crs);
    }
    let url = feature_url(base, &collection, &written);
    out["links"] = json!([super::link(&url, "self", super::GEOJSON, "This feature")]);
    let mut answer = super::with_crs(
        Reply::bytes(reply.status, super::GEOJSON, out.to_string().into_bytes()),
        stored.as_ref().map_or(crs.iri(), |s| s.crs.iri()),
    );
    answer.headers.push(("ETag", tag_of(&feature)));
    for (name, value) in &reply.headers {
        if *name == crate::rest::VIOLATIONS {
            answer.headers.push((name, value.clone()));
        }
    }
    if reply.status == 201 {
        answer.headers.push(("Location", url));
    }
    Ok(answer)
}

/// `Content-Crs` (`<iri>`, or the IRI bare): one of the CRSs the collections are offered in.
fn content_crs(given: Option<&str>) -> Result<OutCrs, HttpError> {
    let Some(given) = given else {
        return Ok(OutCrs::Crs84);
    };
    let iri = given.trim().trim_start_matches('<').trim_end_matches('>');
    OutCrs::ALL
        .into_iter()
        .find(|c| c.iri() == iri)
        .ok_or_else(|| {
            HttpError::bad_request(format!(
                "Unsupported Content-Crs {given}: one of {}",
                OutCrs::ALL.map(|c| format!("<{}>", c.iri())).join(", ")
            ))
        })
}

/// A GeoJSON geometry in `crs`, as GeoJSON in CRS84 and as a geometry; `None` for `null`.
fn parse_geometry(
    given: &Value,
    crs: OutCrs,
) -> Result<Option<(Value, tripletrail::geo::Geom)>, HttpError> {
    if given.is_null() {
        return Ok(None);
    }
    let mut lon_lat = given.clone();
    if crs != OutCrs::Crs84 {
        map_coordinates(&mut lon_lat, &|a, b| crs.unproject(a, b));
    }
    let geom = geojson(&lon_lat).ok_or_else(|| not_geojson(given))?;
    Ok(Some((lon_lat, geom)))
}

/// Refuses a GeoJSON geometry in `crs` with a position that is nowhere on Earth, such as one in
/// metres whose CRS the request does not name (#2646).
fn in_degrees(given: &Value, crs: OutCrs) -> Result<(), HttpError> {
    // What a conversion from metres may be past the antimeridian by.
    const ROUNDING: f64 = 1e-9;
    let outside = std::cell::Cell::new(None);
    map_coordinates(&mut given.clone(), &|a, b| {
        let (lon, lat) = crs.unproject(a, b);
        let why = if lon.abs() > 180.0 + ROUNDING {
            Some((
                "longitude",
                180,
                if crs == OutCrs::Epsg4326 { b } else { a },
            ))
        } else if lat.abs() > 90.0 + ROUNDING {
            Some(("latitude", 90, if crs == OutCrs::Epsg4326 { a } else { b }))
        } else {
            None
        };
        outside.set(outside.get().or(why));
        (a, b)
    });
    let Some((axis, limit, value)) = outside.get() else {
        return Ok(());
    };
    let is = if crs == OutCrs::WebMercator {
        format!("The geometry's x {value} is a {axis} that")
    } else {
        format!("The geometry's {axis} {value}")
    };
    Err(HttpError(
        422,
        format!(
            "{is} is not between -{limit} and {limit}. The coordinates are read in <{}>: give \
             another CRS in the header Content-Crs, such as <{}> for Web Mercator metres",
            crs.iri(),
            OutCrs::WebMercator.iri()
        ),
    ))
}

/// A GeoJSON geometry, its coordinates taken for longitude and latitude.
pub(super) fn geojson(given: &Value) -> Option<tripletrail::geo::Geom> {
    let literal = Term::Literal(tripletrail::oxigraph::model::Literal::new_typed_literal(
        given.to_string(),
        tripletrail::geo::GEOJSON_LITERAL,
    ));
    tripletrail::geo::parse_wkt_literal_uncached(&literal).map(|g| (*g).clone())
}

fn not_geojson(given: &Value) -> HttpError {
    HttpError(422, format!("Not a GeoJSON geometry: {given}"))
}

/// Whether two GeoJSON geometries in CRS84 are the same to about a centimetre (the features'
/// 7 decimals): a client that sends the geometry it read back changes nothing, also one that
/// knows no heights (`a` is what the client sent, `b` what is stored).
fn same_geometry(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(x), Value::Array(y))
            if x.len() == 2 && y.len() == 3 && y.iter().all(Value::is_number) =>
        {
            x.iter().zip(y).all(|(x, y)| same_geometry(x, y))
        }
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= 1.5e-7,
            _ => false,
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_geometry(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| same_geometry(v, w)))
        }
        _ => a == b,
    }
}

/// A text property as the REST API takes it: by language. A feature shows a text without its
/// language, so a text the property already has keeps its own, and a new one takes the
/// property's language when it has one only (none for a property without text); with texts in
/// several languages a new text is refused (422), as which language is meant is unknown.
fn text_by_language(
    entry: &Entry,
    iri: Option<&NamedNode>,
    path: &str,
    value: &Value,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Value, HttpError> {
    let texts: Vec<&Value> = match value {
        Value::Null | Value::Object(_) => return Ok(value.clone()),
        Value::Array(a) => a.iter().collect(),
        one => vec![one],
    };
    // The property's texts now, with their languages ("" for none).
    let mut now: Vec<(String, String)> = Vec::new();
    if let Some(iri) = iri {
        let query = format!("SELECT ?v WHERE {{ {iri} {path} ?v FILTER(isLiteral(?v)) }}");
        for row in super::run(entry, &query, timeout, view)? {
            if let Some(Some(Term::Literal(l))) = row.into_iter().next() {
                let lang = l.language().unwrap_or_default().to_owned();
                now.push((l.value().to_owned(), lang));
            }
        }
    }
    let mut langs: Vec<&str> = now.iter().map(|(_, l)| l.as_str()).collect();
    langs.sort_unstable();
    langs.dedup();
    let mut out: Map<String, Value> = Map::new();
    let mut put = |lang: &str, text: &str| {
        let key = if lang.is_empty() { "@none" } else { lang };
        if let Value::Array(a) = out
            .entry(key.to_owned())
            .or_insert_with(|| Value::Array(Vec::new()))
        {
            a.push(text.into());
        }
    };
    for t in texts {
        let text = match t {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        // A text the property has keeps its own language (each one, when it has it in several).
        let kept: Vec<&str> = now
            .iter()
            .filter(|(v, _)| *v == text)
            .map(|(_, l)| l.as_str())
            .collect();
        if !kept.is_empty() {
            for lang in kept {
                put(lang, &text);
            }
            continue;
        }
        // A new text takes the property's one language; with several, which is meant is unknown.
        match langs.as_slice() {
            [] => put("", &text),
            [lang] => put(lang, &text),
            _ => {
                return Err(HttpError(
                    422,
                    format!(
                        "This property has texts in several languages ({}): a feature shows \
                         them without their language, so change them with the REST API \
                         (/api/v1/…), which writes text by language",
                        langs.join(", ")
                    ),
                ));
            }
        }
    }
    Ok(Value::Object(out))
}
