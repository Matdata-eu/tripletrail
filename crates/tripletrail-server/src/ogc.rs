//! `/{ds}/ogc`: OGC API – Features Part 1 (Core, GeoJSON, OpenAPI 3.0) over a dataset (#138).
//! The collections are the node shapes the `ogc-features` reader reads (see [`crate::shapes`]):
//! one per node shape with a target class and a geometry way. A feature is an instance of the
//! class; its geometry is the first way's value as GeoJSON (CRS84), its properties the values
//! of the shape's property shapes, under their keys.

use crate::View;
use crate::admin::Entry;
use crate::api_security::Security;
use crate::{HttpError, Params, Reply, State};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tripletrail::geo::Crs;
use tripletrail::oxigraph::model::vocab::{rdf, rdfs, xsd};
use tripletrail::oxigraph::model::{
    Graph, NamedNode, NamedOrBlankNode, NamedOrBlankNodeRef, Term, TermRef,
};
use tripletrail::oxigraph::sparql::{CancellationToken, QueryResults};
use tripletrail::shapes::{Reader, common_datatype, datatypes_of};

mod cql2;
mod html;
mod joined;
pub(crate) mod write;
pub(crate) use write::{Edit, Writes, allow, new_feature_crs, write};

const SH: &str = "http://www.w3.org/ns/shacl#";
pub(crate) const TTS: &str = "http://w3id.org/tripletrail/shapes#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const GEOF: &str = "http://www.opengis.net/def/function/geosparql/";
const WKT: &str = "http://www.opengis.net/ont/geosparql#wktLiteral";
const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";
const DEFAULT_LIMIT: usize = 10;
const MAX_LIMIT: usize = 10_000;
const GEOJSON: &str = "application/geo+json";
/// RFC 9457 problem details, the body of a 4xx (#659).
const PROBLEM: &str = "application/problem+json";
/// JSON-FG (OGC Features and Geometries JSON, #497): GeoJSON with `time`, `place` (a geometry
/// in another CRS) and `conformsTo`.
pub(crate) const JSON_FG: &str = "application/vnd.ogc.fg+json";
const JSON_FG_CORE: &str = "http://www.opengis.net/spec/json-fg-1/1.0/conf/core";
const JSON: &str = "application/json";
const OPENAPI: &str = "application/vnd.oai.openapi+json;version=3.0";

/// The conformance classes of Part 4 (#1087), named to a caller who may do all it asks (#2199).
const CONFORMANCE_WRITES: &[&str] = &[
    "http://www.opengis.net/spec/ogcapi-features-4/1.0/conf/create-replace-delete",
    "http://www.opengis.net/spec/ogcapi-features-4/1.0/conf/update",
];

/// The conformance classes every caller gets.
const CONFORMANCE: &[&str] = &[
    "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/core",
    "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/geojson",
    JSON_FG_CORE,
    "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/html",
    "http://www.opengis.net/spec/ogcapi-features-1/1.0/conf/oas30",
    "http://www.opengis.net/spec/ogcapi-features-2/1.0/conf/crs",
    "http://www.opengis.net/spec/ogcapi-features-3/1.0/conf/queryables",
    "http://www.opengis.net/spec/ogcapi-features-3/1.0/conf/filter",
    "http://www.opengis.net/spec/ogcapi-features-3/1.0/conf/features-filter",
    "http://www.opengis.net/spec/cql2/1.0/conf/cql2-text",
    "http://www.opengis.net/spec/cql2/1.0/conf/cql2-json",
    "http://www.opengis.net/spec/cql2/1.0/conf/basic-cql2",
    "http://www.opengis.net/spec/cql2/1.0/conf/advanced-comparison-operators",
    "http://www.opengis.net/spec/cql2/1.0/conf/case-insensitive-comparison",
    "http://www.opengis.net/spec/cql2/1.0/conf/property-property",
    "http://www.opengis.net/spec/cql2/1.0/conf/basic-spatial-functions",
    "http://www.opengis.net/spec/cql2/1.0/conf/basic-spatial-functions-plus",
    "http://www.opengis.net/spec/cql2/1.0/conf/spatial-functions",
    "http://www.opengis.net/spec/cql2/1.0/conf/temporal-functions",
];
const EPSG4326: &str = "http://www.opengis.net/def/crs/EPSG/0/4326";
const EPSG3857: &str = "http://www.opengis.net/def/crs/EPSG/0/3857";
/// Earth radius of Web Mercator, in metres.
const MERCATOR_R: f64 = 6_378_137.0;

/// The query parameters of the items, besides the property filters.
const ITEMS_PARAMS: &[&str] = &[
    "f",
    "limit",
    "offset",
    "bbox",
    "bbox-crs",
    "crs",
    "datetime",
    "geometries",
    "timeout",
    "filter",
    "filter-lang",
    "filter-crs",
    "area",
    "rel",
    "dist",
    "properties",
    "lang",
];

/// The query parameters of one feature (`…/items/{id}`).
const ITEM_PARAMS: &[&str] = &["f", "crs", "geometries", "timeout", "properties", "lang"];

/// The properties a feature carries (`properties`, from OGC API Features Part 6, #356).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Chosen {
    /// None given: the collection's facets, the properties a map shows and filters by, with
    /// each IRI value as its label, as a map client reads them.
    Facets,
    /// `properties=*`: every property the shapes describe, with IRIs as IRIs.
    All,
    /// `properties=a,b`: those (properties or facets, by key), with IRIs as IRIs.
    Keys(Vec<String>),
}

impl Chosen {
    fn of(params: &Params, collection: &Collection) -> Result<Self, HttpError> {
        let Some(given) = params.get("properties") else {
            // A collection without facets (hand-written shapes without `tts:facet`) keeps
            // all its properties rather than none.
            return Ok(if collection.facets.is_empty() {
                Chosen::All
            } else {
                Chosen::Facets
            });
        };
        if given.trim() == "*" {
            return Ok(Chosen::All);
        }
        let keys: Vec<String> = given
            .split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_owned)
            .collect();
        for key in &keys {
            let known = collection.properties.iter().any(|(k, _)| k == key)
                || collection.facets.iter().any(|f| &f.key == key);
            if !known {
                return Err(HttpError::bad_request(format!(
                    "Unknown property {key} in properties: see {}'s queryables, or * for all",
                    collection.id
                )));
            }
        }
        Ok(Chosen::Keys(keys))
    }

    /// `(key, pattern binding ?v to the values of ?f)` of the properties chosen, in the
    /// shapes' order.
    fn patterns(&self, collection: &Collection) -> Vec<(String, String)> {
        let facets = || {
            collection
                .facets
                .iter()
                .map(|f| (f.key.clone(), f.bind("?f", "?v")))
        };
        let properties = || {
            collection
                .properties
                .iter()
                .map(|(k, path)| (k.clone(), format!(" ?f {path} ?v .")))
        };
        match self {
            Chosen::Facets => facets().collect(),
            Chosen::All => properties().collect(),
            Chosen::Keys(keys) => {
                let mut out: Vec<(String, String)> =
                    properties().filter(|(k, _)| keys.contains(k)).collect();
                // A facet the shapes compute (`tts:select`) has no property of its own.
                let more: Vec<(String, String)> = facets()
                    .filter(|(k, _)| keys.contains(k) && !out.iter().any(|(o, _)| o == k))
                    .collect();
                out.extend(more);
                out
            }
        }
    }
}

/// A CRS features are given or asked for in (OGC API – Features Part 2).
#[derive(Clone, Copy, Debug, PartialEq)]
enum OutCrs {
    /// Longitude, latitude: the default.
    Crs84,
    /// Latitude, longitude, as EPSG defines its axes.
    Epsg4326,
    /// Web Mercator metres, x then y.
    WebMercator,
}

impl OutCrs {
    const ALL: [OutCrs; 3] = [OutCrs::Crs84, OutCrs::Epsg4326, OutCrs::WebMercator];

    fn iri(self) -> &'static str {
        match self {
            OutCrs::Crs84 => CRS84,
            OutCrs::Epsg4326 => EPSG4326,
            OutCrs::WebMercator => EPSG3857,
        }
    }

    /// The CRS parameter `name` (`crs`, `bbox-crs`): CRS84 when absent.
    fn of(params: &Params, name: &str) -> Result<Self, HttpError> {
        let Some(asked) = params.get(name) else {
            return Ok(OutCrs::Crs84);
        };
        let iri = asked.trim_start_matches('<').trim_end_matches('>');
        OutCrs::ALL
            .into_iter()
            .find(|c| c.iri() == iri)
            .ok_or_else(|| {
                HttpError::bad_request(format!(
                    "Unsupported {name} {asked}: one of {}",
                    OutCrs::ALL.map(OutCrs::iri).join(", ")
                ))
            })
    }

    /// A longitude and latitude in this CRS's axis order.
    fn project(self, lon: f64, lat: f64) -> (f64, f64) {
        match self {
            OutCrs::Crs84 => (lon, lat),
            OutCrs::Epsg4326 => (lat, lon),
            OutCrs::WebMercator => {
                let lat = lat.clamp(-85.051_128_779_806_59, 85.051_128_779_806_59);
                (
                    MERCATOR_R * lon.to_radians(),
                    MERCATOR_R * lat.to_radians().tan().asinh(),
                )
            }
        }
    }

    /// A point of this CRS as longitude and latitude.
    fn unproject(self, a: f64, b: f64) -> (f64, f64) {
        match self {
            OutCrs::Crs84 => (a, b),
            OutCrs::Epsg4326 => (b, a),
            OutCrs::WebMercator => (
                (a / MERCATOR_R).to_degrees(),
                (b / MERCATOR_R).sinh().atan().to_degrees(),
            ),
        }
    }
}

/// `geometry`, GeoJSON in CRS84, with its coordinates in `crs`: Web Mercator's to the
/// centimetre, as a PostGIS `ST_AsGeoJSON(…, 2)` writes them.
fn reproject(geometry: &mut Value, crs: OutCrs) {
    match crs {
        OutCrs::Crs84 => {}
        OutCrs::Epsg4326 => map_coordinates(geometry, &|lon, lat| (lat, lon)),
        OutCrs::WebMercator => map_coordinates(geometry, &|lon, lat| {
            let (x, y) = crs.project(lon, lat);
            (round_to(x, 2), round_to(y, 2))
        }),
    }
}

/// The most decimals of a longitude or latitude in the features: 7, about a centimetre, as
/// RINF Atlas's PostGIS writes them (`ST_AsGeoJSON(…, 7)`) and well under RFC 7946's advice of
/// 6 (§11.2). More seldom means anything (values transformed from another CRS, or written with
/// a double's noise, carry 15), and those digits made a page of tracks half again as big
/// gzipped (#316).
const DEGREE_DECIMALS: i32 = 7;

/// `geometry`, GeoJSON, with its longitudes and latitudes to [`DEGREE_DECIMALS`].
fn round_degrees(geometry: &mut Value) {
    map_coordinates(geometry, &|lon, lat| {
        (
            round_to(lon, DEGREE_DECIMALS),
            round_to(lat, DEGREE_DECIMALS),
        )
    });
}

/// `x` to `decimals` places.
fn round_to(x: f64, decimals: i32) -> f64 {
    let scale = 10f64.powi(decimals);
    let r = (x * scale).round() / scale;
    if r.is_finite() { r } else { x }
}

/// `geometry`, GeoJSON, with each position's first two ordinates through `f`.
fn map_coordinates(geometry: &mut Value, f: &dyn Fn(f64, f64) -> (f64, f64)) {
    fn walk(v: &mut Value, f: &dyn Fn(f64, f64) -> (f64, f64)) {
        let Value::Array(items) = v else { return };
        if let [Value::Number(a), Value::Number(b), ..] = items.as_slice()
            && let (Some(a), Some(b)) = (a.as_f64(), b.as_f64())
        {
            let (x, y) = f(a, b);
            // The numbers as they were (an integer stays one) where they only move.
            if (x, y) == (b, a) {
                items.swap(0, 1);
                return;
            }
            for (item, (old, new)) in items.iter_mut().zip([(a, x), (b, y)]) {
                if new != old {
                    // A whole number as an integer, as `geof:asGeoJSON` writes it.
                    let number = if new.fract() == 0.0 && new.abs() < 1e15 {
                        Some(serde_json::Number::from(new as i64))
                    } else {
                        serde_json::Number::from_f64(new)
                    };
                    if let Some(number) = number {
                        *item = Value::Number(number);
                    }
                }
            }
            return;
        }
        for item in items {
            walk(item, f);
        }
    }
    if let Some(coordinates) = geometry.get_mut("coordinates") {
        walk(coordinates, f);
    }
    if let Some(Value::Array(parts)) = geometry.get_mut("geometries") {
        for part in parts {
            map_coordinates(part, f);
        }
    }
}

/// A feature collection: what it reads of the dataset.
#[derive(Clone)]
pub(crate) struct Collection {
    pub(crate) id: String,
    pub(crate) class: NamedNode,
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    /// The geometry ways (see [`crate::geometry_ways`]).
    pub(crate) geometry: crate::geometry_ways::Ways,
    /// `(key, SPARQL path)` of the property shapes.
    properties: Vec<(String, String)>,
    /// Keys of the properties items can be filtered on (`?key=value`): those with an
    /// `tts:facet`.
    filters: Vec<String>,
    /// The properties with an `tts:facet`, in shape order.
    pub(crate) facets: Vec<Facet>,
    /// The JSON Schema of each property, for `/queryables`.
    schemas: HashMap<String, Value>,
    /// `tts:minZoom`: the lowest zoom a map shows the collection at.
    pub(crate) min_zoom: Option<u32>,
    /// `tts:mergeBelow`: the zoom below which a map tile sends one of the features smaller than
    /// a pixel there (#597); 0 sends every one.
    pub(crate) merge_below: Option<u32>,
    /// `tts:drawOrder`: higher draws on top of the collections with the same geometry kind.
    pub(crate) draw_order: Option<i64>,
    /// The node shape's `sh:order`: where a map's legend lists the collection.
    pub(crate) order: Option<i64>,
    /// `tts:color` (`#rrggbb`): the collection's colour on a map.
    pub(crate) color: Option<String>,
    /// `tts:instances`: how many features the profile counted (generated shapes).
    pub(crate) instances: Option<u64>,
    /// The paths `tts:time` marks, which JSON-FG's `time` and the temporal extent read.
    time: Time,
    /// Whether the shapes declare where the validity of the class's features is
    /// (`tts:validity` on a node shape of the class, #302), which `datetime` filters on as
    /// `tts:time` does.
    validity: bool,
    /// The map views (`tts:MapView`) that show the collection, with what each sets on it.
    pub(crate) views: Vec<ViewPart>,
    /// The dataset's base IRI (`--base-iri`, when it has one): the ids of the features under
    /// it are their IRIs' local part (#497). Set by [`find`].
    id_base: Option<String>,
    /// What the map takes out of the labels it shows: the `tts:labelStrip` patterns of all the
    /// shapes, one of them (#260). The same in every collection of a dataset.
    pub(crate) label_strip: Option<regex::Regex>,
    /// Whether its node shape is of a set with `tts:mostSpecificOnly` (#448).
    most_specific: bool,
    /// The classes of other shown collections, proper subclasses of this one's, whose
    /// instances it leaves out (#448): empty but for a collection of such a set.
    pub(crate) excludes: Vec<NamedNode>,
}

/// A facet of a collection (a property shape with `tts:facet`): what a map counts and filters
/// its features by.
#[derive(Clone, PartialEq)]
pub(crate) struct Facet {
    pub(crate) key: String,
    pub(crate) title: String,
    /// Its names by language ([`names_of`]), of which `title` is the first.
    pub(crate) names: Vec<(Option<String>, String)>,
    /// The property's path, in SPARQL.
    pub(crate) path: String,
    /// `tts:Facet-Range` (numbers and dates) rather than `tts:Facet-Values`.
    pub(crate) range: bool,
    /// `tts:Facet-Text`: searched for text its values contain.
    pub(crate) text: bool,
    /// `sh:datatype`: what a range's bounds are read as.
    pub(crate) datatype: Option<String>,
    /// Whether the values are dates with and without a time (#1839), which SPARQL does not
    /// compare with one another: a range then compares their texts.
    pub(crate) mixed_dates: bool,
    /// `qudt:hasUnit`, as a symbol (`km/h`): the unit of a range's numbers.
    pub(crate) unit: Option<String>,
    /// `tts:colorClasses`: a range's classes when a map is coloured by it, low to high, each
    /// up to a number (inclusive) but the last, with an optional label.
    pub(crate) classes: Vec<(Option<f64>, Option<String>)>,
    /// `tts:colorBy`: the facet's place among those a map's "Colour by" offers first.
    pub(crate) color_by: Option<i64>,
    /// `tts:select`: a SPARQL group pattern that gives the feature (`$this`) its value
    /// (`?value`), in place of the path: a value computed from the data, such as whether a
    /// track meets a requirement.
    pub(crate) select: Option<String>,
}

impl Facet {
    /// Whether a range's numbers are years (`xsd:gYear`), which are written without a separator
    /// for thousands (#2210).
    pub(crate) fn is_year(&self) -> bool {
        self.range && self.datatype.as_deref().and_then(|d| d.strip_prefix(XSD)) == Some("gYear")
    }
}

impl Facet {
    /// A pattern that binds the facet's values of `f` to `v` (both `?name`): the path as a
    /// triple pattern, or the facet's `tts:select` with its other variables renamed so that
    /// they meet nothing outside it. It goes where `f` is bound, so that an `OPTIONAL` in it
    /// keeps the features without a value.
    pub(crate) fn bind(&self, f: &str, v: &str) -> String {
        match &self.select {
            None => format!(" {f} {} {v} .", self.path),
            // The shape check refused a pattern that cannot be inlined: this one fails anyway.
            Some(select) => tripletrail::shapes::inline_select(select, f, v)
                .unwrap_or_else(|_| format!(" {select} .")),
        }
    }
}

/// What a map view (`tts:MapView`) sets on one collection it shows.
#[derive(Clone, PartialEq)]
pub(crate) struct ViewPart {
    /// The view's `tts:key`.
    pub(crate) key: String,
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    pub(crate) order: Option<i64>,
    /// The view's filters on the collection's facets: `(facet key, choice)`.
    pub(crate) filters: Vec<(String, ViewChoice)>,
    /// The facet the view colours the collection by.
    pub(crate) color: Option<String>,
    /// The facets the view lists first in the collection's filter panel, in its order.
    pub(crate) facets: Vec<String>,
    /// Whether the view shows the collection; one it hides has only its listed facets, for
    /// when it is shown by hand.
    pub(crate) shows: bool,
}

/// A map view's filter on one facet.
#[derive(Clone, PartialEq)]
pub(crate) enum ViewChoice {
    /// The values kept (`sh:in`), as the map's filters take them: an IRI or a literal's text.
    Values(Vec<String>),
    /// A range facet's bounds (`sh:minInclusive`, `sh:maxInclusive`).
    Range(Option<String>, Option<String>),
}

/// The map views of `shapes` (`tts:MapView`, not `sh:deactivated`), with what each sets on
/// each collection whose class it shows: its filters, colour and listed facets on the facets
/// the collection has, the others left out.
fn add_views(shapes: &Graph, collections: &mut [Collection]) {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let tts = |local: &str| NamedNode::new_unchecked(format!("{TTS}{local}"));
    let text = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Option<String> {
        match shapes.object_for_subject_predicate(s, p)? {
            TermRef::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        }
    };
    let value = |t: TermRef<'_>| match t {
        TermRef::NamedNode(n) => Some(n.as_str().to_owned()),
        TermRef::Literal(l) => Some(l.value().to_owned()),
        _ => None,
    };
    let mut views: Vec<NamedOrBlankNode> = shapes
        .subjects_for_predicate_object(rdf::TYPE, &tts("MapView"))
        .map(NamedOrBlankNodeRef::into_owned)
        .collect();
    views.sort_by_key(ToString::to_string);
    let mut keys = HashSet::new();
    for view in &views {
        let view = view.as_ref();
        if text(view, &sh("deactivated")).as_deref() == Some("true") {
            continue;
        }
        let key = text(view, &tts("key")).unwrap_or_else(|| match view {
            NamedOrBlankNodeRef::NamedNode(n) => local_name(n.as_str()).to_owned(),
            NamedOrBlankNodeRef::BlankNode(b) => b.as_str().to_owned(),
        });
        // The first view of a key.
        if !keys.insert(key.clone()) {
            continue;
        }
        let classes: Vec<TermRef<'_>> = shapes
            .objects_for_subject_predicate(view, &tts("showsClass"))
            .collect();
        let filters: Vec<(String, NamedOrBlankNodeRef<'_>)> = shapes
            .objects_for_subject_predicate(view, &tts("filter"))
            .filter_map(|f| match f {
                TermRef::NamedNode(n) => Some(NamedOrBlankNodeRef::from(n)),
                TermRef::BlankNode(b) => Some(NamedOrBlankNodeRef::from(b)),
                _ => None,
            })
            .filter_map(|f| Some((text(f, &tts("key"))?, f)))
            .collect();
        let color = text(view, &tts("colorFacet"));
        let listed: Vec<String> = shapes
            .object_for_subject_predicate(view, &tts("listsFacets"))
            .and_then(|head| rdf_list(shapes, head))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| match t {
                TermRef::Literal(l) => Some(l.value().to_owned()),
                _ => None,
            })
            .collect();
        for c in collections.iter_mut() {
            let facet = |k: &str| c.facets.iter().find(|f| f.key == k);
            let lists: Vec<String> = listed
                .iter()
                .filter(|k| facet(k).is_some_and(|f| !f.text))
                .cloned()
                .collect();
            if !classes.contains(&TermRef::from(c.class.as_ref())) {
                if !lists.is_empty() {
                    c.views.push(ViewPart {
                        key: key.clone(),
                        title: String::new(),
                        description: None,
                        order: None,
                        filters: Vec::new(),
                        color: None,
                        facets: lists,
                        shows: false,
                    });
                }
                continue;
            }
            let mut chosen = Vec::new();
            for (k, f) in &filters {
                let Some(facet) = facet(k) else { continue };
                let choice = if facet.range {
                    let (min, max) = (
                        shapes
                            .object_for_subject_predicate(*f, &sh("minInclusive"))
                            .and_then(value),
                        shapes
                            .object_for_subject_predicate(*f, &sh("maxInclusive"))
                            .and_then(value),
                    );
                    if min.is_none() && max.is_none() {
                        continue;
                    }
                    ViewChoice::Range(min, max)
                } else if facet.text {
                    continue;
                } else {
                    let values: Vec<String> = shapes
                        .object_for_subject_predicate(*f, &sh("in"))
                        .and_then(|head| rdf_list(shapes, head))
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(value)
                        .collect();
                    if values.is_empty() {
                        continue;
                    }
                    ViewChoice::Values(values)
                };
                chosen.push((k.clone(), choice));
            }
            c.views.push(ViewPart {
                key: key.clone(),
                title: text(view, &rdfs::LABEL.into_owned())
                    .unwrap_or_else(|| tripletrail::shapes::decoded(&key)),
                description: text(view, &rdfs::COMMENT.into_owned()),
                order: text(view, &sh("order")).and_then(|o| o.trim().parse().ok()),
                filters: chosen,
                color: color.clone().filter(|k| facet(k).is_some_and(|f| !f.text)),
                facets: lists,
                shows: true,
            });
        }
    }
}

/// QUDT's unit IRIs.
const QUDT_UNIT: &str = "http://qudt.org/vocab/unit/";

/// The symbol of a QUDT unit (`unit:KiloM-PER-HR` is `km/h`), else its local name.
pub(crate) fn unit_symbol(iri: &str) -> String {
    let local = iri
        .strip_prefix(QUDT_UNIT)
        .unwrap_or_else(|| local_name(iri));
    let symbol = match local {
        "M" => "m",
        "KiloM" => "km",
        "MilliM" => "mm",
        "CentiM" => "cm",
        "M2" => "m²",
        "M3" => "m³",
        "SEC" => "s",
        "MIN" => "min",
        "HR" => "h",
        "DAY" => "d",
        "KiloM-PER-HR" => "km/h",
        "M-PER-SEC" => "m/s",
        "M-PER-SEC2" => "m/s²",
        "MilliM-PER-M" => "mm/m",
        "PERMITTIVITY_REL" | "PERCENT" => "%",
        "GM" => "g",
        "KiloGM" => "kg",
        "TONNE" => "t",
        "TONNE-PER-M" => "t/m",
        "N" => "N",
        "KiloN" => "kN",
        "A" => "A",
        "A-PER-M" => "A/m",
        "V" => "V",
        "KiloV" => "kV",
        "W" => "W",
        "KiloW" => "kW",
        "MegaW" => "MW",
        "HZ" => "Hz",
        "DEG" => "°",
        "DEG_C" => "°C",
        other => other,
    };
    symbol.to_owned()
}

/// SPARQL paths to a feature's time (`tts:time` on its property shapes).
#[derive(Clone, Default, PartialEq)]
struct Time {
    instant: Option<String>,
    start: Option<String>,
    end: Option<String>,
}

impl Time {
    fn is_empty(&self) -> bool {
        self.instant.is_none() && self.start.is_none() && self.end.is_none()
    }

    /// Takes `path`, that of the property shape `p`, when `tts:time` marks it.
    fn mark(&mut self, shapes: &Graph, p: NamedOrBlankNodeRef<'_>, path: &str) {
        let time = NamedNode::new_unchecked(format!("{TTS}time"));
        let Some(TermRef::NamedNode(role)) = shapes.object_for_subject_predicate(p, &time) else {
            return;
        };
        let slot = match role.as_str().strip_prefix(TTS) {
            Some("Time-Instant") => &mut self.instant,
            Some("Time-Start") => &mut self.start,
            Some("Time-End") => &mut self.end,
            _ => return,
        };
        slot.get_or_insert_with(|| path.to_owned());
    }

    /// The marks on the shapes that target `class`: `datetime` reads those of a shape without
    /// a geometry too (#2257).
    fn of_class(shapes: &Graph, class: &NamedNode) -> Time {
        let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
        let mut nodes: Vec<_> = shapes
            .subjects_for_predicate_object(&sh("targetClass"), class)
            .collect();
        nodes.sort_by_key(ToString::to_string);
        let mut time = Time::default();
        for node in nodes {
            for p in shapes
                .objects_for_subject_predicate(node, &sh("property"))
                .filter_map(subject)
            {
                if let Some(path) = shapes
                    .object_for_subject_predicate(p, &sh("path"))
                    .and_then(|path| sparql_path(shapes, path))
                {
                    time.mark(shapes, p, &path);
                }
            }
        }
        time
    }
}

impl Collection {
    /// Whether `other` reads the same features with the same properties, facets and map
    /// settings: a shapes profile's collection that the dataset's own indexes and caches can
    /// serve (#1406).
    pub(crate) fn reads_same(&self, other: &Collection) -> bool {
        // Every field by name, with no `..`: a field added to `Collection` does not compile
        // until it is compared here, so the dataset's caches never serve a profile that
        // reads otherwise.
        let Collection {
            id,
            class,
            title,
            description,
            geometry,
            properties,
            filters,
            facets,
            schemas,
            min_zoom,
            merge_below,
            draw_order,
            order,
            color,
            instances,
            time,
            validity,
            views,
            id_base,
            label_strip,
            most_specific,
            excludes,
        } = self;
        *id == other.id
            && *class == other.class
            && *title == other.title
            && *description == other.description
            && *geometry == other.geometry
            && *properties == other.properties
            && *filters == other.filters
            && *facets == other.facets
            && *schemas == other.schemas
            && *min_zoom == other.min_zoom
            && *merge_below == other.merge_below
            && *draw_order == other.draw_order
            && *order == other.order
            && *color == other.color
            && *instances == other.instances
            && *time == other.time
            && *validity == other.validity
            && *views == other.views
            && *id_base == other.id_base
            && label_strip.as_ref().map(regex::Regex::as_str)
                == other.label_strip.as_ref().map(regex::Regex::as_str)
            && *most_specific == other.most_specific
            && *excludes == other.excludes
    }

    /// Whether the shapes say when the features are valid (`tts:time` or `tts:validity`),
    /// which `datetime` filters on.
    pub(crate) fn has_time(&self) -> bool {
        !self.time.is_empty() || self.validity
    }

    /// The SPARQL over `?f` of the items' `datetime` (#37): the features whose time meets it,
    /// and those without a time (or with none that can be read), which Part 1 asks to keep
    /// (requirement 26 C, #1932). Empty when the collection has no time.
    fn time_or_none(&self, datetime: &str) -> Result<String, HttpError> {
        let time = self.time_filter(datetime)?;
        if time.is_empty() {
            return Ok(time);
        }
        let class = self.class.as_str();
        // Without the features that have a time (a period open at both ends meets every one)
        // and don't meet `datetime`. Two sets rather than a test per feature: 0.2 s instead of
        // 2.3 s on 200,000 features.
        Ok(format!(
            " MINUS {{ ?f a <{class}> . ?f <{TT_FN}validDuring> \"../..\"^^<{TT_FN}period> . \
             MINUS {{ ?f a <{class}> .{time} }} }}"
        ))
    }

    /// The SPARQL over `?f` that keeps the features whose time meets `datetime`: empty when
    /// the collection has neither `tts:time` nor `tts:validity`.
    fn time_filter(&self, datetime: &str) -> Result<String, HttpError> {
        time_filter(self.has_time(), datetime)
    }

    /// [`Collection::time_filter`] as a `FILTER EXISTS` that names the collection's class
    /// again, for a pattern whose class triple is not in the same group (the map's tiles and
    /// facets): `tt:validDuring` then reads only that class's declared validity, for the row
    /// at hand (#302). Empty as `time_filter` is.
    pub(crate) fn time_exists(&self, datetime: &str) -> Result<String, HttpError> {
        let time = self.time_filter(datetime)?;
        if time.is_empty() {
            return Ok(time);
        }
        Ok(format!(
            " FILTER EXISTS {{ ?f a <{}> .{time} }}",
            self.class.as_str()
        ))
    }
}

/// Answers `GET /{ds}/ogc/{rest}`; `base` is the absolute URL of `/{ds}/ogc`. The page is
/// HTML for `f=html`, or without `f` when `html_first` (the client's `Accept` names HTML
/// before JSON); JSON otherwise.
#[allow(clippy::too_many_arguments)]
pub(crate) fn route(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    html_first: bool,
    fg_first: bool,
    view: &View,
    lang: &str,
    writes: Writes,
    security: Security,
    hides_version: bool,
) -> Result<Reply, HttpError> {
    let as_html = match params.get("f") {
        Some(f) => f == "html",
        None => html_first,
    };
    let fg = match params.get("f") {
        Some(f) => f == "jsonfg",
        None => fg_first && !html_first,
    };
    let mut reply = answer(
        state,
        entry,
        rest,
        params,
        base,
        timeout,
        fg,
        view,
        lang,
        writes,
        security,
        hides_version,
    )?;
    if as_html {
        reply = html::page(rest, params, base, reply, &state.options.branding)?;
    }
    reply.headers.push(("Vary", "Accept".to_owned()));
    Ok(reply)
}

/// The JSON document of `GET /{ds}/ogc/{rest}`. `view`: the graphs the caller may read,
/// when not all (#203); everything is then read from those graphs only. `fg`: features in
/// JSON-FG rather than GeoJSON. `writes`: what the caller may write, which the conformance
/// classes and the OpenAPI definition name.
#[allow(clippy::too_many_arguments)]
fn answer(
    state: &State,
    entry: &Entry,
    rest: &[&str],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    fg: bool,
    view: &View,
    lang: &str,
    writes: Writes,
    security: Security,
    hides_version: bool,
) -> Result<Reply, HttpError> {
    let format = params.get("f");
    let json_only = |allowed: &[&str]| -> Result<(), HttpError> {
        match format {
            None | Some("html") => Ok(()),
            Some(f) if allowed.contains(&f) => Ok(()),
            Some(f) => Err(HttpError(
                406,
                format!("Unsupported format {f}: one of {}", allowed.join(", ")),
            )),
        }
    };
    let only_params = |allowed: &[&str]| -> Result<(), HttpError> {
        for (name, _) in &params.0 {
            if !allowed.contains(&name.as_str()) {
                return Err(HttpError::bad_request(format!(
                    "Unknown parameter {name}: this resource takes {}",
                    allowed.join(", ")
                )));
            }
        }
        Ok(())
    };
    match rest {
        [] => {
            only_params(&["f"])?;
            json_only(&["json"])?;
            Ok(json(JSON, &landing(entry, base)))
        }
        ["conformance"] => {
            only_params(&["f"])?;
            json_only(&["json"])?;
            let mut classes = CONFORMANCE.to_vec();
            if writes == Writes::All {
                classes.extend(CONFORMANCE_WRITES);
            }
            Ok(json(JSON, &json!({ "conformsTo": classes })))
        }
        ["api"] => {
            only_params(&["f"])?;
            json_only(&["json"])?;
            let collections = collections(state, entry, view)?;
            // The Part 4 writes of the collections the caller may write (#1429), as `OPTIONS`
            // lists them.
            let mut writable = Vec::new();
            if writes != Writes::None {
                for c in collections.iter() {
                    if write::writable(state, entry, view, c)? {
                        writable.push(c.id.clone());
                    }
                }
            }
            Ok(json(
                OPENAPI,
                &openapi(
                    entry,
                    base,
                    &collections,
                    writes,
                    &writable,
                    security,
                    hides_version,
                ),
            ))
        }
        ["collections"] => {
            only_params(&["f"])?;
            json_only(&["json"])?;
            let (collections, version) = versioned(state, entry, view)?;
            let extents = extents(entry, version, &collections, view);
            let empty = if crate::shapes::lists_empty_collections(state, entry) {
                Arc::default()
            } else {
                empty_collections(state, entry, version, &collections, view)
            };
            let list: Vec<Value> = collections
                .iter()
                .filter(|c| !empty.contains(&c.id))
                .map(|c| describe(c, base, extents.get(&c.id)))
                .collect();
            Ok(json(
                JSON,
                &json!({
                    "links": [
                        link(&format!("{base}/collections"), "self", JSON, "The collections"),
                        link(
                            &html::with_format(&format!("{base}/collections"), "html"),
                            "alternate",
                            html::LINK_TYPE,
                            "The collections as HTML",
                        ),
                    ],
                    "collections": list,
                }),
            ))
        }
        ["collections", id] => {
            only_params(&["f"])?;
            json_only(&["json"])?;
            let collection = find(state, entry, id, view)?;
            let (collections, version) = versioned(state, entry, view)?;
            let extents = extents(entry, version, &collections, view);
            Ok(json(
                JSON,
                &describe(&collection, base, extents.get(&collection.id)),
            ))
        }
        ["collections", id, "queryables"] => {
            only_params(&["f"])?;
            json_only(&["json", "schema+json"])?;
            let collection = find(state, entry, id, view)?;
            let keys = crate::rest::write_keys(state, entry, view, &collection.class)?;
            Ok(json(
                SCHEMA,
                &queryables(&collection, base, keys.as_ref().map(|(_, k)| k.as_slice())),
            ))
        }
        ["collections", id, "items"] => {
            let collection = find(state, entry, id, view)?;
            let (layers, _) = versioned(state, entry, view)?;
            let mut allowed = ITEMS_PARAMS.to_vec();
            allowed.extend(collection.filters.iter().map(String::as_str));
            // An area of another layer takes that layer's own filters (#33).
            let layer_keys = layer_params(&layers, params);
            allowed.extend(layer_keys.iter().map(String::as_str));
            only_params(&allowed)?;
            json_only(&["json", "geojson", "jsonfg"])?;
            let version = data_version_for(state, entry, view);
            let mut reply = items(
                entry,
                &collection,
                &layers,
                params,
                base,
                timeout,
                fg,
                view,
                version,
                lang,
            )?;
            // Part 1 has `datetime` match every feature without a time, so the answer is right,
            // but a client can't see that nothing was filtered (#1792).
            if params.get("datetime").is_some() && !collection.has_time() {
                reply.headers.push((IGNORED, "datetime".to_owned()));
            }
            Ok(reply)
        }
        // The id is the percent-encoded IRI; a client that leaves its slashes unencoded
        // (the OGC test suite) sends it over several segments.
        ["collections", id, "items", first, more @ ..] => {
            only_params(ITEM_PARAMS)?;
            json_only(&["json", "geojson", "jsonfg"])?;
            let collection = find(state, entry, id, view)?;
            let fid = std::iter::once(*first)
                .chain(more.iter().copied())
                .collect::<Vec<_>>()
                .join("/");
            let iri = percent_decode(&fid)
                .and_then(|s| collection.feature_iri(&s))
                .ok_or_else(|| HttpError(404, format!("No feature {fid}")))?;
            let version = data_version_for(state, entry, view);
            feature(
                entry,
                &collection,
                &iri,
                params,
                base,
                timeout,
                fg,
                view,
                (lang, version),
            )
        }
        _ => Err(HttpError(404, "Not found".to_owned())),
    }
}

fn json(content_type: &str, value: &Value) -> Reply {
    Reply::bytes(200, content_type, value.to_string().into_bytes())
}

fn link(href: &str, rel: &str, kind: &str, title: &str) -> Value {
    json!({ "href": href, "rel": rel, "type": kind, "title": title })
}

fn landing(entry: &Entry, base: &str) -> Value {
    json!({
        "title": entry.name,
        "description": format!("OGC API – Features over the dataset {}", entry.name),
        "links": [
            link(base, "self", JSON, "This document"),
            link(&html::with_format(base, "html"), "alternate", html::LINK_TYPE, "This document as HTML"),
            link(&format!("{base}/api"), "service-desc", OPENAPI, "The API definition"),
            link(&format!("{base}/conformance"), "conformance", JSON, "Conformance classes"),
            link(&format!("{base}/collections"), "data", JSON, "The feature collections"),
        ],
    })
}

/// The media type of the queryables.
const SCHEMA: &str = "application/schema+json";

impl Collection {
    /// Whether values of the property `key` may be an `xsd:gYear` or an `xsd:gYearMonth`, going
    /// by its schema: those are declared as text, as what holds values of several datatypes is.
    fn may_be_years(&self, key: &str) -> bool {
        self.schemas.get(key).is_none_or(|schema| {
            !matches!(
                schema["type"].as_str(),
                Some("integer" | "number" | "boolean")
            ) && schema.get("format").is_none()
        })
    }
}

/// `…/queryables`: the properties a `filter` may name, as a JSON Schema. A property that a
/// Part 4 write cannot change is `readOnly` (#1097), so that QGIS does not offer it for editing
/// nor send it: one whose path is not one predicate (or its inverse), and every property of a
/// collection whose class the REST API has no dataset for (`keys` is `None`).
fn queryables(
    collection: &Collection,
    base: &str,
    keys: Option<&[crate::rest::WriteKey]>,
) -> Value {
    let url = format!("{base}/collections/{}/queryables", collection.id);
    let mut properties = Map::new();
    properties.insert(
        cql2::GEOMETRY.to_owned(),
        json!({ "title": "Geometry", "format": "geometry-any", "x-ogc-role": "primary-geometry" }),
    );
    for (key, path) in &collection.properties {
        let mut schema = collection
            .schemas
            .get(key)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let writable = keys.is_some_and(|keys| keys.iter().any(|k| &k.path == path && k.writable));
        if !writable && let Value::Object(schema) = &mut schema {
            schema.insert("readOnly".into(), true.into());
        }
        properties.insert(key.clone(), schema);
    }
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": url,
        "type": "object",
        "title": collection.title,
        "properties": properties,
        "additionalProperties": false,
    })
}

/// Whether values of `datatypes` are dates with and without a time side by side (#1839).
pub(crate) fn mixed_dates(datatypes: &[NamedNode]) -> bool {
    use tripletrail::oxigraph::model::vocab::xsd;
    datatypes.len() > 1
        && datatypes
            .iter()
            .any(|d| [xsd::DATE, xsd::G_YEAR, xsd::G_YEAR_MONTH].contains(&d.as_ref()))
}

/// The names of a property shape by language (`None`: without one), the one for a reader whose
/// language is not known first: without a language, else English (#1736).
pub(crate) fn names_of(
    shapes: &Graph,
    p: NamedOrBlankNodeRef<'_>,
) -> Vec<(Option<String>, String)> {
    let name = NamedNode::new_unchecked(format!("{SH}name"));
    let mut out: Vec<(Option<String>, String)> = shapes
        .objects_for_subject_predicate(p, &name)
        .filter_map(|o| match o {
            TermRef::Literal(l) if !l.value().trim().is_empty() => {
                Some((l.language().map(str::to_owned), l.value().to_owned()))
            }
            _ => None,
        })
        .collect();
    out.sort_by_cached_key(|(l, text)| {
        (
            l.is_some(),
            l.as_deref() != Some("en"),
            l.clone(),
            text.clone(),
        )
    });
    out
}

/// Of `names`, the one that suits a reader of `lang` best, when there is a choice.
pub(crate) fn name_for<'a>(names: &'a [(Option<String>, String)], lang: &str) -> Option<&'a str> {
    if names.len() < 2 {
        return None;
    }
    names
        .iter()
        .min_by_key(|(l, _)| crate::tiles::label_rank(l.as_deref(), lang))
        .map(|(_, text)| text.as_str())
}

/// The JSON Schema of a property shape: its title and the type its `sh:datatype` or
/// `sh:nodeKind` gives.
pub(crate) fn property_schema(shapes: &Graph, p: NamedOrBlankNodeRef<'_>, key: &str) -> Value {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let mut out = Map::new();
    let inverse = shapes
        .object_for_subject_predicate(p, &sh("path"))
        .and_then(|path| crate::rest::inverse_of(shapes, path));
    let title = match (names_of(shapes, p).into_iter().next(), &inverse) {
        (Some((_, name)), _) => name,
        // The direction of an inverse path, as Explore shows it (#1735).
        (None, Some(n)) => format!("← {}", shown_name(n.as_str())),
        // A key made from the path's IRI has a `_` for what its encoding holds.
        (None, None) => match shapes.object_for_subject_predicate(p, &sh("path")) {
            Some(TermRef::NamedNode(n)) if tripletrail::shapes::property_key(n.as_str()) == key => {
                shown_name(n.as_str())
            }
            _ => key.to_owned(),
        },
    };
    out.insert("title".into(), title.into());
    if let Some(TermRef::Literal(l)) = shapes.object_for_subject_predicate(p, &sh("description")) {
        out.insert("description".into(), l.value().into());
    }
    let xsd_type = common_datatype(&datatypes_of(shapes, p))
        .and_then(|n| n.as_str().strip_prefix(XSD).map(str::to_owned));
    let (kind, format) = match xsd_type.as_deref() {
        Some("boolean") => ("boolean", None),
        Some(
            "integer" | "int" | "long" | "short" | "byte" | "nonNegativeInteger"
            | "positiveInteger" | "negativeInteger" | "nonPositiveInteger" | "unsignedInt"
            | "unsignedLong" | "unsignedShort" | "unsignedByte",
        ) => ("integer", None),
        Some("decimal" | "double" | "float") => ("number", None),
        Some("dateTime" | "dateTimeStamp") => ("string", Some("date-time")),
        Some("date") => ("string", Some("date")),
        Some(_) => ("string", None),
        None => match shapes.object_for_subject_predicate(p, &sh("nodeKind")) {
            Some(TermRef::NamedNode(n)) if n.as_str() == format!("{SH}IRI") => {
                ("string", Some("uri"))
            }
            _ if inverse.is_some() => ("string", Some("uri")),
            _ => ("string", None),
        },
    };
    out.insert("type".into(), kind.into());
    let datatypes = datatypes_of(shapes, p);
    if mixed_dates(&datatypes) {
        // JSON Schema has no format for a month or a year.
        let mut forms: Vec<Value> = Vec::new();
        for d in &datatypes {
            let form = match d.as_str().strip_prefix(XSD) {
                Some("gYear") => json!({ "pattern": "^-?[0-9]{4,}(Z|[+-][0-9]{2}:[0-9]{2})?$" }),
                Some("gYearMonth") => {
                    json!({ "pattern": "^-?[0-9]{4,}-[0-9]{2}(Z|[+-][0-9]{2}:[0-9]{2})?$" })
                }
                Some("date") => json!({ "format": "date" }),
                _ => json!({ "format": "date-time" }),
            };
            if !forms.contains(&form) {
                forms.push(form);
            }
        }
        out.insert("anyOf".into(), forms.into());
    } else if let Some(format) = format {
        out.insert("format".into(), format.into());
    }
    // Its unit (#1262), as OGC API Features Part 5's `x-ogc-unit`: `rd:unit` as written, else
    // `qudt:hasUnit` as a symbol (`km/h`).
    let unit = match shapes.object_for_subject_predicate(
        p,
        &NamedNode::new_unchecked("https://rinf-describe.matdata.eu/ns#unit"),
    ) {
        Some(TermRef::Literal(l)) if !l.value().trim().is_empty() => {
            Some(l.value().trim().to_owned())
        }
        _ => match shapes.object_for_subject_predicate(
            p,
            &NamedNode::new_unchecked("http://qudt.org/schema/qudt/hasUnit"),
        ) {
            Some(TermRef::NamedNode(u)) => Some(unit_symbol(u.as_str())),
            _ => None,
        },
    };
    if let Some(unit) = unit {
        out.insert("x-ogc-unit".into(), unit.into());
    }
    Value::Object(out)
}

/// The header of an items answer that names a parameter which had no effect (#1792).
const IGNORED: &str = "TripleTrail-Ignored";

/// What the description of a collection without a time ends with (#1792).
const NO_TIME: &str = "No property is marked as the features' time (tts:time), so datetime \
                       keeps all of them.";

fn describe(collection: &Collection, base: &str, extent: Option<&Extent>) -> Value {
    let url = format!("{base}/collections/{}", collection.id);
    let mut out = json!({
        "id": collection.id,
        "title": collection.title,
        "itemType": "feature",
        "crs": OutCrs::ALL.map(OutCrs::iri),
        "links": [
            link(&url, "self", JSON, "This collection"),
            link(&html::with_format(&url, "html"), "alternate", html::LINK_TYPE, "This collection as HTML"),
            link(&format!("{url}/items"), "items", GEOJSON, "The features"),
            link(&format!("{url}/items?f=jsonfg"), "items", JSON_FG, "The features as JSON-FG"),
            link(&format!("{url}/queryables"), "http://www.opengis.net/def/rel/ogc/1.0/queryables", SCHEMA, "What the features can be filtered on"),
        ],
    });
    let own = collection.description.as_deref().map(str::trim_end);
    let description = match own {
        _ if collection.has_time() => collection.description.clone(),
        Some(own) if own.ends_with(['.', '!', '?']) => Some(format!("{own} {NO_TIME}")),
        Some(own) if !own.is_empty() => Some(format!("{own}. {NO_TIME}")),
        _ => Some(NO_TIME.to_owned()),
    };
    if let Some(description) = description {
        out["description"] = description.into();
    }
    if let Some(extent) = extent {
        // Part 2 lets it name only one of `crs`: left out for data in another system, or in
        // several, and as long as the geometries were not read (#1747).
        let stored = extent.crs.as_ref().map(Crs::iri);
        if let Some(crs) = OutCrs::ALL.iter().find(|c| Some(c.iri()) == stored) {
            out["storageCrs"] = crs.iri().into();
        }
        let mut value = Map::new();
        if let Some(bbox) = extent.bbox {
            value.insert("spatial".into(), json!({ "bbox": [bbox], "crs": CRS84 }));
        }
        if let Some((start, end)) = &extent.interval {
            let mut temporal = json!({
                "interval": [[start, end]],
                "trs": "http://www.opengis.net/def/uom/ISO-8601/0/Gregorian",
            });
            // Where the times that are known lie, for the map's sliders (#2257).
            if let Some((first, last)) = &extent.known
                && (start.is_none() || end.is_none())
            {
                temporal["tripletrail:known"] = json!([first, last]);
            }
            value.insert("temporal".into(), temporal);
        }
        if !value.is_empty() {
            out["extent"] = value.into();
        }
    }
    out
}

/// Where and when a collection's features are: the box around their geometries (in CRS84,
/// as items give them) and the span of their times (`tts:time`), RFC 3339, `None` for an open end.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Extent {
    bbox: Option<[f64; 4]>,
    interval: Option<(Option<String>, Option<String>)>,
    /// The earliest and the latest time any feature has, whether it is a start, an end or an
    /// instant.
    known: Option<(String, String)>,
    /// The coordinate system all the geometries are in, when it is one.
    crs: Option<Crs>,
}

/// The extents of a dataset's collections at one data version, filled in the background.
#[derive(Default)]
struct Extents {
    by_collection: Mutex<HashMap<String, Extent>>,
    done: AtomicBool,
    /// Set when a newer data version replaced this one: its fill stops at the next feature
    /// or collection, so a dataset has at most one fill that matters running.
    stale: AtomicBool,
    /// The last finished extents of an older data version, answered for the collections
    /// this fill has not reached, so a dataset under steady writes (each restarting the fill)
    /// keeps a box. Dropped once this fill is done.
    previous: Mutex<Option<Arc<Extents>>>,
}

impl Extents {
    fn map(&self) -> HashMap<String, Extent> {
        self.by_collection
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// The OGC API's caches of one dataset (#584), held by its [`crate::map_state::MapState`]
/// and dropped with it: what were process-wide statics keyed by dataset.
/// The profiles' IRIs and the grants' fingerprint of a profile's collections (#1367).
type ProfileKey = (Vec<String>, Option<u64>);

#[derive(Default)]
pub(crate) struct OgcCaches {
    /// The extents per set of grants (by their fingerprint, #203), with the data version
    /// they were made for.
    extents: Mutex<HashMap<Option<u64>, KeptExtents>>,
    /// The collections a set of grants sees, by reader and grants' fingerprint.
    visible: Mutex<HashMap<(Reader, u64), (DataVersion, Collections)>>,
    /// The collections per reader, with the data version they were made for.
    collections: Mutex<HashMap<Reader, (DataVersion, Collections)>>,
    /// The map's collections of a shapes profile (#1367), by the profiles' IRIs and the
    /// grants' fingerprint, with the data version they were made for: apart from the
    /// dataset's own, so that no profile's collections answer for another's.
    profiled: Mutex<HashMap<ProfileKey, (DataVersion, Collections)>>,
    /// The dataset's own collections narrowed to those of a profile that read the same
    /// (#1406), or `None` when one reads otherwise, by profiles and grants, for the data version
    /// the own collections were made for.
    shared: Mutex<HashMap<ProfileKey, (DataVersion, Option<Collections>)>>,
    /// The readers whose collections are being made again in the background.
    rebuilding: Mutex<HashSet<Reader>>,
    /// The readers whose collections were made while the dataset had no data (#2023).
    of_nothing: Mutex<HashSet<Reader>>,
    /// The number of features of each collection unfiltered, by collection and grants'
    /// fingerprint, with the data version it was counted at.
    counts: Mutex<HashMap<CountKey, (DataVersion, usize)>>,
    /// The collections without a feature, per set of grants, with the versions they were told
    /// for (#2198).
    empty: Mutex<HashMap<Option<u64>, KeptEmpty>>,
    /// The features of each collection unfiltered, in the order its items pages give them, by
    /// collection and grants' fingerprint, with the data version they were read at (#882): a
    /// page deep in a collection starts at its position rather than skipping to it.
    orders: Mutex<HashMap<CountKey, KeptOrder>>,
    /// The last properties of the map's `tts:Facet-Text` paths that the dataset's full-text
    /// index covers for the map's search (#820), as last set.
    text_facets: Mutex<Vec<NamedNode>>,
    /// The coordinate system each class keeps its geometries in (#1747).
    pub(crate) class_crss: crate::class_crs::ClassCrss,
}

/// Extents and the data version they were made for.
type KeptExtents = (DataVersion, Arc<Extents>);
/// The ids of the collections without a feature, once told.
type Empty = std::sync::OnceLock<Arc<HashSet<String>>>;
/// [`Empty`], the data version it is told for, and the one its collections were made for.
type KeptEmpty = ((DataVersion, Option<DataVersion>), Arc<Empty>);
/// A collection's features in items order, and the data version they were read at.
type KeptOrder = (DataVersion, Arc<Vec<Option<NamedNode>>>);
/// A collection's id and a set of grants' fingerprint.
type CountKey = (String, Option<u64>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
/// How long a request waits for extents being made before answering without them.
const EXTENT_WAIT: Duration = Duration::from_millis(250);
/// The longest a collection's extent may take (it reads every geometry of the class).
const EXTENT_TIMEOUT: Duration = Duration::from_secs(120);

/// The extents of `collections` that are known: the first request for a data version starts
/// making them on a thread, and waits a moment for it, so a small dataset has them at once
/// and a large one gets them on a later request. A collection whose extent fails or times
/// out has none. Until a fill is done, collections it has not reached keep the extents of the
/// last finished fill (of an older data version), which may be out of date for a while.
/// Without a data version (a store with no generation) there are none.
///
/// `version` is the data version `collections` were made for, which after a write may be an
/// older one than the store's (see [`collections_for`]): the extents follow the collections,
/// so a fill for the new version starts with the new collections, and a class a write added
/// gets its extent then.
fn extents(
    entry: &Entry,
    version: Option<DataVersion>,
    collections: &Collections,
    view: &View,
) -> HashMap<String, Extent> {
    let Some(version) = version else {
        return HashMap::new();
    };
    let key = view.fingerprint();
    let (extents, started) = {
        let mut cache = lock(&entry.map.ogc.extents);
        match cache.get(&key) {
            Some((made_for, extents)) if *made_for == version => (Arc::clone(extents), false),
            _ => {
                let extents = Arc::new(Extents::default());
                if let Some((_, old)) = cache.insert(key, (version, Arc::clone(&extents))) {
                    old.stale.store(true, Ordering::Release);
                    let previous = if !view.may_lag() {
                        None
                    } else if old.done.load(Ordering::Acquire) {
                        Some(old)
                    } else {
                        old.previous
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone()
                    };
                    *extents.previous.lock().unwrap_or_else(|e| e.into_inner()) = previous;
                }
                (extents, true)
            }
        }
    };
    if started {
        // Filled in the background for every request: not stopped with this one (#878).
        let view = view.detached();
        let engine = view.engine(&entry.engine);
        let collections = Arc::clone(collections);
        let filling = Arc::clone(&extents);
        std::thread::spawn(move || {
            for collection in collections.iter() {
                if filling.stale.load(Ordering::Acquire) {
                    return;
                }
                let Some(extent) = extent_of(&engine, collection, &filling.stale, &view) else {
                    return;
                };
                filling
                    .by_collection
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(collection.id.clone(), extent);
            }
            filling.done.store(true, Ordering::Release);
            *filling.previous.lock().unwrap_or_else(|e| e.into_inner()) = None;
        });
        let until = std::time::Instant::now() + EXTENT_WAIT;
        while !extents.done.load(Ordering::Acquire) && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let previous = extents
        .previous
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut known = previous.map(|p| p.map()).unwrap_or_default();
    known.extend(extents.map());
    known
}

/// How long the list of collections waits to be told which have no feature.
const EMPTY_WAIT: Duration = Duration::from_secs(1);

/// The ids of those of `collections` (made for the data version `made_for`) in which `view` has
/// no feature now (#2198). The first request for a data version starts looking on a thread and
/// waits a moment for it; until it is done there are none, so that all are listed. A collection
/// that takes too long to look into counts as one with features.
fn empty_collections(
    state: &State,
    entry: &Entry,
    made_for: Option<DataVersion>,
    collections: &Collections,
    view: &View,
) -> Arc<HashSet<String>> {
    let key = view.fingerprint();
    let version = data_version_for(state, entry, view).map(|now| (now, made_for));
    let found = Arc::new(Empty::new());
    // Oxigraph's store has no data version: looked into for each request.
    if let Some(version) = version {
        let mut cache = lock(&entry.map.ogc.empty);
        if let Some((told_for, kept)) = cache.get(&key)
            && *told_for == version
        {
            return kept.get().cloned().unwrap_or_default();
        }
        if cache.len() >= VISIBLE_KEPT {
            cache.clear();
        }
        cache.insert(key, (version, Arc::clone(&found)));
    }
    let view = view.detached();
    let engine = view.engine(&entry.engine);
    let (collections, filling) = (Arc::clone(collections), Arc::downgrade(&found));
    std::thread::spawn(move || {
        let mut empty = HashSet::new();
        for c in collections.iter() {
            // Nobody waits for it any more: a write came after it.
            if filling.strong_count() == 0 {
                return;
            }
            let query = format!(
                "ASK {{ {} {} }}",
                c.members("?f"),
                c.geometry.pattern("?f", "?w")
            );
            let (engine, _deadline) = crate::with_deadline(&engine, Some(EXTENT_TIMEOUT));
            if matches!(
                query_in(&engine, &query, &view),
                Ok(QueryResults::Boolean(false))
            ) {
                empty.insert(c.id.clone());
            }
        }
        if let Some(found) = filling.upgrade() {
            let _ = found.set(Arc::new(empty));
        }
    });
    let until = std::time::Instant::now() + EMPTY_WAIT;
    while found.get().is_none() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    found.get().cloned().unwrap_or_default()
}

/// The extent of one collection, read from the store, or `None` when `stale` was set while
/// reading it.
fn extent_of(
    engine: &tripletrail::Engine,
    collection: &Collection,
    stale: &AtomicBool,
    view: &View,
) -> Option<Extent> {
    let rows = |query: &str| -> Option<Vec<Option<Term>>> {
        let (engine, _deadline) = crate::with_deadline(engine, Some(EXTENT_TIMEOUT));
        let QueryResults::Solutions(mut rows) = query_in(&engine, query, view).ok()? else {
            return None;
        };
        let variables: Vec<_> = rows.variables().to_vec();
        let row = rows.next()?.ok()?;
        Some(variables.iter().map(|v| row.get(v).cloned()).collect())
    };
    let members = collection.members("?f");
    let (bbox, crs) = bbox_of(engine, collection, stale, view)?;
    let time = &collection.time;
    let (interval, known) = if time.is_empty() {
        (None, None)
    } else {
        // The earliest start (or instant) and the latest end (or instant); a feature with a
        // start and no end leaves the span's end open, one with an end and no start its start. Each value is cast in a BIND: an error in an
        // aggregate's input would void the whole aggregate.
        let dt = xsd::DATE_TIME.as_str();
        // RFC 3339 wants an offset: a value without one is UTC, as `datetime` reads it.
        let text = |row: Option<Vec<Option<Term>>>| match row?.into_iter().next()? {
            Some(Term::Literal(l)) => {
                let mut value = l.value().to_owned();
                if oxsdatatypes::DateTime::from_str(&value)
                    .is_ok_and(|d| d.timezone_offset().is_none())
                {
                    value.push('Z');
                }
                Some(value)
            }
            _ => None,
        };
        let bound = |aggregate: &str, paths: &[&Option<String>]| -> Option<String> {
            let branches: Vec<String> = paths
                .iter()
                .filter_map(|p| p.as_ref())
                .map(|p| format!("{{ ?f {p} ?v }}"))
                .collect();
            if branches.is_empty() {
                return None;
            }
            text(rows(&format!(
                "SELECT ({aggregate}(?t) AS ?x) WHERE {{ {members} {} \
                 BIND(<{dt}>(?v) AS ?t) FILTER(BOUND(?t)) }}",
                branches.join(" UNION ")
            )))
        };
        // Whether a feature has a value for `side` and none for `other`.
        let open = |side: &Option<String>, other: &Option<String>| match (side, other) {
            (Some(side), Some(other)) => {
                let (engine, _deadline) = crate::with_deadline(engine, Some(EXTENT_TIMEOUT));
                let query = format!(
                    "ASK {{ {members} ?f {side} ?s . FILTER NOT EXISTS {{ ?f {other} ?e }} }}"
                );
                // When it cannot tell, the span is left open.
                !matches!(
                    query_in(&engine, &query, view),
                    Ok(QueryResults::Boolean(false))
                )
            }
            (Some(_), None) => true,
            _ => false,
        };
        let first = bound("MIN", &[&time.instant, &time.start]);
        let last = bound("MAX", &[&time.instant, &time.end]);
        let (open_start, open_end) = (open(&time.end, &time.start), open(&time.start, &time.end));
        let known = if open_start || open_end {
            let all = [&time.instant, &time.start, &time.end];
            bound("MIN", &all).zip(bound("MAX", &all))
        } else {
            None
        };
        let interval = (first.is_some() || last.is_some())
            .then(|| (first.filter(|_| !open_start), last.filter(|_| !open_end)));
        (interval, known)
    };
    (!stale.load(Ordering::Acquire)).then_some(Extent {
        bbox,
        interval,
        known,
        crs,
    })
}

/// The box around a collection's geometries in CRS84 (GeoJSON is CRS84), so literals in
/// different CRSs add up: each geometry's box in longitude/latitude, read from the store
/// where it can be ([`crate::lon_lat::lon_lat_box`]); an empty geometry, one that does not
/// parse, or one in a CRS that cannot be converted is left out. Literals are parsed without
/// the geometry cache, so a fill over many features does not fill it. The
/// outer `None` is a fill stopped by `stale`; the inner one a box that cannot be told. With it,
/// the coordinate system the geometries are in, when it is one.
fn bbox_of(
    engine: &tripletrail::Engine,
    collection: &Collection,
    stale: &AtomicBool,
    view: &View,
) -> Option<(Option<[f64; 4]>, Option<Crs>)> {
    let (engine, _deadline) = crate::with_deadline(engine, Some(EXTENT_TIMEOUT));
    let query = format!(
        "SELECT ?w WHERE {{ {} {} }}",
        collection.members("?f"),
        collection.geometry.pattern("?f", "?w")
    );
    let Ok(QueryResults::Solutions(rows)) = query_in(&engine, &query, view) else {
        return Some((None, None));
    };
    let mut bbox: Option<[f64; 4]> = None;
    let mut seen = crate::class_crs::Seen::default();
    for row in rows {
        if stale.load(Ordering::Relaxed) {
            return None;
        }
        // A failed row (a timeout) leaves the box unknown rather than too small.
        let Ok(row) = row else {
            return Some((None, None));
        };
        let Some(term) = row.get("w") else { continue };
        seen.add(term);
        // A projected geometry's box holds its edges and is padded (about 10 cm): a `bbox`
        // of the extent is transformed back into that CRS to be compared (#525), and a feature
        // on the extent's edge must stay in it whatever the round trip rounds (#521; Lambert
        // 72's datum shift there and back moves a point by more than 1e-9 degrees).
        let Some([x1, y1, x2, y2]) = crate::lon_lat::lon_lat_box(&engine, term) else {
            continue;
        };
        bbox = Some(match bbox {
            None => [x1, y1, x2, y2],
            Some([a, b, c, d]) => [a.min(x1), b.min(y1), c.max(x2), d.max(y2)],
        });
    }
    Some((bbox, seen.one()))
}

/// The classes the OGC API serves as collections (that `view` sees), with their collection's
/// id: the layers of the Map page, which the Search page's Map view draws (#1378).
pub(crate) fn served(
    state: &State,
    entry: &Entry,
    view: &View,
) -> Result<Vec<(NamedNode, String)>, HttpError> {
    Ok(collections(state, entry, view)?
        .iter()
        .map(|c| (c.class.clone(), c.id.clone()))
        .collect())
}

/// The collections the `ogc-features` reader reads (that `view` sees, when given).
fn collections(
    state: &State,
    entry: &Entry,
    view: &View,
) -> Result<Arc<Vec<Collection>>, HttpError> {
    Ok(versioned(state, entry, view)?.0)
}

/// The collections the `ogc-features` reader reads (that `view` sees, when given), with the
/// data version they were made for.
fn versioned(
    state: &State,
    entry: &Entry,
    view: &View,
) -> Result<(Collections, Option<DataVersion>), HttpError> {
    seen_by(state, entry, Reader::OgcFeatures, view)
}

/// The collections of `reader` that `view` sees, with the data version they were made for: after
/// a write the ones before it for a while ([`collections_for`]), but for a caller who
/// [may not lag](View::may_lag) it, made for the data as that caller sees it now.
pub(crate) fn seen_by(
    state: &State,
    entry: &Entry,
    reader: Reader,
    view: &View,
) -> Result<(Collections, Option<DataVersion>), HttpError> {
    if !view.may_lag() {
        let version = data_version_for(state, entry, view);
        let seen = visible(state, entry, reader, &Arc::default(), version, view)?;
        return Ok((seen, version));
    }
    let (collections, version) = collections_for(state, entry, reader)?;
    let seen = visible(state, entry, reader, &collections, version, view)?;
    Ok((seen, version))
}

/// Sets of grants whose collections are kept, per dataset.
const VISIBLE_KEPT: usize = 64;

/// The collections a caller who may read only `view` graphs sees (#203): made from shapes
/// generated from those graphs only (with the dataset's own shapes over them), so their
/// properties, queryables and filters name nothing that is only in other graphs, and of
/// those the ones with a feature in the view (an own shape may name a class the view has no
/// instance of). `collections` without a view. Kept per set of grants for the data version
/// the collections were made for.
pub(crate) fn visible(
    state: &State,
    entry: &Entry,
    reader: Reader,
    collections: &Collections,
    version: Option<DataVersion>,
    view: &View,
) -> Result<Collections, HttpError> {
    let Some(fingerprint) = view.fingerprint() else {
        return Ok(Arc::clone(collections));
    };
    let key = (reader, fingerprint);
    if let Some(version) = version
        && let Some((made_for, seen)) = lock(&entry.map.ogc.visible).get(&key)
        && *made_for == version
    {
        return Ok(Arc::clone(seen));
    }
    let (seen, told) = readable(entry, view, make_collections(state, entry, reader, view)?);
    let seen: Collections = Arc::new(seen);
    // A collection whose test failed as the request was stopped is not left out for good
    // (#878).
    view.check()?;
    if told && let Some(version) = version {
        let mut cache = lock(&entry.map.ogc.visible);
        if cache.len() >= VISIBLE_KEPT {
            cache.clear();
        }
        cache.insert(key, (version, Arc::clone(&seen)));
    }
    Ok(seen)
}

/// The collections with features a limited caller (`view`) may read, and whether that could be
/// told of each. One of which it could not (its query ran out of time or memory) is left out, as
/// an error would tell the caller of a class it may have no instance of; such an answer is not to
/// be kept, or the collection would stay away until the next write (#2661).
fn readable(entry: &Entry, view: &View, collections: Vec<Collection>) -> (Vec<Collection>, bool) {
    let mut told = true;
    let mut kept: Vec<Collection> = collections
        .into_iter()
        .filter(|c| {
            // Each way on its own, in order: a feature with a geometry on the first is mostly
            // found at once, where all ways in one query may read a computed one for the whole
            // class.
            let mut unknown = false;
            for way in c.geometry.each("?f", "?w") {
                let query = format!("ASK {{ {} {way} }}", c.members("?f"));
                match view
                    .engine(&entry.engine)
                    .query_with_options(&query, view.options())
                {
                    Ok(QueryResults::Boolean(true)) => return true,
                    Ok(_) => {}
                    Err(_) => unknown = true,
                }
            }
            told &= !unknown;
            false
        })
        .collect();
    // Only the collections shown leave out what is theirs (#448).
    let shown: HashSet<NamedNode> = kept.iter().map(|c| c.class.clone()).collect();
    for c in &mut kept {
        c.excludes.retain(|d| shown.contains(d));
    }
    (kept, told)
}

/// What the collections of a dataset depend on: its store generation and a stamp of its own
/// shapes' version and installed pack ([`crate::shapes::shapes_stamp`]). `None` when the store has no generation (then nothing is cached).
pub(crate) fn data_version(state: &State, entry: &Entry) -> Option<DataVersion> {
    data_version_for(state, entry, &View::default())
}

/// As [`data_version`], of the data that reads under `view` see ([`View::generation`]): what is
/// made for a caller is kept for this one.
pub(crate) fn data_version_for(state: &State, entry: &Entry, view: &View) -> Option<DataVersion> {
    let generation = view.generation(entry)?;
    let shapes = crate::shapes::folder_of(state, entry)
        .and_then(|folder| crate::shapes::shapes_stamp(&folder));
    Some((generation, shapes))
}

type Collections = Arc<Vec<Collection>>;
/// Store generation and shapes version: see [`data_version`].
pub(crate) type DataVersion = (u64, Option<u64>);
impl OgcCaches {
    /// Drops the kept orders of the items pages (#882), under memory pressure: the next deep
    /// page reads its collection's order again.
    pub(crate) fn forget_orders(&self) {
        lock(&self.orders).clear();
    }

    /// The bytes the OGC API's and the map's collections, extents and counts of the dataset
    /// hold (#392); collections shared between the caches counted once.
    pub(crate) fn bytes(&self) -> usize {
        let mut seen: HashSet<*const Vec<Collection>> = HashSet::new();
        let mut bytes = 0;
        let mut add = |c: &Collections| {
            if seen.insert(Arc::as_ptr(c)) {
                bytes += c.iter().map(collection_bytes).sum::<usize>();
            }
        };
        lock(&self.collections).values().for_each(|(_, c)| add(c));
        lock(&self.visible).values().for_each(|(_, c)| add(c));
        // A count or an extent: its key, a collection's id and the numbers.
        const KEPT: usize = 96;
        bytes += lock(&self.counts)
            .keys()
            .map(|k| KEPT + k.0.capacity())
            .sum::<usize>();
        bytes += lock(&self.orders)
            .iter()
            .map(|(k, (_, order))| {
                KEPT + k.0.capacity()
                    + order
                        .iter()
                        .map(|f| {
                            size_of::<Option<NamedNode>>()
                                + f.as_ref().map_or(0, |f| f.as_str().len())
                        })
                        .sum::<usize>()
            })
            .sum::<usize>();
        for (_, extents) in lock(&self.extents).values() {
            bytes += lock(&extents.by_collection)
                .keys()
                .map(|k| KEPT + size_of::<Extent>() + k.capacity())
                .sum::<usize>();
        }
        bytes
    }
}

/// Roughly the heap bytes of a collection: its texts, property paths, facets and the JSON
/// Schemas of its properties.
fn collection_bytes(c: &Collection) -> usize {
    let text = |s: &String| s.capacity();
    size_of::<Collection>()
        + text(&c.id)
        + text(&c.title)
        + c.description.as_ref().map_or(0, text)
        + c.properties
            .iter()
            .map(|(k, p)| 2 * size_of::<String>() + k.capacity() + p.capacity())
            .sum::<usize>()
        + c.filters
            .iter()
            .map(|f| size_of::<String>() + f.capacity())
            .sum::<usize>()
        + c.facets
            .iter()
            .map(|f| size_of::<Facet>() + f.key.capacity() + f.title.capacity() + f.path.capacity())
            .sum::<usize>()
        + c.schemas
            .iter()
            .map(|(k, v)| {
                size_of::<(String, Value)>() + k.capacity() + crate::memory::json_bytes(v)
            })
            .sum::<usize>()
}

/// The collections `reader` reads, kept until the dataset or its shapes change. After a
/// write (a new store generation, the same shapes), the collections made before it are
/// answered while [`refresh_collections`] makes new ones in the background: making them
/// profiles the data, seconds on a large dataset, which every request after every write
/// would otherwise pay. A class that a write adds or removes shows up once they are made;
/// the lists of collections wait a moment for that ([`wait_for_change`]).
/// A change of the shapes makes them again at once. If a rebuild fails or panics, the next
/// request after it starts another and the kept collections keep answering meanwhile, so its
/// error is not shown to clients (a failure without kept collections is).
///
/// Those made while the dataset had no data at all do not answer after its first write (#2023):
/// a new dataset would have no layers on the first look at it.
///
/// Also gives the data version the collections were made for, which is older than the
/// store's while a rebuild runs: what is made from them (tiles, extents) is kept under that
/// version, never under the newer one, so nothing made from out-of-date collections outlives
/// the rebuild. `None` when the store has no generation (then nothing is kept).
pub(crate) fn collections_for(
    state: &State,
    entry: &Entry,
    reader: Reader,
) -> Result<(Collections, Option<DataVersion>), HttpError> {
    let version = data_version(state, entry);
    if let Some(version) = version
        && let Some((made_for, collections)) = kept_collections(entry, reader)
        && (made_for == version
            || (made_for.1 == version.1
                && rebuilding(entry, reader)
                && !lock(&entry.map.ogc.of_nothing).contains(&reader)))
    {
        return Ok((collections, Some(made_for)));
    }
    let empty = no_data(entry);
    let collections = Arc::new(make_collections(state, entry, reader, &View::default())?);
    if let Some(version) = version {
        keep_collections(entry, reader, version, &collections, empty);
    }
    Ok((collections, version))
}

/// The collections `reader` reads, made for the data as it is now: unlike [`collections_for`],
/// never the ones from before a write that are answered while new ones are made (#438). For
/// the map's warm-up, which keeps counts for the data version the collections were made for.
pub(crate) fn fresh_collections(
    state: &State,
    entry: &Entry,
    reader: Reader,
) -> Result<(Collections, Option<DataVersion>), HttpError> {
    let version = data_version(state, entry);
    if let Some(version) = version
        && let Some((made_for, collections)) = kept_collections(entry, reader)
        && made_for == version
    {
        return Ok((collections, Some(version)));
    }
    let empty = no_data(entry);
    let collections = Arc::new(make_collections(state, entry, reader, &View::default())?);
    if let Some(version) = version {
        keep_collections(entry, reader, version, &collections, empty);
    }
    Ok((collections, version))
}

/// The collections of `entry` kept for `reader`, whatever data version they were made for,
/// with that version: those the map shows until the warm-up after a write makes new ones.
pub(crate) fn kept_collections(
    entry: &Entry,
    reader: Reader,
) -> Option<(DataVersion, Collections)> {
    lock(&entry.map.ogc.collections)
        .get(&reader)
        .map(|(v, c)| (*v, Arc::clone(c)))
}

fn rebuilding(entry: &Entry, reader: Reader) -> bool {
    lock(&entry.map.ogc.rebuilding).contains(&reader)
}

/// Marks the collections of `reader` as being made again, or no longer, for the tests: the
/// kept ones then answer, as while a rebuild runs.
#[cfg(test)]
pub(crate) fn set_rebuilding(entry: &Entry, reader: Reader, on: bool) {
    if on {
        lock(&entry.map.ogc.rebuilding).insert(reader);
    } else {
        lock(&entry.map.ogc.rebuilding).remove(&reader);
    }
}

/// Whether the dataset has no data in any graph.
fn no_data(entry: &Entry) -> bool {
    let mut quads = entry
        .engine
        .store()
        .quads_for_pattern(None, None, None, None);
    quads.next().is_none()
}

/// Keeps `collections` made for `version`, unless newer ones (of a later store generation
/// with the same shapes) are kept already. `empty`: the dataset had no data when they were made.
fn keep_collections(
    entry: &Entry,
    reader: Reader,
    version: DataVersion,
    collections: &Collections,
    empty: bool,
) {
    let mut cache = lock(&entry.map.ogc.collections);
    if cache
        .get(&reader)
        .is_some_and(|(kept, _)| kept.1 == version.1 && kept.0 > version.0)
    {
        return;
    }
    cache.insert(reader, (version, Arc::clone(collections)));
    let mut of_nothing = lock(&entry.map.ogc.of_nothing);
    if empty {
        of_nothing.insert(reader);
    } else {
        of_nothing.remove(&reader);
    }
}

/// Starts making the collections of `reader` again on a thread when a write made the kept
/// ones out of date (same shapes, older store generation), one rebuild per dataset and
/// reader at a time; [`collections_for`] answers the kept ones meanwhile. Called before a
/// request under `/{ds}/ogc` or `/{ds}/tiles` is answered.
pub(crate) fn refresh_collections(state: &Arc<State>, entry: &Arc<Entry>, reader: Reader) {
    let Some(version) = data_version(state, entry) else {
        return;
    };
    let stale = kept_collections(entry, reader)
        .is_some_and(|(made_for, _)| made_for.1 == version.1 && made_for.0 < version.0)
        // The request makes those itself.
        && !lock(&entry.map.ogc.of_nothing).contains(&reader);
    if !stale || !lock(&entry.map.ogc.rebuilding).insert(reader) {
        return;
    }
    let (state, entry) = (Arc::clone(state), Arc::clone(entry));
    std::thread::spawn(move || {
        // Done, failed or panicked, the rebuild is over: a key left behind would answer the
        // old collections for ever.
        struct Over(Arc<Entry>, Reader);
        impl Drop for Over {
            fn drop(&mut self) {
                lock(&self.0.map.ogc.rebuilding).remove(&self.1);
            }
        }
        let _over = Over(Arc::clone(&entry), reader);
        // The version is read before the data: a write during the rebuild leaves it out of
        // date, and the next request starts another.
        let version = data_version(&state, &entry);
        let empty = no_data(&entry);
        if let Some(version) = version
            && let Ok(collections) = make_collections(&state, &entry, reader, &View::default())
        {
            keep_collections(&entry, reader, version, &Arc::new(collections), empty);
        }
    });
}

/// How long a request for the list of collections waits for the ones of a write just before it.
const COLLECTIONS_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Lets a request that a write just before it may change the answer of wait for the rebuild that
/// [`refresh_collections`] started (#2280), [`COLLECTIONS_WAIT`] at most: the lists of collections,
/// the map's style, and any request for a collection that the kept ones don't have. Tiles,
/// and the features of a known collection, are answered from the kept ones at once. `path` is what follows
/// `/{ds}/ogc` or `/{ds}/tiles` (`service`).
pub(crate) fn wait_for_change(entry: &Entry, reader: Reader, service: &str, path: &[&str]) {
    if !rebuilding(entry, reader) {
        return;
    }
    let named = match (service, path) {
        ("tiles", ["style.json"]) => None,
        ("tiles", _) => return,
        (_, ["collections", name, _, ..]) => Some(*name),
        _ => None,
    };
    if named.is_some_and(|name| {
        kept_collections(entry, reader).is_some_and(|(_, all)| all.iter().any(|c| c.id == name))
    }) {
        return;
    }
    wait_for_collections(entry, reader, std::time::Instant::now() + COLLECTIONS_WAIT);
}

/// Waits until the rebuild of the collections of `reader` that [`refresh_collections`] started
/// is over, or `until`, whichever comes first (#1466).
pub(crate) fn wait_for_collections(entry: &Entry, reader: Reader, until: std::time::Instant) {
    while rebuilding(entry, reader) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The collections `reader` reads: node shapes with a target class and a geometry way. With a
/// `view`, the shapes are generated from those graphs only (#203).
fn make_collections(
    state: &State,
    entry: &Entry,
    reader: Reader,
    view: &View,
) -> Result<Vec<Collection>, HttpError> {
    make_collections_in(state, entry, reader, view, &[])
}

/// The map's collections of the shapes of `profiles` that `view` may read (#1367), kept per
/// profiles and grants for the data version they were made for. Nothing made from them is
/// kept (the tiles route treats them as a preview's).
pub(crate) fn profile_collections(
    state: &State,
    entry: &Entry,
    profiles: &[NamedNode],
    view: &View,
) -> Result<Collections, HttpError> {
    let key = (
        profiles
            .iter()
            .map(|p| p.as_str().to_owned())
            .collect::<Vec<_>>(),
        view.fingerprint(),
    );
    let version = data_version_for(state, entry, view);
    if let Some(version) = version
        && let Some((made_for, kept)) = lock(&entry.map.ogc.profiled).get(&key)
        && *made_for == version
    {
        return Ok(Arc::clone(kept));
    }
    let made = make_collections_in(state, entry, Reader::Map, view, profiles)?;
    let (made, told) = if view.fingerprint().is_some() {
        readable(entry, view, made)
    } else {
        (made, true)
    };
    let made: Collections = Arc::new(made);
    view.check()?;
    if told && let Some(version) = version {
        let mut cache = lock(&entry.map.ogc.profiled);
        if cache.len() >= VISIBLE_KEPT {
            cache.clear();
        }
        cache.insert(key, (version, Arc::clone(&made)));
    }
    Ok(made)
}

/// The collections `view` sees of the dataset's own, narrowed to those of `profiles`, with the
/// data version they were made for, when each of the profile's collections reads the same as
/// the dataset's own with its id (#1406): the dataset's indexes and kept tiles then serve the
/// profile. `None` when one reads otherwise. Kept per profiles and grants.
pub(crate) fn shared_profile(
    state: &State,
    entry: &Entry,
    profiles: &[NamedNode],
    view: &View,
) -> Result<Option<(Collections, Option<DataVersion>)>, HttpError> {
    let (seen, made_for) = seen_by(state, entry, Reader::Map, view)?;
    let key = (
        profiles
            .iter()
            .map(|p| p.as_str().to_owned())
            .collect::<Vec<_>>(),
        view.fingerprint(),
    );
    if let Some(version) = made_for
        && let Some((kept_for, kept)) = lock(&entry.map.ogc.shared).get(&key)
        && *kept_for == version
    {
        return Ok(kept.clone().map(|c| (c, made_for)));
    }
    let narrowed = match shared_profile_ids(state, entry, profiles)? {
        Some(ids) => {
            let narrowed: Collections = Arc::new(
                seen.iter()
                    .filter(|c| ids.contains(&c.id))
                    .cloned()
                    .collect(),
            );
            Some(narrowed)
        }
        None => None,
    };
    if let Some(version) = made_for {
        let mut cache = lock(&entry.map.ogc.shared);
        if cache.len() >= VISIBLE_KEPT {
            cache.clear();
        }
        cache.insert(key, (version, narrowed.clone()));
    }
    Ok(narrowed.map(|c| (c, made_for)))
}

/// The ids of the map's collections of `profiles` when each reads the same as the dataset's
/// own collection with its id (#1406): the dataset's own collections, indexes and caches then
/// serve the profile, narrowed to these. `None` when one differs (its node shape lends or takes
/// something the profile leaves out), and the profile's collections are read on their own.
fn shared_profile_ids(
    state: &State,
    entry: &Entry,
    profiles: &[NamedNode],
) -> Result<Option<HashSet<String>>, HttpError> {
    let own = collections_for(state, entry, Reader::Map)?.0;
    let profiled = profile_collections(state, entry, profiles, &View::default())?;
    let mut ids = HashSet::new();
    for c in profiled.iter() {
        if !own.iter().any(|o| o.reads_same(c)) {
            return Ok(None);
        }
        ids.insert(c.id.clone());
    }
    Ok(Some(ids))
}

/// The collections `reader` reads of the shapes of `profiles` (none: every shape).
fn make_collections_in(
    state: &State,
    entry: &Entry,
    reader: Reader,
    view: &View,
    profiles: &[NamedNode],
) -> Result<Vec<Collection>, HttpError> {
    // Those of the whole dataset are kept for every request: the client of the one that makes
    // them does not stop them, as a query that failed for it could pass for an answer (a
    // geometry way read whole, [`Ways::narrowed`](crate::geometry_ways::Ways::narrowed)).
    // Those of a limited view stop, and are not kept then.
    let _outside = view.stop.is_none().then(|| crate::stop::enter(None));
    let shapes = crate::shapes::projected_in(state, entry, reader, view, profiles)?;
    let mut collections = collections_of(&shapes)?;
    if reader == Reader::Map && view.fingerprint().is_none() && profiles.is_empty() {
        index_text_facets(state, entry);
    }
    // The later geometry ways, for the instances the earlier ones leave without (#259).
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    file_most_specific(entry, view, &shapes, &mut collections, timeout)?;
    for c in &mut collections {
        if c.geometry.has_later_paths() {
            c.geometry = c.geometry.narrowed(entry, view, c.class.as_str(), timeout);
        }
    }
    Ok(collections)
}

/// Has the dataset's full-text index cover the last property of each `tts:Facet-Text` path of
/// the map's collections, besides `--text-properties` (#820), so that the map's `q` finds a
/// feature by those values too ([`text_facet_step`]), and the properties that the node shapes name
/// their records by (`tts:labelPath`, #2253). The index is made again on the next
/// search only when that list changes: a new shape set takes effect without a restart.
///
/// Only the facets of the shape set the dataset was given count (its pack and its own set,
/// [`crate::shapes::declared`]), not those of the shapes generated from the data: those come
/// from every graph, and which properties the index holds changes its scores, also for a
/// caller who may read only some graphs (the leak suite, #402).
pub(crate) fn index_text_facets(state: &State, entry: &Entry) {
    let declared = match crate::shapes::declared(state, entry, Reader::Map) {
        Ok(Some(shapes)) => collections_of(&shapes).unwrap_or_default(),
        Ok(None) | Err(_) => Vec::new(),
    };
    let mut wanted: Vec<NamedNode> = declared
        .iter()
        .flat_map(|c| c.facets.iter())
        .filter_map(text_facet_step)
        .map(|(_, last)| last)
        .collect();
    // The names of records by the shapes' label paths (#2253), of classes without a geometry too.
    if let Ok(Some(shapes)) = crate::shapes::declared(state, entry, Reader::Search) {
        let label = NamedNode::new_unchecked(format!("{}labelPath", tripletrail::shapes::TTS));
        wanted.extend(
            shapes
                .triples_for_predicate(&label)
                .filter_map(|t| match t.object {
                    TermRef::NamedNode(p) => Some(p.into_owned()),
                    _ => None,
                }),
        );
    }
    wanted.sort_unstable();
    wanted.dedup();
    let mut set = lock(&entry.map.ogc.text_facets);
    // What was set last, unless the engine's properties were set again since (as a new
    // engine for the dataset is): then it is set again.
    let indexed = entry.engine.text_properties();
    if *set == wanted && wanted.iter().all(|p| indexed.contains(p)) {
        return;
    }
    let mut all = state.options.text_properties_of(&entry.name);
    all.extend(wanted.iter().cloned());
    entry.engine.set_text_properties(&all);
    *set = wanted;
}

/// A `tts:Facet-Text` facet's path as the map's `q` searches it (#820): the path to the
/// node that holds the literal (`None` for the feature itself) and the property of the
/// literal, its last step. `None` for a facet that is no text facet, has a `tts:select`, or
/// whose path does not end in a plain property (an inverse, alternative or repeated step).
pub(crate) fn text_facet_step(facet: &Facet) -> Option<(Option<String>, NamedNode)> {
    if !facet.text || facet.select.is_some() {
        return None;
    }
    let path = facet.path.trim();
    // The last `/` outside an IRI and outside parentheses.
    let (mut depth, mut in_iri, mut cut) = (0usize, false, None);
    for (i, c) in path.char_indices() {
        match c {
            '<' if !in_iri => in_iri = true,
            '>' if in_iri => in_iri = false,
            '(' if !in_iri => depth += 1,
            ')' if !in_iri => depth = depth.saturating_sub(1),
            '/' if !in_iri && depth == 0 => cut = Some(i),
            _ => {}
        }
    }
    let (before, last) = match cut {
        Some(i) => (Some(path[..i].trim().to_owned()), path[i + 1..].trim()),
        None => (None, path),
    };
    let iri = last.strip_prefix('<')?.strip_suffix('>')?;
    if iri.contains(['<', '>']) || before.as_deref() == Some("") {
        return None;
    }
    Some((before, NamedNode::new(iri).ok()?))
}

/// The collections `reader` would show if `files` were the dataset's own shape set: a preview
/// of proposed shapes (#146), made afresh and not kept.
/// For a limited caller (`view`), the generated shapes come from the graphs it may read and
/// only collections with features it may read are kept, as `visible` does.
pub(crate) fn preview_collections(
    state: &State,
    entry: &Entry,
    reader: Reader,
    files: &[tripletrail::shapes::SetFile],
    view: &View,
) -> Result<Collections, HttpError> {
    let shapes = crate::shapes::projected_with(state, entry, reader, view, files)?;
    let mut collections = collections_of(&shapes)?;
    let timeout = crate::limits::Limits::of(state, &entry.name).timeout(None);
    file_most_specific(entry, view, &shapes, &mut collections, timeout)?;
    Ok(Arc::new(if view.fingerprint().is_some() {
        readable(entry, view, collections).0
    } else {
        collections
    }))
}

/// Classes whose superclasses are read at most, for the collections of one set with
/// `tts:mostSpecificOnly` (#448).
const MAX_HIERARCHY: usize = 10_000;
/// Classes one query for their superclasses names at most.
const HIERARCHY_BATCH: usize = 500;

/// The classes each collection of a set with `tts:mostSpecificOnly` leaves out (#448): those
/// of the other collections whose class is a proper subclass of its own, by `rdfs:subClassOf`
/// (transitively) in the data `view` sees and in the shapes. Mutual subclasses leave out
/// nothing; unrelated classes neither.
fn file_most_specific(
    entry: &Entry,
    view: &View,
    shapes: &Graph,
    collections: &mut [Collection],
    timeout: Option<Duration>,
) -> Result<(), HttpError> {
    if !collections.iter().any(|c| c.most_specific) {
        return Ok(());
    }
    let shown: Vec<NamedNode> = collections.iter().map(|c| c.class.clone()).collect();
    let mut excluded = more_specific(entry, view, shapes, &shown, timeout)?;
    for c in collections.iter_mut().filter(|c| c.most_specific) {
        c.excludes = excluded.remove(&c.class).unwrap_or_default();
    }
    Ok(())
}

/// Per class of `shown`, the other classes of `shown` that are proper subclasses of it (#448),
/// by `rdfs:subClassOf` (transitively) in the data `view` sees and in the shapes: the classes
/// whose instances a collection, REST dataset or search class of a set with
/// `tts:mostSpecificOnly` leaves out. Mutual subclasses leave out nothing; unrelated classes
/// neither. A class that leaves out nothing has no entry.
pub(crate) fn more_specific(
    entry: &Entry,
    view: &View,
    shapes: &Graph,
    shown: &[NamedNode],
    timeout: Option<Duration>,
) -> Result<HashMap<NamedNode, Vec<NamedNode>>, HttpError> {
    let mut shown = shown.to_vec();
    shown.sort();
    shown.dedup();
    // The direct superclasses of the shown classes and of theirs, a level at a time.
    let mut parents: HashMap<NamedNode, Vec<NamedNode>> = HashMap::new();
    let mut seen: HashSet<NamedNode> = HashSet::new();
    let mut frontier = shown.clone();
    let deadline = timeout.map(|t| std::time::Instant::now() + t);
    while !frontier.is_empty() && seen.len() < MAX_HIERARCHY {
        frontier.retain(|c| seen.insert(c.clone()));
        let mut next = Vec::new();
        let mut found = |child: &NamedNode, parent: NamedNode| {
            let up = parents.entry(child.clone()).or_default();
            if !up.contains(&parent) {
                if !seen.contains(&parent) {
                    next.push(parent.clone());
                }
                up.push(parent);
            }
        };
        for class in &frontier {
            for t in shapes.objects_for_subject_predicate(class, rdfs::SUB_CLASS_OF) {
                if let TermRef::NamedNode(p) = t {
                    found(class, p.into_owned());
                }
            }
        }
        for chunk in frontier.chunks(HIERARCHY_BATCH) {
            let values: Vec<String> = chunk.iter().map(ToString::to_string).collect();
            let left = deadline.map(|d| d.saturating_duration_since(std::time::Instant::now()));
            let query = format!(
                "SELECT DISTINCT ?c ?p WHERE {{ VALUES ?c {{ {} }} ?c <{}> ?p FILTER(isIRI(?p)) }}",
                values.join(" "),
                rdfs::SUB_CLASS_OF.as_str()
            );
            for row in run(entry, &query, left, view)? {
                if let (Some(Term::NamedNode(c)), Some(Term::NamedNode(p))) = (&row[0], &row[1]) {
                    found(c, p.clone());
                }
            }
        }
        next.sort();
        next.dedup();
        frontier = next;
    }
    let above = |class: &NamedNode| -> HashSet<NamedNode> {
        let mut out = HashSet::new();
        let mut todo: Vec<&NamedNode> = parents.get(class).into_iter().flatten().collect();
        while let Some(c) = todo.pop() {
            if out.insert(c.clone()) {
                todo.extend(parents.get(c).into_iter().flatten());
            }
        }
        out
    };
    let ancestors: HashMap<&NamedNode, HashSet<NamedNode>> =
        shown.iter().map(|c| (c, above(c))).collect();
    let mut out = HashMap::new();
    for c in &shown {
        let mine = &ancestors[c];
        let below: Vec<NamedNode> = shown
            .iter()
            .filter(|d| *d != c && ancestors[d].contains(c) && !mine.contains(*d))
            .cloned()
            .collect();
        if !below.is_empty() {
            out.insert(c.clone(), below);
        }
    }
    Ok(out)
}

/// The node shapes that target classes, once per class they target, and whether the shape
/// targets several (#1916): a shape of two classes is two collections, datasets and search
/// classes, not one of them. Shapes of one class come first, so a class that has one is not
/// taken over by a shape it shares; then in the shapes' IRI order.
pub(crate) fn targets_of(shapes: &Graph) -> Vec<(NamedOrBlankNode, NamedNode, bool)> {
    let target = NamedNode::new_unchecked(format!("{SH}targetClass"));
    let mut classes: HashMap<NamedOrBlankNode, Vec<NamedNode>> = HashMap::new();
    for t in shapes.triples_for_predicate(&target) {
        if let TermRef::NamedNode(class) = t.object {
            classes
                .entry(t.subject.into_owned())
                .or_default()
                .push(class.into_owned());
        }
    }
    let mut out: Vec<_> = classes
        .into_iter()
        .flat_map(|(node, classes)| {
            let shared = classes.len() > 1;
            classes
                .into_iter()
                .map(move |class| (node.clone(), class, shared))
        })
        .collect();
    out.sort_by_cached_key(|(node, class, shared)| {
        (*shared, node.to_string(), class.as_str().to_owned())
    });
    out
}

fn collections_of(shapes: &Graph) -> Result<Vec<Collection>, HttpError> {
    let shapes = &*joined::joined(shapes);
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    let tts = |local: &str| NamedNode::new_unchecked(format!("{TTS}{local}"));
    let text = |s: NamedOrBlankNodeRef<'_>, p: &NamedNode| -> Option<String> {
        match shapes.object_for_subject_predicate(s, p)? {
            TermRef::Literal(l) => Some(l.value().to_owned()),
            _ => None,
        }
    };
    let order = |s: NamedOrBlankNodeRef<'_>| -> i64 {
        match shapes.object_for_subject_predicate(s, &sh("order")) {
            Some(TermRef::Literal(l)) => l.value().parse().unwrap_or(i64::MAX),
            _ => i64::MAX,
        }
    };
    let mut out = Vec::new();
    let mut taken = std::collections::HashSet::new();
    // The classes whose validity the shapes declare (#302).
    let declared = tripletrail::validity::declarations(shapes);
    let mut listed = HashSet::new();
    for named in &crate::class_names::class_names(shapes) {
        let (node, class, shared) = (named.node.as_ref(), &named.class, named.shared);
        // A class that has a collection from a shape of its own keeps that one.
        if shared && listed.contains(class) {
            continue;
        }
        let Some(geometry) = crate::geometry_ways::Ways::of(shapes, node) else {
            continue;
        };
        let id = named.name.clone();
        if !taken.insert(id.clone())
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        {
            continue;
        }
        listed.insert(class.clone());
        let drawn = geometry.path().unwrap_or_default().to_owned();
        let first_step = drawn.split('/').next().unwrap_or_default().to_owned();
        let mut shapes_of: Vec<_> = shapes
            .objects_for_subject_predicate(node, &sh("property"))
            .filter_map(subject)
            .collect();
        // Ties by the shape's name for itself: a blank node's label changes from one load of
        // the shapes to the next, and with it the order of the facets the map lists (#257;
        // RINF's rolled-up facets, made as blank nodes). Named shapes still come first.
        let stable = |p: NamedOrBlankNodeRef<'_>| match p {
            NamedOrBlankNodeRef::NamedNode(_) => p.to_string(),
            NamedOrBlankNodeRef::BlankNode(_) => {
                let path = match shapes.object_for_subject_predicate(p, &sh("path")) {
                    Some(TermRef::NamedNode(n)) => n.as_str().to_owned(),
                    _ => String::new(),
                };
                format!(
                    "_:{}\u{0}{}\u{0}{path}\u{0}{p}",
                    text(p, &tts("key")).unwrap_or_default(),
                    text(p, &sh("name")).unwrap_or_default(),
                )
            }
        };
        shapes_of.sort_by_cached_key(|p| (order(*p), stable(*p)));
        let mut keys = std::collections::HashSet::new();
        let mut filters = Vec::new();
        let mut facets = Vec::new();
        let mut properties = Vec::new();
        let mut schemas = HashMap::new();
        let mut time = Time::default();
        for p in shapes_of {
            let Some(path_term) = shapes.object_for_subject_predicate(p, &sh("path")) else {
                continue;
            };
            let Some(path) = sparql_path(shapes, path_term) else {
                continue;
            };
            if path == drawn || path == first_step {
                continue;
            }
            time.mark(shapes, p, &path);
            let key = text(p, &tts("key")).unwrap_or_else(|| match path_term {
                TermRef::NamedNode(n) => local_name(n.as_str()).to_owned(),
                _ => path.clone(),
            });
            if keys.insert(key.clone()) {
                // A key that is also a parameter of the items stays a property only.
                let facet = shapes.object_for_subject_predicate(p, &tts("facet"));
                if !ITEMS_PARAMS.contains(&key.as_str())
                    && let Some(kind) = facet
                {
                    filters.push(key.clone());
                    let names = names_of(shapes, p);
                    facets.push(Facet {
                        title: names.first().map_or_else(
                            || tripletrail::shapes::decoded(&key),
                            |(_, name)| name.clone(),
                        ),
                        names,
                        key: key.clone(),
                        path: path.clone(),
                        range: kind == TermRef::from(tts("Facet-Range").as_ref()),
                        text: kind == TermRef::from(tts("Facet-Text").as_ref()),
                        datatype: common_datatype(&datatypes_of(shapes, p))
                            .map(|d| d.as_str().to_owned()),
                        mixed_dates: mixed_dates(&datatypes_of(shapes, p)),
                        unit: match shapes.object_for_subject_predicate(
                            p,
                            &NamedNode::new_unchecked("http://qudt.org/schema/qudt/hasUnit"),
                        ) {
                            Some(TermRef::NamedNode(u)) => Some(unit_symbol(u.as_str())),
                            _ => None,
                        },
                        classes: shapes
                            .object_for_subject_predicate(p, &tts("colorClasses"))
                            .and_then(|list| rdf_list(shapes, list))
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(subject)
                            .map(|c| {
                                (
                                    text(c, &tts("upTo")).and_then(|n| n.trim().parse().ok()),
                                    text(
                                        c,
                                        &NamedNode::new_unchecked(
                                            "http://www.w3.org/2000/01/rdf-schema#label",
                                        ),
                                    ),
                                )
                            })
                            .take(12)
                            .collect(),
                        color_by: text(p, &tts("colorBy")).and_then(|n| n.trim().parse().ok()),
                        select: text(p, &tts("select")),
                    });
                }
                // A computed facet is no property of the features.
                if text(p, &tts("select")).is_some() {
                    if let Some(at) = filters.iter().position(|k| *k == key) {
                        filters.remove(at);
                    }
                    continue;
                }
                schemas.insert(key.clone(), property_schema(shapes, p, &key));
                properties.push((key, path));
            }
        }
        if time.is_empty() {
            time = Time::of_class(shapes, class);
        }
        out.push(Collection {
            id_base: None,
            title: crate::rest::node_title(shapes, node)
                .filter(|_| !shared)
                .unwrap_or_else(|| id.clone()),
            description: text(node, &sh("description")),
            id,
            class: class.clone(),
            geometry,
            properties,
            filters,
            facets,
            schemas,
            min_zoom: text(node, &tts("minZoom")).and_then(|z| z.parse().ok()),
            merge_below: text(node, &tts("mergeBelow")).and_then(|z| z.trim().parse().ok()),
            draw_order: text(node, &tts("drawOrder")).and_then(|z| z.trim().parse().ok()),
            order: text(node, &sh("order")).and_then(|z| z.trim().parse().ok()),
            color: text(node, &tts("color")).filter(|c| {
                c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|d| d.is_ascii_hexdigit())
            }),
            instances: text(node, &tts("instances"))
                .filter(|_| !shared)
                .and_then(|n| n.parse().ok()),
            time,
            validity: declared.iter().any(|d| d.class == *class),
            views: Vec::new(),
            label_strip: None,
            most_specific: matches!(
                shapes.object_for_subject_predicate(node, &tts("mostSpecificOnly")),
                Some(TermRef::Literal(l)) if l.value() == "true" || l.value() == "1"
            ),
            excludes: Vec::new(),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    add_views(shapes, &mut out);
    let strip = label_strip(shapes);
    for c in &mut out {
        c.label_strip.clone_from(&strip);
    }
    Ok(out)
}

/// The `tts:labelStrip` patterns of `shapes`, as one (#260): those that are no regular
/// expression are left out (`shapes check` names them).
fn label_strip(shapes: &Graph) -> Option<regex::Regex> {
    let mut patterns: Vec<String> = shapes
        .triples_for_predicate(&NamedNode::new_unchecked(format!("{TTS}labelStrip")))
        .filter_map(|t| match t.object {
            TermRef::Literal(l) if spareval::compile_own_pattern(l.value()).is_ok() => {
                Some(format!("(?:{})", l.value()))
            }
            _ => None,
        })
        .collect();
    patterns.sort();
    patterns.dedup();
    if patterns.is_empty() {
        return None;
    }
    spareval::compile_own_pattern(&patterns.join("|")).ok()
}

/// `label` without what `strip` matches, trimmed; `label` itself when nothing would be left.
pub(crate) fn stripped(label: &str, strip: Option<&regex::Regex>) -> String {
    let Some(strip) = strip else {
        return label.to_owned();
    };
    let out = strip.replace_all(label, "");
    let out = out.trim();
    if out.is_empty() {
        label.to_owned()
    } else {
        out.to_owned()
    }
}

fn find(state: &State, entry: &Entry, id: &str, view: &View) -> Result<Collection, HttpError> {
    let mut collection = collections(state, entry, view)?
        .iter()
        .find(|c| c.id == id)
        .cloned()
        .ok_or_else(|| HttpError(404, format!("No collection {id}")))?;
    collection.id_base = id_base(state, entry);
    Ok(collection)
}

/// The base IRI the ids of `entry`'s features are relative to: its base IRI, when it has
/// exactly one (with several, a local part could name a feature under each).
pub(crate) fn id_base(state: &State, entry: &Entry) -> Option<String> {
    let mut bases = state
        .options
        .base_iris
        .iter()
        .filter(|(_, dataset)| *dataset == entry.name)
        .map(|(base, _)| base);
    match (bases.next(), bases.next()) {
        (Some(base), None) => Some(base.clone()),
        _ => None,
    }
}

/// The pattern that binds `f` (a variable, or an IRI) to the instances of `class` but those
/// of the classes in `excludes` (#448, #534): `f a <class> .` when it leaves out nothing, else
/// with a `MINUS` of those (a `FILTER NOT EXISTS` for an IRI, which shares no variable with a
/// `MINUS`). The one membership pattern of the map, the OGC API, the REST API, GraphQL and the
/// search builder.
pub(crate) fn members_of(f: &str, class: &NamedNode, excludes: &[NamedNode]) -> String {
    let class = class.as_str();
    if excludes.is_empty() {
        return format!("{f} a <{class}> .");
    }
    let values: Vec<String> = excludes.iter().map(ToString::to_string).collect();
    let others = format!(
        "{{ {f} a ?ttMoreSpecific VALUES ?ttMoreSpecific {{ {} }} }}",
        values.join(" ")
    );
    if f.starts_with('?') {
        format!("{f} a <{class}> . MINUS {others}")
    } else {
        format!("{f} a <{class}> . FILTER NOT EXISTS {others}")
    }
}

impl Collection {
    /// The pattern that binds `f` (a variable, or a feature's IRI) to the collection's
    /// features (#448): `f a <class> .`, and, for a collection that leaves out the instances
    /// of more specific collections, a `MINUS` of those (a `FILTER NOT EXISTS` for an IRI,
    /// which shares no variable with a `MINUS`). Every query of the map and the OGC API that
    /// reads the features of a collection starts from it.
    pub(crate) fn members(&self, f: &str) -> String {
        members_of(f, &self.class, &self.excludes)
    }

    /// A feature's id: its IRI's local part under the dataset's base IRI, or else the IRI.
    /// A local part that is an IRI itself stays the whole IRI, so an id reads back one way.
    /// `%`, `#` and `?` are percent-encoded in it (#1087): a client that puts the id in a URL
    /// as it is (QGIS appends it to the items' URL) would otherwise cut the IRI at its fragment
    /// or query.
    fn feature_id<'a>(&self, iri: &'a NamedNode) -> std::borrow::Cow<'a, str> {
        let id = self
            .id_base
            .as_deref()
            .and_then(|base| iri.as_str().strip_prefix(base))
            .filter(|local| !local.is_empty() && NamedNode::new(*local).is_err())
            .unwrap_or(iri.as_str());
        if id.contains(['%', '#', '?']) {
            id.replace('%', "%25")
                .replace('#', "%23")
                .replace('?', "%3F")
                .into()
        } else {
            id.into()
        }
    }

    /// The feature an id names (see [`Collection::feature_id`]). An `http:` or `https:` IRI
    /// that came in path segments unencoded, whose `//` the router read as one `/`, gets it
    /// back.
    fn feature_iri(&self, id: &str) -> Option<NamedNode> {
        let id = unescape_id(id);
        let id = ["http:/", "https:/"]
            .iter()
            .find(|p| id.starts_with(**p) && !id[p.len()..].starts_with('/'))
            .map_or_else(|| id.clone(), |p| format!("{p}/{}", &id[p.len()..]));
        NamedNode::new(&id).ok().or_else(|| {
            let base = self.id_base.as_deref()?;
            NamedNode::new(format!("{base}{id}")).ok()
        })
    }
}

/// A feature id with the `%25`, `%23` and `%3F` that [`Collection::feature_id`] writes decoded.
fn unescape_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    let mut rest = id;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let code = rest.get(at + 1..at + 3).map(str::to_ascii_uppercase);
        match code.as_deref() {
            Some("25") => out.push('%'),
            Some("23") => out.push('#'),
            Some("3F") => out.push('?'),
            _ => {
                out.push('%');
                rest = &rest[at + 1..];
                continue;
            }
        }
        rest = &rest[at + 3..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn subject(term: TermRef<'_>) -> Option<NamedOrBlankNodeRef<'_>> {
    match term {
        TermRef::NamedNode(n) => Some(n.into()),
        TermRef::BlankNode(b) => Some(b.into()),
        _ => None,
    }
}

pub(crate) fn local_name(iri: &str) -> &str {
    iri.trim_end_matches(['/', '#'])
        .rsplit(['#', '/', ':'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(iri)
}

pub(crate) use tripletrail::shapes::shown_name;

/// A SHACL path as a SPARQL property path; `None` for what SPARQL cannot say.
pub(crate) fn sparql_path(shapes: &Graph, path: TermRef<'_>) -> Option<String> {
    let sh = |local: &str| NamedNode::new_unchecked(format!("{SH}{local}"));
    match path {
        TermRef::NamedNode(n) => Some(format!("<{}>", n.as_str())),
        TermRef::BlankNode(b) => {
            let node: NamedOrBlankNodeRef<'_> = b.into();
            let one = |p: &str| shapes.object_for_subject_predicate(node, &sh(p));
            if let Some(inner) = one("inversePath") {
                return Some(format!("^({})", sparql_path(shapes, inner)?));
            }
            if let Some(list) = one("alternativePath") {
                let items = rdf_list(shapes, list)?;
                let parts: Option<Vec<String>> =
                    items.into_iter().map(|t| sparql_path(shapes, t)).collect();
                return Some(format!("({})", parts?.join("|")));
            }
            for (p, suffix) in [
                ("zeroOrMorePath", "*"),
                ("oneOrMorePath", "+"),
                ("zeroOrOnePath", "?"),
            ] {
                if let Some(inner) = one(p) {
                    return Some(format!("({}){suffix}", sparql_path(shapes, inner)?));
                }
            }
            let items = rdf_list(shapes, path)?;
            let parts: Option<Vec<String>> =
                items.into_iter().map(|t| sparql_path(shapes, t)).collect();
            let parts = parts?;
            (!parts.is_empty()).then(|| parts.join("/"))
        }
        _ => None,
    }
}

pub(crate) fn rdf_list<'a>(shapes: &'a Graph, head: TermRef<'a>) -> Option<Vec<TermRef<'a>>> {
    let mut out = Vec::new();
    let mut cell = head;
    while cell != TermRef::from(rdf::NIL) {
        let node = subject(cell)?;
        out.push(shapes.object_for_subject_predicate(node, rdf::FIRST)?);
        cell = shapes.object_for_subject_predicate(node, rdf::REST)?;
        if out.len() > 100 {
            return None;
        }
    }
    Some(out)
}

/// `bbox` in CRS84 (four or six numbers) as a WKT polygon, as `bbox` of `…/items` reads it.
pub(crate) fn crs84_bbox(value: &str) -> Result<String, HttpError> {
    bbox(value, OutCrs::Crs84)
}

/// `bbox`: four numbers (or six, the heights ignored) in `crs` (lower corner, upper corner,
/// in its axis order), as a CRS84 WKT polygon; one that crosses the antimeridian
/// (`minx > maxx`) as two.
fn bbox(value: &str, crs: OutCrs) -> Result<String, HttpError> {
    let numbers: Result<Vec<f64>, _> = value.split(',').map(|n| n.trim().parse::<f64>()).collect();
    let bad = || HttpError::bad_request(format!("Invalid bbox {value}: minx,miny,maxx,maxy"));
    let numbers = numbers.map_err(|_| bad())?;
    let (a1, b1, a2, b2) = match numbers.as_slice() {
        [a, b, c, d] => (*a, *b, *c, *d),
        [a, b, _, c, d, _] => (*a, *b, *c, *d),
        _ => return Err(bad()),
    };
    if numbers.iter().any(|n| !n.is_finite()) {
        return Err(bad());
    }
    let (x1, y1) = crs.unproject(a1, b1);
    let (x2, y2) = crs.unproject(a2, b2);
    if y1 > y2 || (crs == OutCrs::WebMercator && x1 > x2) {
        return Err(bad());
    }
    let ring =
        |x1: f64, x2: f64| format!("(({x1} {y1}, {x2} {y1}, {x2} {y2}, {x1} {y2}, {x1} {y1}))");
    Ok(if x1 <= x2 {
        format!("POLYGON{}", ring(x1, x2))
    } else {
        format!("MULTIPOLYGON({}, {})", ring(x1, 180.0), ring(-180.0, x2))
    })
}

pub(crate) fn number(
    params: &Params,
    name: &str,
    default: usize,
    min: usize,
) -> Result<usize, HttpError> {
    match params.get(name) {
        None => Ok(default),
        Some(v) => match v.parse::<usize>() {
            Ok(n) if n >= min => Ok(n),
            _ => Err(HttpError::bad_request(format!(
                "{name} must be a whole number from {min}"
            ))),
        },
    }
}

/// `query` on `engine`, on the `view` graphs only when given (#203).
fn query_in(
    engine: &tripletrail::Engine,
    query: &str,
    view: &View,
) -> Result<QueryResults<'static>, tripletrail::Error> {
    engine.query_with_options(query, view.options())
}

/// The forms of the values on `path` of the features `features` binds to `?f` (see
/// [`cql2::Form`]), or `None` when they come in more than a few forms.
fn value_forms(
    entry: &Entry,
    features: &str,
    path: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Vec<cql2::Form>>, HttpError> {
    const MAX_FORMS: usize = 32;
    let query = format!(
        "SELECT DISTINCT ?d ?l ?k WHERE {{ {features} ?f {path} ?v . \
         BIND(IF(isIRI(?v), 1, IF(isBLANK(?v), 2, 0)) AS ?k) \
         BIND(DATATYPE(?v) AS ?d) BIND(LANG(?v) AS ?l) }} LIMIT {}",
        MAX_FORMS + 1
    );
    let rows = run(entry, &query, timeout, view)?;
    if rows.len() > MAX_FORMS {
        return Ok(None);
    }
    let rdf = |local: &str| format!("http://www.w3.org/1999/02/22-rdf-syntax-ns#{local}");
    let xsd_string = "http://www.w3.org/2001/XMLSchema#string";
    let text = |t: &Option<Term>| match t {
        Some(Term::NamedNode(n)) => n.as_str().to_owned(),
        Some(Term::Literal(l)) => l.value().to_owned(),
        _ => String::new(),
    };
    Ok(Some(
        rows.iter()
            .map(|row| match text(&row[2]).as_str() {
                "1" => cql2::Form::Iri,
                "2" => cql2::Form::Blank,
                _ => {
                    let datatype = text(&row[0]);
                    if datatype == xsd_string {
                        cql2::Form::Str
                    } else if datatype == rdf("langString") {
                        cql2::Form::Lang(text(&row[1]))
                    } else {
                        cql2::Form::Other
                    }
                }
            })
            .collect(),
    ))
}

/// The queries of map, tile, facet and OGC API requests that run at once in the whole server,
/// at most one per core the process sees (#1544). Such a query can hold memory its limit does
/// not count (the box and path tests of a filter the facet index cannot answer): eight at once
/// with `query-memory=64MB` took 1.9 GB on RINF, and a map panned with a filter ran over a
/// hundred at once.
static REQUEST_QUERIES: LazyLock<QueryTurns> = LazyLock::new(|| {
    QueryTurns::new(std::thread::available_parallelism().map_or(4, |n| n.get().max(2)))
});

/// The answer (503, with `Retry-After`) of a request whose query found no turn in time.
pub(crate) const QUERIES_BUSY: &str = "The server's map queries are all busy: ask again shortly";

thread_local! {
    /// The turns this thread holds: a query started while the thread holds one (in a row
    /// callback, say) runs on it, rather than wait for a second that may never come.
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Turns for the queries of requests ([`REQUEST_QUERIES`]).
pub(crate) struct QueryTurns {
    running: Mutex<usize>,
    freed: std::sync::Condvar,
    most: usize,
}

/// A query's turn, given back when dropped: `Some` for a turn of the pool, `None` for one
/// that needed none (no request's, or the thread's own again). `held` when counted in
/// [`HELD`].
pub(crate) struct Turn<'a> {
    of: Option<&'a QueryTurns>,
    held: bool,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if self.held {
            HELD.with(|h| h.set(h.get() - 1));
        }
        if let Some(turns) = self.of {
            *turns.running.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
            turns.freed.notify_one();
        }
    }
}

impl QueryTurns {
    pub(crate) fn new(most: usize) -> Self {
        Self {
            running: Mutex::new(0),
            freed: std::sync::Condvar::new(),
            most,
        }
    }

    /// Waits for a turn for a query of the request `view` reads for, at most `timeout`: 503
    /// when the request stops first (its client left, or `--map-timeout` passed) or the time
    /// runs out. Other work (`view.turns` is false) runs at once: other requests' queries, and
    /// what is kept for every request (a warm-up, a facet index build), one build at a time.
    pub(crate) fn take(
        &self,
        view: &View,
        timeout: Option<Duration>,
    ) -> Result<Turn<'_>, HttpError> {
        if !view.turns {
            return Ok(Turn {
                of: None,
                held: false,
            });
        }
        // A query inside another of this thread's: on the turn the thread holds.
        if HELD.with(|h| h.get()) > 0 {
            HELD.with(|h| h.set(h.get() + 1));
            return Ok(Turn {
                of: None,
                held: true,
            });
        }
        let until = timeout.map(|t| std::time::Instant::now() + t);
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        while *running >= self.most {
            view.check()?;
            let left = until.map(|u| u.saturating_duration_since(std::time::Instant::now()));
            if left.is_some_and(|l| l.is_zero()) {
                return Err(HttpError(503, QUERIES_BUSY.to_owned()));
            }
            // A short step, so that a request that stops is seen.
            let step = left.map_or(Duration::from_millis(200), |l| {
                l.min(Duration::from_millis(200))
            });
            running = self
                .freed
                .wait_timeout(running, step)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *running += 1;
        HELD.with(|h| h.set(h.get() + 1));
        Ok(Turn {
            of: Some(self),
            held: true,
        })
    }

    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        *self.running.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) fn run(
    entry: &Entry,
    query: &str,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Vec<Vec<Option<Term>>>, HttpError> {
    // A request that was stopped runs no more queries, and what its queries failed with is
    // its end (#878).
    view.check()?;
    let _turn = REQUEST_QUERIES.take(view, timeout)?;
    entry
        .stats
        .own_queries
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (engine, _deadline) = crate::with_deadline(&view.engine(&entry.engine), timeout);
    rows_of(&engine, query, view).map_err(|e| view.stopped_or(e))
}

/// The rows of `query`, as [`run`] gives them, one at a time to `each` rather than all kept:
/// for a query of millions of rows, such as a facet's values of every feature (#483).
pub(crate) fn each_row(
    entry: &Entry,
    query: &str,
    timeout: Option<Duration>,
    view: &View,
    mut each: impl FnMut(&[Option<Term>]),
) -> Result<(), HttpError> {
    try_each_row(entry, query, timeout, view, |row| {
        each(row);
        Ok(())
    })
}

/// Like [`each_row`], but `each` can stop the query with an error, which is the answer: a
/// tile build past its memory budget stops reading rows at once (#633).
pub(crate) fn try_each_row(
    entry: &Entry,
    query: &str,
    timeout: Option<Duration>,
    view: &View,
    each: impl FnMut(&[Option<Term>]) -> Result<(), HttpError>,
) -> Result<(), HttpError> {
    // As [`run`] (#878, #1544).
    view.check()?;
    let _turn = REQUEST_QUERIES.take(view, timeout)?;
    view.query_step(query, || read_each_row(entry, query, timeout, view, each))
        .map_err(|e| view.stopped_or(e))
}

fn read_each_row(
    entry: &Entry,
    query: &str,
    timeout: Option<Duration>,
    view: &View,
    mut each: impl FnMut(&[Option<Term>]) -> Result<(), HttpError>,
) -> Result<(), HttpError> {
    entry
        .stats
        .own_queries
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let (engine, _deadline) = crate::with_deadline(&view.engine(&entry.engine), timeout);
    let QueryResults::Solutions(rows) = query_in(&engine, query, view)? else {
        return Err(HttpError(500, "Expected solutions".to_owned()));
    };
    let variables: Vec<_> = rows.variables().to_vec();
    let mut row = Vec::with_capacity(variables.len());
    for solution in rows {
        let solution = solution.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
        row.clear();
        row.extend(variables.iter().map(|v| solution.get(v).cloned()));
        each(&row)?;
    }
    Ok(())
}

/// The rows `query` gives on `engine` (as [`run`]).
pub(crate) fn rows_of(
    engine: &tripletrail::Engine,
    query: &str,
    view: &View,
) -> Result<Vec<Vec<Option<Term>>>, HttpError> {
    // A step of the request, for the slow query log (#885).
    view.query_step(query, || {
        let QueryResults::Solutions(rows) = query_in(engine, query, view)? else {
            return Err(HttpError(500, "Expected solutions".to_owned()));
        };
        let variables: Vec<_> = rows.variables().to_vec();
        let mut out = Vec::new();
        for row in rows {
            let row = row.map_err(|e| HttpError::from(tripletrail::Error::from(e)))?;
            out.push(variables.iter().map(|v| row.get(v).cloned()).collect());
        }
        Ok(out)
    })
}

/// The most IRI values of a property whose labels a filter looks through (#368).
const MAX_LABELLED: usize = 10_000;

/// The IRI values of `path` on `collection`'s features shown as `label` (the label in the
/// reader's language, without what `tts:labelStrip` matches, as the items show them, #356).
/// None when the property has more than [`MAX_LABELLED`] IRI values: then only the value
/// itself filters.
#[allow(clippy::too_many_arguments)]
fn labelled(
    entry: &Entry,
    collection: &Collection,
    path: &str,
    label: &str,
    lang: &str,
    timeout: Option<Duration>,
    view: &View,
    version: Option<DataVersion>,
) -> Result<Vec<String>, HttpError> {
    // An IRI given as the value finds itself; no label is read for it.
    if NamedNode::new(label).is_ok() {
        return Ok(Vec::new());
    }
    let query = format!(
        "SELECT DISTINCT ?v WHERE {{ {} ?f {path} ?v . FILTER(isIRI(?v)) }} LIMIT {}",
        collection.members("?f"),
        MAX_LABELLED + 1
    );
    let iris: Vec<String> = run(entry, &query, timeout, view)?
        .into_iter()
        .filter_map(|row| match row.into_iter().next().flatten() {
            Some(Term::NamedNode(n)) => Some(n.into_string()),
            _ => None,
        })
        .collect();
    if iris.is_empty() || iris.len() > MAX_LABELLED {
        return Ok(Vec::new());
    }
    let labels = crate::tiles::labels_of(
        entry,
        iris,
        lang,
        collection.label_strip.as_ref(),
        timeout,
        view,
        version,
    )?;
    let mut found: Vec<String> = labels
        .into_iter()
        .filter(|(_, l)| l == label)
        .map(|(iri, _)| iri)
        .collect();
    found.sort_unstable();
    Ok(found)
}

/// `…/items`: a page of features, in the store's order.
#[allow(clippy::too_many_arguments)]
/// The filters of the layer an `area=layer:{id}` names, which the items take besides their
/// own: `{id}.{key}`, `.min`, `.max` and `.text` of its facets.
fn layer_params(layers: &[Collection], params: &Params) -> Vec<String> {
    let Some(id) = params
        .get("area")
        .and_then(|a| a.trim().strip_prefix(crate::area::LAYER))
    else {
        return Vec::new();
    };
    let Some(layer) = layers.iter().find(|c| c.id == id.trim()) else {
        return Vec::new();
    };
    layer
        .facets
        .iter()
        .flat_map(|f| {
            let key = format!("{}.{}", layer.id, f.key);
            [
                format!("{key}.min"),
                format!("{key}.max"),
                format!("{key}.text"),
                key,
            ]
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn items(
    entry: &Entry,
    collection: &Collection,
    layers: &[Collection],
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    fg: bool,
    view: &View,
    version: Option<DataVersion>,
    lang: &str,
) -> Result<Reply, HttpError> {
    let limit = number(params, "limit", DEFAULT_LIMIT, 1)?.min(MAX_LIMIT);
    let chosen = Chosen::of(params, collection)?;
    let offset = number(params, "offset", 0, 0)?;
    let bbox_crs = OutCrs::of(params, "bbox-crs")?;
    let crs = OutCrs::of(params, "crs")?;
    let window = match params.get("bbox") {
        Some(b) => Some(bbox(b, bbox_crs)?),
        // A CQL2 spatial filter on a literal geometry reads its features near it from the
        // spatial index, as a box does, and tests the relation on those (#881).
        None => params.get("filter").and_then(|cql| {
            let lang = cql2::Lang::of(params.get("filter-lang")).ok()?;
            let crs = OutCrs::of(params, "filter-crs").ok()?;
            cql2::window(cql, lang, crs)
        }),
    };
    // The window beside each way to the geometry, so each uses the spatial index (as the
    // tiles do): a count of the tracks in a box around Brussels took 6.6 s with it after
    // them all, 32 ms beside each (#317).
    let inside = window
        .as_ref()
        .map(|w| format!("FILTER(<{GEOF}sfIntersects>(?w, \"{w}\"^^<{WKT}>))"))
        .unwrap_or_default();
    let mut filter = String::new();
    // Property filters: a value of the property, compared as text, or as a number (#1751).
    for (i, (name, value)) in params.0.iter().enumerate() {
        if !collection.filters.contains(name) {
            continue;
        }
        let Some((_, path)) = collection.properties.iter().find(|(k, _)| k == name) else {
            continue;
        };
        let same = crate::numbers::one_of(&format!("?q{i}"), &[value.as_str()]);
        // An IRI value is shown as its label (#356): that label finds it too (#368).
        let named: Vec<String> =
            labelled(entry, collection, path, value, lang, timeout, view, version)?
                .iter()
                .map(|iri| format!("<{iri}>"))
                .collect();
        let named = if named.is_empty() {
            String::new()
        } else {
            format!(" || ?q{i} IN ({})", named.join(", "))
        };
        filter.push_str(&format!(" ?f {path} ?q{i} . FILTER({same}{named})"));
    }
    if let Some(datetime) = params.get("datetime") {
        filter.push_str(&collection.time_or_none(datetime)?);
    }
    if let Some(area) = crate::area::area_filter(
        entry, view, collection, layers, None, params, false, timeout,
    )? {
        filter.push_str(&area.sparql);
    }
    if let Some(cql) = params.get("filter") {
        let lang = cql2::Lang::of(params.get("filter-lang"))?;
        let crs = OutCrs::of(params, "filter-crs")?;
        let features = collection.members("?f");
        let mut forms = |path: &str| value_forms(entry, &features, path, timeout, view);
        let mut scope = cql2::Scope {
            features: features.clone(),
            forms: &mut forms,
            may_be_years: &|key| collection.may_be_years(key),
        };
        filter.push_str(&cql2::to_sparql(
            cql,
            lang,
            crs,
            &collection.properties,
            &mut scope,
        )?);
    } else if params.get("filter-lang").is_some() || params.get("filter-crs").is_some() {
        return Err(HttpError::bad_request(
            "filter-lang and filter-crs need a filter",
        ));
    }
    let filtered = !filter.is_empty() || window.is_some();
    let started = std::time::Instant::now();
    // A page of distinct features: one may have several values on the geometry path.
    let pattern = format!(
        "{} {} {filter}",
        collection.members("?f"),
        match &window {
            Some(w) => collection.geometry.near(entry, view, "?f", w),
            None => collection.geometry.clone(),
        }
        .filtered("?f", "?w", &inside),
    );
    // A box or a filter reads the features from the spatial index and from several ways at
    // once, in no fixed order, so pages by `offset` repeated some features and left others
    // out (#592): those pages are in the order of the features' IRIs. Without either, the
    // members come in the store's order, the same from page to page, and need no sort.
    let query = format!(
        "SELECT DISTINCT ?f WHERE {{ {pattern} }} {}LIMIT {} OFFSET {offset}",
        if filtered { "ORDER BY ?f " } else { "" },
        limit + 1,
    );
    // Unfiltered, a page deep in the collection is a slice of its features' order, read once
    // per data version (#882): `OFFSET` skipped the features before it one by one, 1.6 s at
    // 250,000 on RINF's running tracks.
    let kept = if filtered {
        None
    } else {
        item_order(
            entry,
            collection,
            &pattern,
            offset >= DEEP_OFFSET,
            version,
            timeout,
            view,
        )?
    };
    let all = kept.as_ref().map(|all| all.len());
    let (more, order) = match kept {
        Some(all) => (
            all.len() > offset + limit,
            all.iter()
                .skip(offset)
                .take(limit)
                .flatten()
                .cloned()
                .collect(),
        ),
        None => {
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
            (more, order)
        }
    };
    // The last page tells the number itself; otherwise it is counted beside the page's
    // geometries and properties (#317), and a filtered count is waited for only until
    // [`COUNT_WAIT`] after the page began, or the page's own end if later.
    let known =
        all.or_else(|| (!more && (offset == 0 || !order.is_empty())).then(|| offset + order.len()));
    // Stopped with the request too (#878).
    let stop = view
        .stop
        .as_ref()
        .map_or_else(CancellationToken::new, |s| s.token().child());
    let (send, receive) = std::sync::mpsc::channel();
    // The request's query memory, shared by the count and the page (#771).
    let view = &view.share(if known.is_none() { 2 } else { 1 });
    std::thread::scope(|scope| {
        if known.is_none() {
            let (pattern, collection, stop) = (&pattern, &*collection, stop.clone());
            scope.spawn(move || {
                let n = number_matched(
                    entry,
                    collection,
                    pattern,
                    filtered.then_some(stop),
                    version,
                    timeout,
                    view,
                );
                let _ = send.send(n);
            });
        } else {
            drop(send);
        }
        let page = page_of(
            entry,
            collection,
            params,
            base,
            timeout,
            fg,
            view,
            &order,
            (more, limit, offset),
            crs,
            (&chosen, lang, version),
        );
        let matched = match known {
            Some(n) => Some(n),
            None if filtered => {
                let wait = COUNT_WAIT.saturating_sub(started.elapsed());
                let n = receive.recv_timeout(wait).ok().flatten();
                if n.is_none() {
                    stop.cancel();
                }
                n
            }
            None => receive.recv().ok().flatten(),
        };
        page.map(|(kind, mut body)| {
            if let Some(n) = matched {
                body["numberMatched"] = json!(n);
            }
            with_crs(json(kind, &body), crs.iri())
        })
    })
}

/// The JSON of a page of items: the features of `order`, `more` when a next page follows.
#[allow(clippy::too_many_arguments)]
fn page_of(
    entry: &Entry,
    collection: &Collection,
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    fg: bool,
    view: &View,
    order: &[NamedNode],
    (more, limit, offset): (bool, usize, usize),
    crs: OutCrs,
    labels: (&Chosen, &str, Option<DataVersion>),
) -> Result<(&'static str, Value), HttpError> {
    let order = order.to_vec();
    let mut geometries = geometries(
        entry,
        collection,
        &order,
        all_geometries(params)?,
        timeout,
        view,
    )?;
    let mut wgs84 = (fg && crs != OutCrs::Crs84).then(|| geometries.clone());
    geometries.values_mut().for_each(|g| reproject(g, crs));
    let mut features = features(
        entry,
        collection,
        &order,
        &mut geometries,
        base,
        timeout,
        view,
        labels,
    )?;
    if fg {
        json_fg(
            entry,
            collection,
            &order,
            &mut features,
            wgs84.as_mut(),
            timeout,
            view,
        )?;
    }
    let url = format!("{base}/collections/{}/items", collection.id);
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
    let kind = if fg { JSON_FG } else { GEOJSON };
    let mut links = vec![
        link(&page(offset), "self", kind, "This page"),
        link(
            &html::with_format(&page(offset), "html"),
            "alternate",
            html::LINK_TYPE,
            "This page as HTML",
        ),
        link(
            &format!("{base}/collections/{}", collection.id),
            "collection",
            JSON,
            "The collection",
        ),
    ];
    if more {
        links.push(link(&page(offset + limit), "next", kind, "The next page"));
    }
    if offset > 0 {
        links.push(link(
            &page(offset.saturating_sub(limit)),
            "prev",
            kind,
            "The previous page",
        ));
    }
    let mut body = json!({
        "type": "FeatureCollection",
        "numberReturned": features.len(),
        "timeStamp": timestamp(),
        "links": links,
        "features": features,
    });
    if fg {
        body["conformsTo"] = json!([JSON_FG_CORE]);
        body["featureType"] = json!(collection.id);
        if crs != OutCrs::Crs84 {
            body["coordRefSys"] = json!(crs.iri());
        }
    }
    Ok((kind, body))
}

/// How long after it began a filtered page waits for its count: past it (and past the page's
/// own end) the page goes without `numberMatched`, which OGC API Features lets a server leave
/// out (#317).
const COUNT_WAIT: Duration = Duration::from_secs(1);

/// The offset from which an unfiltered items page reads its collection's order (#882).
const DEEP_OFFSET: usize = 1_000;
/// The most features of one collection whose order is kept, and of all kept orders together:
/// a larger collection's deep pages skip with `OFFSET`, as before.
const MAX_ORDER: usize = 1_000_000;
const MAX_ORDERS: usize = 2_000_000;

/// The features of `collection` unfiltered (`pattern`), in the order its items pages give
/// them: kept for the data version, and read now when `read` (a deep page) and the
/// collection is not known to have more than [`MAX_ORDER`]. None when not at hand. A member
/// that is a blank node keeps its place as `None`, as it takes a row of an `OFFSET` page
/// that leaves it out, so that an offset is the same position on either kind of page and the
/// order's length is the count of the members. Two deep pages that come together before the
/// order is kept both read it.
fn item_order(
    entry: &Entry,
    collection: &Collection,
    pattern: &str,
    read: bool,
    version: Option<DataVersion>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<Option<Arc<Vec<Option<NamedNode>>>>, HttpError> {
    let Some(version) = version else {
        return Ok(None);
    };
    let key = (collection.id.clone(), view.fingerprint());
    let caches = &entry.map.ogc;
    if let Some((at, order)) = lock(&caches.orders).get(&key)
        && *at == version
    {
        return Ok(Some(Arc::clone(order)));
    }
    let counted = match lock(&caches.counts).get(&key) {
        Some((at, n)) if *at == version => Some(*n),
        _ => None,
    };
    if !read || counted.is_some_and(|n| n > MAX_ORDER) {
        return Ok(None);
    }
    // The same query as a page's, without its LIMIT and OFFSET: the same order.
    let query = format!(
        "SELECT DISTINCT ?f WHERE {{ {pattern} }} LIMIT {}",
        MAX_ORDER + 1
    );
    let mut order = Vec::new();
    each_row(entry, &query, timeout, view, |row| {
        order.push(match row.first().cloned().flatten() {
            Some(Term::NamedNode(f)) => Some(f),
            _ => None,
        });
    })?;
    if order.len() > MAX_ORDER {
        return Ok(None);
    }
    let order = Arc::new(order);
    let mut kept = lock(&caches.orders);
    kept.retain(|_, (at, _)| *at == version);
    let held: usize = kept.values().map(|(_, o)| o.len()).sum();
    if held + order.len() > MAX_ORDERS {
        kept.clear();
    }
    kept.insert(key, (version, Arc::clone(&order)));
    Ok(Some(order))
}

/// Counts kept, per dataset.
const COUNTS_KEPT: usize = 4096;

/// The number of features `pattern` (on `?f`) matches. Unfiltered (no `stop`), a
/// collection's from the counts kept for the data version (which the warm-up makes, see
/// [`count_features`]), else counted and kept; filtered, counted until `stop` is cancelled.
/// `None` when it could not be counted.
fn number_matched(
    entry: &Entry,
    collection: &Collection,
    pattern: &str,
    stop: Option<CancellationToken>,
    version: Option<DataVersion>,
    timeout: Option<Duration>,
    view: &View,
) -> Option<usize> {
    let key = (collection.id.clone(), view.fingerprint());
    let kept = stop.is_none();
    if kept
        && let Some(version) = version
        && let Some((at, n)) = lock(&entry.map.ogc.counts).get(&key)
        && *at == version
    {
        return Some(*n);
    }
    let query = format!("SELECT (COUNT(DISTINCT ?f) AS ?n) WHERE {{ {pattern} }}");
    let rows = match stop {
        // The page's own timeout stops it too: the page waits for it no longer.
        Some(stop) => rows_of(
            &view.engine(&entry.engine).with_cancellation_token(stop),
            &query,
            view,
        ),
        None => run(entry, &query, timeout, view),
    }
    .ok()?;
    let n = match rows.first().and_then(|r| r.first()).cloned().flatten() {
        Some(Term::Literal(l)) => l.value().parse::<usize>().ok()?,
        _ => return None,
    };
    if kept && let Some(version) = version {
        let mut cache = lock(&entry.map.ogc.counts);
        if cache.len() >= COUNTS_KEPT {
            cache.clear();
        }
        cache.insert(key, (version, n));
    }
    Some(n)
}

/// Counts the features of each of `collections` for an unfiltered items page's
/// `numberMatched`, as the map warm-up does once the dataset is open (#317). The errors, by
/// collection id.
pub(crate) fn count_features(
    state: &State,
    entry: &Entry,
    timeout: Option<Duration>,
) -> Vec<String> {
    let version = data_version(state, entry);
    let Ok(collections) = collections(state, entry, &View::default()) else {
        return vec!["the OGC API's collections could not be made".to_owned()];
    };
    let mut failed = Vec::new();
    for c in collections.iter() {
        let pattern = format!("{} {}", c.members("?f"), c.geometry.pattern("?f", "?w"));
        if number_matched(entry, c, &pattern, None, version, timeout, &View::default()).is_none() {
            failed.push(format!("count of {}", c.id));
        }
    }
    failed
}

/// Makes GeoJSON `features` (of `order`, their geometries in the CRS asked for) JSON-FG: each
/// gets its `time` from the collection's `tts:time` paths, and, when `wgs84` holds the
/// geometries in CRS84 (another CRS was asked for), the geometry in that CRS as `place` and
/// the CRS84 one as `geometry`.
fn json_fg(
    entry: &Entry,
    collection: &Collection,
    order: &[NamedNode],
    features: &mut [Value],
    mut wgs84: Option<&mut HashMap<NamedNode, Value>>,
    timeout: Option<Duration>,
    view: &View,
) -> Result<(), HttpError> {
    let mut times = times(entry, collection, order, timeout, view)?;
    for (f, feature) in order.iter().zip(features.iter_mut()) {
        feature["time"] = times.remove(f).unwrap_or(Value::Null);
        match wgs84.as_deref_mut() {
            Some(wgs84) => {
                feature["place"] = feature["geometry"].take();
                feature["geometry"] = wgs84.remove(f).unwrap_or(Value::Null);
            }
            None => feature["place"] = Value::Null,
        }
    }
    Ok(())
}

/// The JSON-FG `time` of each feature of `order` that has one: its `tts:time` instant as a
/// `date` or a UTC `timestamp`, and its start and end as an `interval` (`..` for a missing
/// end). Of several values on a path, the least start, greatest end and least instant.
fn times(
    entry: &Entry,
    collection: &Collection,
    order: &[NamedNode],
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<NamedNode, Value>, HttpError> {
    let time = &collection.time;
    if order.is_empty() || time.is_empty() {
        return Ok(HashMap::new());
    }
    let paths = [&time.instant, &time.start, &time.end];
    let unions: Vec<String> = paths
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some(format!("{{ ?f {} ?v BIND({i} AS ?k) }}", p.as_ref()?)))
        .collect();
    let values: Vec<String> = order.iter().map(|f| f.to_string()).collect();
    let query = format!(
        "SELECT ?f ?k ?v WHERE {{ VALUES ?f {{ {} }} {} }}",
        values.join(" "),
        unions.join(" UNION ")
    );
    // Per feature: the instant, start and end, each as (sort key, JSON-FG text, is a date).
    let mut found: HashMap<NamedNode, [Option<FgInstant>; 3]> = HashMap::new();
    for row in run(entry, &query, timeout, view)? {
        let (Some(Term::NamedNode(f)), Some(Term::Literal(k)), Some(Term::Literal(v))) =
            (&row[0], &row[1], &row[2])
        else {
            continue;
        };
        let Ok(k) = k.value().parse::<usize>() else {
            continue;
        };
        let Some(instant) = fg_instant(v) else {
            continue;
        };
        let slot = &mut found.entry(f.clone()).or_default()[k.min(2)];
        // The greatest end, else the least.
        let keep = match slot {
            None => true,
            Some(old) if k == 2 => instant.0 > old.0,
            Some(old) => instant.0 < old.0,
        };
        if keep {
            *slot = Some(instant);
        }
    }
    Ok(found
        .into_iter()
        .map(|(f, [instant, start, end])| {
            let mut time = Map::new();
            if let Some((_, text, is_date)) = instant {
                time.insert(
                    (if is_date { "date" } else { "timestamp" }).to_owned(),
                    text.into(),
                );
            }
            if start.is_some() || end.is_some() {
                let end_of = |e: Option<FgInstant>| e.map_or("..".to_owned(), |e| e.1);
                time.insert("interval".to_owned(), json!([end_of(start), end_of(end)]));
            }
            (f, Value::Object(time))
        })
        .collect())
}

/// A time value for JSON-FG: (sort key, text, whether it is a date).
type FgInstant = (String, String, bool);

/// A time value as JSON-FG writes it: a date as it is (`2020-01-01`), a date-time in UTC
/// (`2020-01-01T10:00:00Z`; one without a timezone is read as UTC), with a key that sorts it
/// (the UTC date-time, a date at its start). `None` for other values.
fn fg_instant(v: &oxigraph::model::Literal) -> Option<FgInstant> {
    let text = v.value();
    if let Ok(date) = oxsdatatypes::Date::from_str(text) {
        let day = date.to_string();
        let day = day.get(..10).unwrap_or(&day).to_owned();
        return Some((format!("{day}T00:00:00Z"), day, true));
    }
    let date_time = oxsdatatypes::DateTime::from_str(text).ok()?;
    let utc = if date_time.timezone_offset().is_some() {
        date_time.adjust(Some(oxsdatatypes::TimezoneOffset::UTC))?
    } else {
        oxsdatatypes::DateTime::from_str(&format!("{text}Z")).ok()?
    };
    let text = utc.to_string();
    Some((text.clone(), text, false))
}

/// The SPARQL that keeps the features whose time meets `datetime` (an instant or an interval
/// `start/end`, either end open with `..` or empty; RFC 3339 dates or date-times, a date
/// covering its day): `?f tt:validDuring` it (#302), so the features valid at some instant of
/// it, by the validity the shapes declare (`tts:validity`, or the `tts:time` marks: an instant,
/// or a start and an end, a missing one leaving that side open). Values and bounds without a
/// timezone are read at the dataset's offset (`--time-offset`, UTC by default), as `tt:validAt`
/// reads them. A feature without any time is left out. Without `tts:time` or `tts:validity`
/// (`has_time` false), `datetime` is checked and ignored.
fn time_filter(has_time: bool, datetime: &str) -> Result<String, HttpError> {
    let period = period_literal(datetime)?;
    if !has_time {
        return Ok(String::new());
    }
    Ok(format!(" ?f <{TT_FN}validDuring> {period} ."))
}

const TT_FN: &str = "http://w3id.org/tripletrail/fn#";

/// `datetime` as a SPARQL literal of its period: a `tt:period` `start/end` (`..` for an open
/// side), or the date or date-time itself.
fn period_literal(datetime: &str) -> Result<String, HttpError> {
    let bad = || {
        HttpError::bad_request(format!(
            "Invalid datetime {datetime}: an RFC 3339 date or date-time, or an interval start/end (.. for an open end)"
        ))
    };
    // One side: its text, and whether it is a date-time.
    let side = |text: &str| -> Result<Option<(String, bool)>, HttpError> {
        if text.is_empty() || text == ".." {
            return Ok(None);
        }
        if text.contains('T') || text.contains('t') {
            let text = text.to_uppercase();
            oxsdatatypes::DateTime::from_str(&text).map_err(|_| bad())?;
            Ok(Some((text, true)))
        } else if oxsdatatypes::Date::from_str(text).is_ok() {
            Ok(Some((text.to_owned(), false)))
        } else {
            Err(bad())
        }
    };
    let literal = |text: &str, datatype: &str| format!("\"{text}\"^^<{datatype}>");
    match datetime.split_once('/') {
        Some((start, end)) => {
            let (start, end) = (side(start)?, side(end)?);
            if start.is_none() && end.is_none() {
                return Err(bad());
            }
            let text = |s: Option<(String, bool)>| s.map_or_else(|| "..".to_owned(), |(t, _)| t);
            Ok(literal(
                &format!("{}/{}", text(start), text(end)),
                &format!("{TT_FN}period"),
            ))
        }
        None => match side(datetime)? {
            Some((text, true)) => Ok(literal(&text, xsd::DATE_TIME.as_str())),
            Some((text, false)) => Ok(literal(&text, xsd::DATE.as_str())),
            None => Err(bad()),
        },
    }
}

/// `…/items/{fid}`: one feature, its id the IRI.
#[allow(clippy::too_many_arguments)]
fn feature(
    entry: &Entry,
    collection: &Collection,
    iri: &NamedNode,
    params: &Params,
    base: &str,
    timeout: Option<Duration>,
    fg: bool,
    view: &View,
    (lang, version): (&str, Option<DataVersion>),
) -> Result<Reply, HttpError> {
    let chosen = Chosen::of(params, collection)?;
    let query = format!("ASK {{ {} }}", collection.members(&iri.to_string()));
    let (engine, _deadline) = crate::with_deadline(&view.engine(&entry.engine), timeout);
    if !matches!(
        view.query_step(&query, || query_in(&engine, &query, view))?,
        QueryResults::Boolean(true)
    ) {
        return Err(HttpError(
            404,
            format!("No feature {} in {}", iri.as_str(), collection.id),
        ));
    }
    // One feature can be asked for in the CRS that it is stored in as well (#2220): its
    // coordinates are then those of the data, not converted there and back.
    let stored = match Stored::of(entry, collection, iri, timeout, view) {
        // Without `crs` it only fills a header: no reason to refuse the feature.
        Err(_) if params.get("crs").is_none() => None,
        stored => stored?,
    };
    let as_stored = stored
        .as_ref()
        .filter(|s| params.get("crs").is_some_and(|asked| s.is_named(asked)));
    let crs = if as_stored.is_some() {
        OutCrs::Crs84
    } else {
        OutCrs::of(params, "crs").map_err(|e| or_as_stored(e, stored.as_ref()))?
    };
    let mut geometries = geometries(
        entry,
        collection,
        std::slice::from_ref(iri),
        all_geometries(params)?,
        timeout,
        view,
    )?;
    let converted = as_stored.is_some() || crs != OutCrs::Crs84;
    let crs_iri = as_stored.map_or(crs.iri(), |s| s.crs.iri());
    let mut wgs84 = (fg && converted).then(|| geometries.clone());
    match as_stored {
        Some(s) if s.geom.is_some() => {
            geometries.insert(iri.clone(), s.json());
        }
        Some(_) => {}
        None => geometries.values_mut().for_each(|g| reproject(g, crs)),
    }
    let mut features = features(
        entry,
        collection,
        std::slice::from_ref(iri),
        &mut geometries,
        base,
        timeout,
        view,
        (&chosen, lang, version),
    )?;
    if fg {
        json_fg(
            entry,
            collection,
            std::slice::from_ref(iri),
            &mut features,
            wgs84.as_mut(),
            timeout,
            view,
        )?;
    }
    let mut feature = features
        .pop()
        .ok_or_else(|| crate::internal("a feature without its GeoJSON"))?;
    let kind = if fg { JSON_FG } else { GEOJSON };
    if fg {
        feature["conformsTo"] = json!([JSON_FG_CORE]);
        feature["featureType"] = json!(collection.id);
        if converted {
            feature["coordRefSys"] = json!(crs_iri);
        }
    }
    feature["links"] = json!([
        link(
            &feature_url(base, collection, iri),
            "self",
            kind,
            "This feature"
        ),
        link(
            &html::with_format(&feature_url(base, collection, iri), "html"),
            "alternate",
            html::LINK_TYPE,
            "This feature as HTML"
        ),
        link(
            &format!("{base}/collections/{}", collection.id),
            "collection",
            JSON,
            "The collection"
        ),
    ]);
    let mut reply = with_crs(json(kind, &feature), crs_iri);
    if let Some(s) = &stored {
        reply
            .headers
            .push((STORED_CRS, format!("<{}>", s.crs.iri())));
    }
    // The tag `If-Match` takes on a write (#1087).
    if let Some(tag) = write::feature_tag(entry, collection, iri, timeout, view)? {
        reply.headers.push(("ETag", tag));
    }
    Ok(reply)
}

/// The `Content-Crs` header Part 2 asks for.
fn with_crs(mut reply: Reply, crs: &str) -> Reply {
    reply.headers.push(("Content-Crs", format!("<{crs}>")));
    reply
}

/// The header of a feature that says the CRS its geometry is stored in, when that is not CRS84:
/// `crs` and `Content-Crs` take it for this feature (#2220).
const STORED_CRS: &str = "TripleTrail-Stored-Crs";

/// The CRS other than CRS84 that a feature is stored in, and its geometry as the data holds it
/// (#2220). A feature without a geometry has the CRS that a new one is written in (#2517).
struct Stored {
    crs: Crs,
    geom: Option<tripletrail::geo::Geom>,
}

impl Stored {
    /// The geometry of `iri`; `None` when it is in CRS84, when it has several values, when its
    /// CRS cannot be converted, or for a 3-D form, which GeoJSON does not hold.
    fn of(
        entry: &Entry,
        collection: &Collection,
        iri: &NamedNode,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<Option<Self>, HttpError> {
        let query = geometries_query(&collection.geometry, &[iri.to_string()], false);
        let rows = run(entry, &query, timeout, view)?;
        let row = match rows.as_slice() {
            [] => return Self::new_in(entry, collection, timeout, view),
            [row] => row,
            _ => return Ok(None),
        };
        Ok(row
            .get(1)
            .and_then(Option::as_ref)
            .and_then(tripletrail::geo::parse_wkt_literal)
            .filter(|g| g.surface.is_none() && Self::is_kept(&g.crs))
            .map(|g| Self {
                crs: g.crs.clone(),
                geom: Some((*g).clone()),
            }))
    }

    /// What a feature of `collection` that has no geometry yet gets (#2517): the CRS that all
    /// the class's geometries are in, as the write itself finds it. `None` when that is CRS84,
    /// as it is for a class with geometries in several, or without any.
    fn new_in(
        entry: &Entry,
        collection: &Collection,
        timeout: Option<Duration>,
        view: &View,
    ) -> Result<Option<Self>, HttpError> {
        let Some(steps) = write::writable_way(collection) else {
            return Ok(None);
        };
        let crs = crate::class_crs::Geometries {
            class: &collection.class,
            members: collection.members("?f"),
            steps: &steps,
        }
        .crs(entry, timeout, view)?;
        Ok(Self::is_kept(&crs).then_some(Self { crs, geom: None }))
    }

    /// Whether geometries in `crs` are given and taken in it.
    fn is_kept(crs: &Crs) -> bool {
        *crs != Crs::Crs84 && tripletrail::geo::is_supported_crs(crs)
    }

    /// Whether `given` (`<IRI>`, or the IRI bare) names this CRS.
    fn is_named(&self, given: &str) -> bool {
        given.trim().trim_start_matches('<').trim_end_matches('>') == self.crs.iri()
    }

    /// The geometry's coordinates as they are, in the CRS's axis order, as GeoJSON.
    fn json(&self) -> Value {
        let Some(geom) = &self.geom else {
            return Value::Null;
        };
        let plain = tripletrail::geo::Geom {
            crs: Crs::Crs84,
            ..geom.clone()
        };
        let mut json = tripletrail::geo::as_geojson_value(&plain, None).unwrap_or_default();
        self.swap(&mut json);
        json
    }

    /// GeoJSON with coordinates in this CRS as a geometry.
    fn read(&self, given: &Value) -> Option<tripletrail::geo::Geom> {
        let mut lon_first = given.clone();
        self.swap(&mut lon_first);
        Some(tripletrail::geo::Geom {
            crs: self.crs.clone(),
            ..write::geojson(&lon_first)?
        })
    }

    /// Between the CRS's axis order and longitude first, as a geometry in memory is.
    fn swap(&self, geometry: &mut Value) {
        if self.crs.is_lat_lon() {
            map_coordinates(geometry, &|a, b| (b, a));
        }
    }
}

/// The refusal of a CRS on one feature: it could also have named the one that is `stored`.
fn or_as_stored(e: HttpError, stored: Option<&Stored>) -> HttpError {
    match stored {
        Some(s) => HttpError(e.0, format!("{}, or {}, as it is stored", e.1, s.crs.iri())),
        None => e,
    }
}

fn feature_url(base: &str, collection: &Collection, iri: &NamedNode) -> String {
    format!(
        "{base}/collections/{}/items/{}",
        collection.id,
        percent_encode(&collection.feature_id(iri))
    )
}

/// `geometries`: whether a feature with several geometry values gets them all.
fn all_geometries(params: &Params) -> Result<bool, HttpError> {
    match params.get("geometries") {
        None | Some("one") => Ok(false),
        Some("all") => Ok(true),
        Some(other) => Err(HttpError::bad_request(format!(
            "Invalid geometries {other}: one or all"
        ))),
    }
}

/// The query of the geometries of a page's features (`values`, SPARQL terms): all of them, or
/// the one each feature's first way gives.
fn geometries_query(ways: &crate::geometry_ways::Ways, values: &[String], all: bool) -> String {
    let ways = ways.only("?f", values);
    // The page's features beside each way too (#732): a way with `FILTER NOT EXISTS` (each
    // alternative after the first) was otherwise found for every feature of the store, then
    // joined with the page: 0.2 s for a page of 10 on 516,000 geometries, whatever the page's
    // size.
    let page = format!("VALUES ?f {{ {} }}", values.join(" "));
    format!(
        "SELECT DISTINCT ?f ?w WHERE {{ {page} {} }}",
        if all {
            ways.filtered("?f", "?w", &page)
        } else {
            ways.chosen("?f", "?w", &page)
        }
    )
}

/// The geometry of each feature of `order`: its value on the geometry path as GeoJSON. Of
/// several distinct values, those of the first alternative of the path that has one (#316),
/// and of those the most detailed one (most coordinates, then most digits, then the first by
/// its GeoJSON); or with `all` a `GeometryCollection` of them all, ordered by their GeoJSON.
/// Only the values kept are written as GeoJSON: a feature reached by several ways has most
/// of its values once per way.
fn geometries(
    entry: &Entry,
    collection: &Collection,
    order: &[NamedNode],
    all: bool,
    timeout: Option<Duration>,
    view: &View,
) -> Result<HashMap<NamedNode, Value>, HttpError> {
    use geo::CoordsIter;
    let mut found: HashMap<NamedNode, Vec<Term>> = HashMap::new();
    if !order.is_empty() {
        let values: Vec<String> = order.iter().map(|f| f.to_string()).collect();
        let query = geometries_query(&collection.geometry, &values, all);
        for row in run(entry, &query, timeout, view)? {
            if let (Some(Term::NamedNode(f)), Some(w @ Term::Literal(_))) = (&row[0], &row[1]) {
                found.entry(f.clone()).or_default().push(w.clone());
            }
        }
    }
    Ok(found
        .into_iter()
        .map(|(f, terms)| {
            let geoms: Vec<_> = terms
                .iter()
                .filter_map(tripletrail::geo::parse_wkt_literal)
                .collect();
            // The most detailed first: only those with the most coordinates are written.
            let kept: Vec<_> = if all {
                geoms.iter().collect()
            } else {
                let most = geoms.iter().map(|g| g.geometry.coords_count()).max();
                geoms
                    .iter()
                    .filter(|g| Some(g.geometry.coords_count()) == most)
                    .collect()
            };
            if let [one] = kept[..] {
                let geometry = tripletrail::geo::as_geojson_value(one, Some(DEGREE_DECIMALS));
                return (f, geometry.unwrap_or_default());
            }
            let mut texts: Vec<String> = kept
                .into_iter()
                .filter_map(|g| tripletrail::geo::as_geojson(g))
                .collect();
            texts.sort();
            texts.dedup();
            if !all && texts.len() > 1 {
                let detail = |t: &String| (t.matches(',').count(), t.len());
                let best = texts
                    .iter()
                    .enumerate()
                    .max_by(|(i, a), (j, b)| detail(a).cmp(&detail(b)).then(j.cmp(i)))
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                texts = vec![texts.swap_remove(best)];
            }
            let mut parts: Vec<Value> = texts
                .iter()
                .filter_map(|t| serde_json::from_str(t).ok())
                .collect();
            let mut geometry = match parts.len() {
                0 => Value::Null,
                1 => parts.swap_remove(0),
                _ => json!({ "type": "GeometryCollection", "geometries": parts }),
            };
            round_degrees(&mut geometry);
            (f, geometry)
        })
        .collect())
}

/// The features `order` lists, with their properties.
#[allow(clippy::too_many_arguments)]
fn features(
    entry: &Entry,
    collection: &Collection,
    order: &[NamedNode],
    geometries: &mut HashMap<NamedNode, Value>,
    base: &str,
    timeout: Option<Duration>,
    view: &View,
    (chosen, lang, version): (&Chosen, &str, Option<DataVersion>),
) -> Result<Vec<Value>, HttpError> {
    let chosen_patterns = chosen.patterns(collection);
    let mut properties: HashMap<&NamedNode, Map<String, Value>> =
        order.iter().map(|f| (f, Map::new())).collect();
    if !order.is_empty() && !chosen_patterns.is_empty() {
        // A query per property and per [`VALUES_PAGE`] features (#1282). In one query of the
        // page's features joined with a union of all the properties, a path to a value few
        // triples hold (RINF's corridor, along a section's parts) was planned from that value,
        // for every feature of the store: 3.3 s for 50 of RINF's sections of line, and from 200
        // more rows than the query memory (503). Each alone starts from the page's features:
        // 0.3 s together for 200.
        let mut rows: Vec<(NamedNode, usize, Term)> = Vec::new();
        for part in order.chunks(VALUES_PAGE) {
            let values: Vec<String> = part.iter().map(|f| f.to_string()).collect();
            let values = values.join(" ");
            for (k, (_, pattern)) in chosen_patterns.iter().enumerate() {
                let query = format!("SELECT ?f ?v WHERE {{ VALUES ?f {{ {values} }} {pattern} }}");
                for row in run(entry, &query, timeout, view)? {
                    if let (Some(Term::NamedNode(f)), Some(v)) = (&row[0], &row[1]) {
                        rows.push((f.clone(), k, v.clone()));
                    }
                }
            }
        }
        let mut found: HashMap<(NamedNode, usize), Vec<Value>> = HashMap::new();
        // The facets' IRI values as their labels, as the map shows them (#356).
        let labels = if *chosen == Chosen::Facets {
            let iris: Vec<String> = rows
                .iter()
                .filter_map(|(_, _, v)| match v {
                    Term::NamedNode(v) => Some(v.as_str().to_owned()),
                    _ => None,
                })
                .collect();
            crate::tiles::labels_of(
                entry,
                iris,
                lang,
                collection.label_strip.as_ref(),
                timeout,
                view,
                version,
            )?
        } else {
            HashMap::new()
        };
        for (f, k, v) in rows {
            let v = match &v {
                Term::NamedNode(n) => labels
                    .get(n.as_str())
                    .map(|l| Value::from(l.as_str()))
                    .or_else(|| value(&v)),
                _ => value(&v),
            };
            if let Some(v) = v {
                found.entry((f, k)).or_default().push(v);
            }
        }
        for ((f, k), mut values) in found {
            if let Some(map) = properties.get_mut(&f) {
                let value = if values.len() == 1 {
                    values.swap_remove(0)
                } else {
                    // In the values' own order: the order rows come in follows the store's
                    // term ids, which other graphs' data moves (#203).
                    values.sort_by_cached_key(Value::to_string);
                    Value::Array(values)
                };
                // Several rows of one value (a label shared by two IRIs) as one.
                let value = match value {
                    Value::Array(mut a) => {
                        a.dedup();
                        if a.len() == 1 {
                            a.swap_remove(0)
                        } else {
                            Value::Array(a)
                        }
                    }
                    v => v,
                };
                map.insert(chosen_patterns[k].0.clone(), value);
            }
        }
    }
    Ok(order
        .iter()
        .map(|f| {
            let mut props = properties.remove(f).unwrap_or_default();
            // Keys in the shapes' order.
            let mut sorted = Map::new();
            for (key, _) in &chosen_patterns {
                if let Some(v) = props.remove(key) {
                    sorted.insert(key.clone(), v);
                }
            }
            json!({
                "type": "Feature",
                "id": collection.feature_id(f),
                "geometry": geometries.remove(f).unwrap_or(Value::Null),
                "properties": sorted,
                "links": [link(&feature_url(base, collection, f), "self", GEOJSON, "This feature")],
            })
        })
        .collect())
}

/// The most features one query of an items page's properties names (#1282).
const VALUES_PAGE: usize = 1_000;

/// A property value as JSON: numbers and booleans typed, IRIs and other literals as strings.
pub(crate) fn value(term: &Term) -> Option<Value> {
    match term {
        Term::NamedNode(n) => Some(n.as_str().into()),
        Term::Literal(l) => {
            let d = l.datatype();
            let numeric = [
                xsd::INTEGER,
                xsd::INT,
                xsd::LONG,
                xsd::SHORT,
                xsd::NON_NEGATIVE_INTEGER,
                xsd::POSITIVE_INTEGER,
                xsd::UNSIGNED_INT,
                xsd::UNSIGNED_LONG,
                xsd::DECIMAL,
                xsd::DOUBLE,
                xsd::FLOAT,
            ];
            if d == xsd::BOOLEAN {
                match l.value() {
                    "true" | "1" => return Some(true.into()),
                    "false" | "0" => return Some(false.into()),
                    _ => {}
                }
            } else if numeric.contains(&d) {
                if let Ok(n) = l.value().parse::<i64>() {
                    return Some(n.into());
                }
                // A decimal or a big integer with all its digits (#2006).
                let double = d == xsd::DOUBLE || d == xsd::FLOAT;
                if let Some(n) = if double {
                    l.value()
                        .parse()
                        .ok()
                        .and_then(serde_json::Number::from_f64)
                } else {
                    crate::json_number::exact(l.value())
                } {
                    return Some(Value::Number(n));
                }
            }
            Some(l.value().into())
        }
        _ => None,
    }
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// Percent-encodes all but the unreserved characters, for an IRI in one path segment.
pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A minimal OpenAPI 3.0 definition of the API, with a path per collection.
/// The OpenAPI definition of the OGC API (#367, #659): the reads of every collection, and the
/// Part 4 `writes` (#1429) of those in `writable`.
fn openapi(
    entry: &Entry,
    base: &str,
    collections: &[Collection],
    writes: Writes,
    writable: &[String],
    security: Security,
    hides_version: bool,
) -> Value {
    let param = |name: &str, place: &str, schema: Value, description: &str| {
        let mut p = json!({ "name": name, "in": place, "required": place == "path", "schema": schema, "description": description });
        if place == "query" {
            // As OGC API – Features defines its parameters: `bbox=1,2,3,4`, not repeated.
            p["style"] = "form".into();
            p["explode"] = false.into();
        }
        p
    };
    // Errors (#659): RFC 9457 problem details.
    let problem = json!({
        "type": "object",
        "properties": {
            "type": { "type": "string" },
            "title": { "type": "string" },
            "status": { "type": "integer" },
            "detail": { "type": "string" },
        },
    });
    // An `f` the resource does not answer in: 406 (#1429).
    let unsupported = json!({ "description": "A format f does not name", "content": { PROBLEM: { "schema": problem.clone() } } });
    let ok = |kind: &str, description: &str| json!({ "200": { "description": description, "content": { kind: {} } }, "406": unsupported.clone() });
    // Features: GeoJSON, or JSON-FG for `Accept: application/vnd.ogc.fg+json` or `f=jsonfg`.
    // An unknown parameter or a bad value is refused (#367).
    let ok_features = |description: &str| {
        json!({
            "200": { "description": description, "content": { GEOJSON: {}, JSON_FG: {}, "text/html": {} } },
            "400": { "description": "An unknown parameter, or a bad value", "content": { PROBLEM: { "schema": problem.clone() } } },
            "406": unsupported.clone(),
        })
    };
    // One feature is also not found (#659).
    let ok_feature = |description: &str| {
        let mut responses = ok_features(description);
        responses["404"] = json!({ "description": "No such feature", "content": { PROBLEM: { "schema": problem.clone() } } });
        responses
    };
    // The parameters of one feature and of the items alike (#356, #367).
    let feature_params = |c: &Collection| {
        let mut keys: Vec<&str> = c.properties.iter().map(|(k, _)| k.as_str()).collect();
        for f in &c.facets {
            if !keys.contains(&f.key.as_str()) {
                keys.push(&f.key);
            }
        }
        keys.push("*");
        vec![
            param(
                "f",
                "query",
                json!({ "type": "string", "enum": ["json", "geojson", "jsonfg", "html"] }),
                "The format, in place of the Accept header: GeoJSON (json or geojson), JSON-FG or HTML",
            ),
            param(
                "crs",
                "query",
                json!({ "type": "string", "format": "uri", "enum": OutCrs::ALL.map(OutCrs::iri), "default": CRS84 }),
                "The CRS of the geometries",
            ),
            param(
                "geometries",
                "query",
                json!({ "type": "string", "enum": ["one", "all"], "default": "one" }),
                "With several geometry values, the most detailed one or a GeometryCollection of all",
            ),
            param(
                "properties",
                "query",
                json!({ "type": "array", "items": { "type": "string", "enum": keys } }),
                "The properties a feature carries (OGC API – Features Part 6): these keys, IRIs as IRIs, or * for every property. Without it, the collection's facets, each IRI as its label",
            ),
            param(
                "lang",
                "query",
                json!({ "type": "string" }),
                "The language of the labels of IRI values (else Accept-Language, else English)",
            ),
            param(
                "timeout",
                "query",
                json!({ "type": "number", "minimum": 0 }),
                "Seconds: a shorter timeout than the server's (never a longer one)",
            ),
        ]
    };
    // One feature is given in the CRS that it is stored in too (#2220).
    let own_crs = |mut p: Value| {
        if p["name"] == "crs" {
            if let Some(schema) = p["schema"].as_object_mut() {
                schema.remove("enum");
            }
            p["description"] = json!(format!(
                "The CRS of the geometry: {}, or the one the feature is stored in, or without a geometry would be (the header TripleTrail-Stored-Crs)",
                OutCrs::ALL.map(OutCrs::iri).join(", ")
            ));
        }
        p
    };
    let mut paths = Map::new();
    paths.insert("/".into(), json!({ "get": { "summary": "Landing page", "operationId": "getLandingPage", "responses": ok(JSON, "The landing page") } }));
    paths.insert("/conformance".into(), json!({ "get": { "summary": "Conformance classes", "operationId": "getConformance", "responses": ok(JSON, "The conformance classes") } }));
    paths.insert("/api".into(), json!({ "get": { "summary": "This definition", "operationId": "getApi", "responses": ok(OPENAPI, "The API definition") } }));
    paths.insert("/collections".into(), json!({ "get": { "summary": "Feature collections", "operationId": "getCollections", "responses": ok(JSON, "The collections") } }));
    for c in collections {
        let id = &c.id;
        let mut items_params = json!([
            param(
                "limit",
                "query",
                json!({ "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "default": DEFAULT_LIMIT }),
                "Features per page"
            ),
            param(
                "offset",
                "query",
                json!({ "type": "integer", "minimum": 0, "default": 0 }),
                "Features skipped"
            ),
            param(
                "bbox",
                "query",
                json!({ "type": "array", "minItems": 4, "maxItems": 6, "items": { "type": "number" } }),
                "minx,miny,maxx,maxy in CRS84"
            ),
            param(
                "datetime",
                "query",
                json!({ "type": "string" }),
                if c.has_time() {
                    "An RFC 3339 instant or interval (start/end, .. for an open end) the features' time must meet"
                } else {
                    "Keeps every feature: the collection's shapes mark no time (tts:time or tts:validity). The answer says so in the header TripleTrail-Ignored"
                }
            ),
            param(
                "bbox-crs",
                "query",
                json!({ "type": "string", "format": "uri", "enum": OutCrs::ALL.map(OutCrs::iri), "default": CRS84 }),
                "The CRS of bbox",
            ),
            param(
                "filter",
                "query",
                json!({ "type": "string" }),
                "A CQL2 filter on the queryables (see /queryables)",
            ),
            param(
                "filter-lang",
                "query",
                json!({ "type": "string", "enum": ["cql2-text", "cql2-json"], "default": "cql2-text" }),
                "The encoding of filter",
            ),
            param(
                "filter-crs",
                "query",
                json!({ "type": "string", "format": "uri", "enum": OutCrs::ALL.map(OutCrs::iri), "default": CRS84 }),
                "The CRS of the geometries in filter",
            ),
            param(
                "area",
                "query",
                json!({ "type": "string" }),
                "A spatial filter: a WKT geometry in CRS84, a feature's IRI (its geometry), or layer:{collection} for that collection's features, filtered by its own {collection}.{key} parameters",
            ),
            param(
                "rel",
                "query",
                json!({ "type": "string", "enum": ["intersects", "within", "contains", "touches", "crosses", "overlaps", "disjoint", "dwithin"], "default": "intersects" }),
                "How a feature's geometry must meet the area",
            ),
            param(
                "dist",
                "query",
                json!({ "type": "number", "minimum": 0, "maximum": crate::area::MAX_DIST }),
                "With rel=dwithin: the most metres between a feature's geometry and the area",
            ),
        ]);
        paths.insert(format!("/collections/{id}"), json!({ "get": { "summary": format!("The collection {id}"), "operationId": format!("describe_{id}"), "responses": ok(JSON, "The collection") } }));
        if let Value::Array(list) = &mut items_params {
            list.extend(feature_params(c));
            for key in &c.filters {
                list.push(param(
                    key,
                    "query",
                    json!({ "type": "string" }),
                    "Features with this value of the property",
                ));
            }
        }
        paths.insert(format!("/collections/{id}/queryables"), json!({ "get": { "summary": format!("Queryables of {id}"), "operationId": format!("getQueryables_{id}"), "responses": ok(SCHEMA, "The queryables, as a JSON Schema") } }));
        paths.insert(format!("/collections/{id}/items"), json!({ "get": { "summary": format!("Features of {id}"), "operationId": format!("getFeatures_{id}"), "parameters": items_params, "responses": ok_features("A page of features") } }));
        paths.insert(format!("/collections/{id}/items/{{featureId}}"), json!({ "get": { "summary": format!("One feature of {id}"), "operationId": format!("getFeature_{id}"), "parameters": std::iter::once(param("featureId", "path", json!({ "type": "string" }), "The feature's IRI (or, with a base IRI, its local part), percent-encoded")).chain(feature_params(c).into_iter().map(own_crs)).collect::<Vec<_>>(), "responses": ok_feature("The feature") } }));
        if writable.contains(id) {
            add_writes(&mut paths, c, writes, &param, &problem);
        }
    }
    // A tag per collection (and one for the rest), and a description per operation, as
    // Spectral's OpenAPI rules ask.
    let mut tags = vec![
        json!({ "name": "Capabilities", "description": "The landing page, conformance classes, this definition and the list of collections" }),
    ];
    for c in collections {
        tags.push(json!({ "name": c.id, "description": format!("The collection {}", c.id) }));
    }
    for (path, item) in paths.iter_mut() {
        let tag = path
            .strip_prefix("/collections/")
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_owned())
            .unwrap_or_else(|| "Capabilities".to_owned());
        if let Some(ops) = item.as_object_mut() {
            for op in ops.values_mut() {
                let summary = op["summary"].as_str().unwrap_or_default().to_owned();
                op["tags"] = json!([tag]);
                if op.get("description").is_none() {
                    op["description"] = format!("{summary}.").into();
                }
            }
        }
    }
    let mut definition = json!({
        "openapi": "3.0.3",
        "info": {
            "title": format!("{} (OGC API – Features)", entry.name),
            // OpenAPI asks for a version, also with `--hide-version`.
            "version": if hides_version { "1" } else { env!("CARGO_PKG_VERSION") },
            "description": if writable.is_empty() {
                "OGC API – Features (Parts 1, 2 and 3) over the dataset's classes with a geometry."
            } else {
                "OGC API – Features (Parts 1, 2, 3 and 4) over the dataset's classes with a geometry: the collections the caller may write also take POST, PUT, PATCH and DELETE."
            },
            "contact": { "name": entry.name, "url": base },
        },
        "servers": [{ "url": base }],
        "tags": tags,
        "paths": paths,
    });
    security.describe(&mut definition, &problem);
    definition
}

/// The Part 4 operations of a collection the caller may write (#1087, #1429): `POST` on its
/// items, `PUT`, `PATCH` and `DELETE` on a feature: the methods [`write::methods`] lists for
/// `writes`,
/// and the parameters [`write::PARAMS`] holds, as [`write::write`] answers them.
fn add_writes(
    paths: &mut Map<String, Value>,
    c: &Collection,
    writes: Writes,
    param: &dyn Fn(&str, &str, Value, &str) -> Value,
    problem: &Value,
) {
    let id = &c.id;
    let error = |description: &str| json!({ "description": description, "content": { PROBLEM: { "schema": problem } } });
    let query: Vec<Value> = write::PARAMS
        .iter()
        .map(|(name, kind, description)| param(name, "query", json!({ "type": kind }), description))
        .collect();
    let feature_id = param(
        "featureId",
        "path",
        json!({ "type": "string" }),
        "The feature's IRI (or, with a base IRI, its local part), percent-encoded",
    );
    let if_match = param(
        "If-Match",
        "header",
        json!({ "type": "string" }),
        "The ETag the feature was read with: the write is refused (412) when it changed since",
    );
    let content_crs = param(
        "Content-Crs",
        "header",
        json!({ "type": "string" }),
        "The CRS of the body's coordinates, as <IRI> (CRS84 when absent): one the collections are offered in (see crs on /collections) or the one the feature is stored in (the header TripleTrail-Stored-Crs of a GET), which for a new feature, or one without a geometry, is the one all the collection's geometries are in (the same header of OPTIONS on the items)",
    );
    let feature = json!({
        "type": "object",
        "required": ["type"],
        "properties": {
            "type": { "type": "string", "enum": ["Feature"] },
            "id": { "type": "string", "description": "POST: the new feature's IRI (else one is made)" },
            "geometry": { "type": "object", "nullable": true },
            "properties": { "type": "object", "nullable": true, "description": "The collection's properties (see /queryables): a property with the value the feature has is left alone" },
        },
    });
    let body = |kind: &str| json!({ "required": true, "content": { kind: { "schema": feature } } });
    let headers = json!({
        "ETag": { "description": "The feature's ETag, for If-Match", "schema": { "type": "string" } },
        "TripleTrail-Violations": { "description": "How many violations of the dataset's own shapes the feature as written has (a dry run lists them)", "schema": { "type": "integer" } },
    });
    let mut created_headers = headers.clone();
    created_headers["Location"] = json!({ "description": "The new feature's URL", "schema": { "type": "string", "format": "uri" } });
    let dry_run = json!({ "type": "object", "properties": {
        "dry": { "type": "boolean" },
        "id": { "type": "string", "format": "uri" },
        "created": { "type": "boolean" },
        "violations": { "type": "array", "items": { "type": "object" } },
        "referencedBy": { "type": "integer", "description": "With dry=true, for a DELETE: the links to the feature it leaves" },
    } });
    let written = |description: &str| json!({ "description": format!("{description}; with dry=true, what would be written (JSON)"), "content": { GEOJSON: { "schema": feature }, JSON: { "schema": dry_run } }, "headers": headers });
    let unwritable = error(
        "A property or the geometry cannot be written: unknown, read-only, or not of its datatype",
    );
    let mut common = Map::new();
    common.insert(
        "400".into(),
        error("An unknown parameter, or a body that is no GeoJSON feature"),
    );
    common.insert(
        "403".into(),
        error("The write changes a graph the caller may not write"),
    );
    common.insert("404".into(), error("No such collection or feature"));
    let with = |extra: &[(&str, Value)]| {
        let mut responses = common.clone();
        for (status, answer) in extra {
            responses.insert((*status).to_owned(), answer.clone());
        }
        Value::Object(responses)
    };
    let mut with_crs = query.clone();
    with_crs.push(content_crs.clone());
    let mut on_one = vec![feature_id, if_match];
    on_one.extend(query);
    let mut on_one_with_crs = on_one.clone();
    on_one_with_crs.push(content_crs);
    let changed = |summary: String, operation: String, kind: &str| {
        json!({
            "summary": summary,
            "operationId": operation,
            "parameters": on_one_with_crs,
            "requestBody": body(kind),
            "responses": with(&[
                ("200", written("The feature as written")),
                ("412", error("The feature changed since its ETag was read")),
                ("413", error("A body larger than the server takes")),
                ("422", unwritable.clone()),
            ]),
        })
    };
    let operation = |method: &str| -> Option<Value> {
        Some(match method {
            "POST" => json!({
                "summary": format!("A new feature of {id}"),
                "operationId": format!("createFeature_{id}"),
                "parameters": with_crs,
                "requestBody": body(GEOJSON),
                "responses": with(&[
                    ("201", json!({ "description": "The feature as written", "content": { GEOJSON: { "schema": feature } }, "headers": created_headers })),
                    ("200", json!({ "description": "With dry=true: what would be written", "content": { JSON: { "schema": dry_run } } })),
                    ("409", error("The id is a feature already")),
                    ("413", error("A body larger than the server takes")),
                    ("422", unwritable.clone()),
                ]),
            }),
            "PUT" => changed(
                format!(
                    "Replace a feature of {id}: a property the body leaves out loses its values"
                ),
                format!("replaceFeature_{id}"),
                GEOJSON,
            ),
            "PATCH" => changed(
                format!(
                    "Change a feature of {id}: only the properties the body names (null removes one)"
                ),
                format!("updateFeature_{id}"),
                "application/merge-patch+json",
            ),
            "DELETE" => json!({
                "summary": format!("Delete a feature of {id}"),
                "operationId": format!("deleteFeature_{id}"),
                "parameters": on_one,
                "responses": with(&[
                    ("204", json!({ "description": "Deleted" })),
                    ("200", json!({ "description": "With dry=true: what would be deleted, and what links to it", "content": { JSON: { "schema": dry_run } } })),
                    ("412", error("The feature changed since its ETag was read")),
                ]),
            }),
            // The reads, described above.
            _ => return None,
        })
    };
    // The writes `OPTIONS` allows a writer on the items and on a feature.
    for (path, item) in [
        (format!("/collections/{id}/items"), false),
        (format!("/collections/{id}/items/{{featureId}}"), true),
    ] {
        let Some(ops) = paths.get_mut(&path).and_then(Value::as_object_mut) else {
            continue;
        };
        for method in write::methods(writes, item) {
            if let Some(op) = operation(method) {
                ops.insert(method.to_ascii_lowercase(), op);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A request's map queries take turns past the most allowed at once (#1544): a query waits
    /// for one, then gets 503 when its time runs out or its request stops; work that is no
    /// request's runs at once.
    #[test]
    fn map_queries_take_turns() {
        let turns = QueryTurns::new(1);
        let (stop, _deadline) = crate::stop::Stop::new(None);
        let request = View {
            stop: Some(Arc::clone(&stop)),
            turns: true,
            ..View::default()
        };
        let first = turns.take(&request, None).unwrap();
        assert_eq!(turns.running(), 1);
        // Another thread waits, then gets 503.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let started = std::time::Instant::now();
                let waited = turns
                    .take(&request, Some(Duration::from_millis(100)))
                    .err()
                    .expect("no turn while the first runs");
                assert_eq!((waited.0, waited.1.as_str()), (503, QUERIES_BUSY));
                assert!(started.elapsed() >= Duration::from_millis(100));
            });
        });
        // A warm-up or a facet index build does not wait.
        let background = turns.take(&View::default(), None).unwrap();
        assert_eq!(turns.running(), 1);
        drop(background);
        // A query started inside another on the same thread runs on its turn, and gives back
        // none when it ends.
        {
            let inner = turns
                .take(&request, Some(Duration::from_millis(10)))
                .unwrap();
            assert_eq!(turns.running(), 1);
            drop(inner);
            assert_eq!(turns.running(), 1);
        }
        // A turn given back is the next one's.
        std::thread::scope(|scope| {
            let next = scope.spawn(|| {
                turns
                    .take(&request, Some(Duration::from_secs(10)))
                    .map(|_| ())
            });
            std::thread::sleep(Duration::from_millis(50));
            drop(first);
            next.join().unwrap().unwrap();
        });
        assert_eq!(turns.running(), 0);
    }

    use super::*;

    /// The geometries of a page start from its features in each way, every alternative of a
    /// path too (#732), and an alternative after the first is for the features the ones
    /// before it give no geometry.
    #[test]
    fn a_page_s_geometries_start_from_its_features_in_each_way() {
        use tripletrail::oxigraph;
        let shapes = {
            let ttl = "@prefix sh: <http://www.w3.org/ns/shacl#> . \
                @prefix tts: <http://w3id.org/tripletrail/shapes#> . \
                <s> tts:geometry [ sh:order 0 ; \
                  sh:path [ sh:alternativePath ( ( <g> <w> ) ( <p> <g> <w> ) ) ] ] .";
            let mut g = oxigraph::model::Graph::new();
            for q in oxigraph::io::RdfParser::from_format(oxigraph::io::RdfFormat::Turtle)
                .with_base_iri("http://x/")
                .unwrap()
                .for_slice(ttl.as_bytes())
            {
                g.insert(&oxigraph::model::Triple::from(q.unwrap()));
            }
            g
        };
        let ways = crate::geometry_ways::Ways::of(
            &shapes,
            oxigraph::model::NamedNodeRef::new_unchecked("http://x/s").into(),
        )
        .unwrap();
        let values = ["<http://x/a>".to_owned(), "<http://x/b>".to_owned()];
        let query = geometries_query(&ways, &values, false);
        assert_eq!(
            query,
            "SELECT DISTINCT ?f ?w WHERE { VALUES ?f { <http://x/a> <http://x/b> } \
             { ?f <http://x/g>/<http://x/w> ?w . VALUES ?f { <http://x/a> <http://x/b> } } UNION \
             { ?f <http://x/p>/<http://x/g>/<http://x/w> ?w . FILTER NOT EXISTS { ?f <http://x/g>/<http://x/w> ?w_alt_1_0 . } VALUES ?f { <http://x/a> <http://x/b> } } }"
        );
        assert!(
            spargebra::SparqlParser::new().parse_query(&query).is_ok(),
            "{query}"
        );
        let all = geometries_query(&ways, &values, true);
        assert_eq!(
            all.matches("VALUES ?f { <http://x/a> <http://x/b> }")
                .count(),
            3,
            "{all}"
        );
    }

    /// The OGC API's collections, counts and extents are their dataset's (#584): another
    /// dataset's requests leave them alone, and deleting the dataset frees them with it.
    #[test]
    fn the_ogc_caches_are_their_datasets() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = || {
            let engine = Engine::new_tripletrail();
            engine
                .load(
                    RdfFormat::Turtle,
                    "@prefix ex: <http://example.com/> .\n\
                     @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                     ex:a a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral ] .\n\
                     ex:b a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.9)\"^^geo:wktLiteral ] .\n"
                        .as_bytes(),
                )
                .unwrap();
            engine
        };
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![("one".to_owned(), engine()), ("two".to_owned(), engine())],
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
        let entry = |name: &str| Arc::clone(&state.registry.read().unwrap().datasets[name]);
        let (one, two) = (entry("one"), entry("two"));
        let before = two.map.ogc.bytes();
        let r = ureq::get(&format!("{base}/one/ogc/collections/Station/items"))
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        let body: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        assert_eq!(body["numberMatched"], 2, "{body}");
        assert!(one.map.ogc.bytes() > 0);
        assert!(
            !lock(&one.map.ogc.collections).is_empty(),
            "the collections are kept"
        );
        assert_eq!(
            two.map.ogc.bytes(),
            before,
            "the other dataset's caches moved"
        );
        let collections = lock(&one.map.ogc.collections)
            .values()
            .map(|(_, c)| Arc::downgrade(c))
            .next()
            .unwrap();
        let kept = Arc::downgrade(&one);
        drop(one);
        let r = ureq::delete(&format!("{base}/$/datasets/one"))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        // Once the requests and background work that held the entry are over.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while kept.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the entry is still held"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            collections.upgrade().is_none(),
            "the collections outlived their dataset"
        );
    }

    #[test]
    fn bbox_as_wkt() {
        assert_eq!(
            bbox("1,2,3,4", OutCrs::Crs84).unwrap(),
            "POLYGON((1 2, 3 2, 3 4, 1 4, 1 2))"
        );
        assert_eq!(
            bbox("1,2,0,3,4,9", OutCrs::Crs84).unwrap(),
            "POLYGON((1 2, 3 2, 3 4, 1 4, 1 2))"
        );
        assert!(
            bbox("170,0,-170,1", OutCrs::Crs84)
                .unwrap()
                .starts_with("MULTIPOLYGON")
        );
        assert!(bbox("1,2,3", OutCrs::Crs84).is_err());
        assert!(bbox("1,4,3,2", OutCrs::Crs84).is_err());
        assert!(bbox("a,b,c,d", OutCrs::Crs84).is_err());
    }

    #[test]
    fn other_crss() {
        // EPSG:4326 boxes and points are latitude first.
        assert_eq!(
            bbox("2,1,4,3", OutCrs::Epsg4326).unwrap(),
            "POLYGON((1 2, 3 2, 3 4, 1 4, 1 2))"
        );
        let mut g = json!({ "type": "LineString", "coordinates": [[1.0, 2.0], [3.0, 4.0]] });
        reproject(&mut g, OutCrs::Epsg4326);
        assert_eq!(g["coordinates"], json!([[2.0, 1.0], [4.0, 3.0]]));
        // Web Mercator, both ways.
        let (x, y) = OutCrs::WebMercator.project(10.75, 59.91);
        assert!((x - 1_196_684.526).abs() < 0.01 && (y - 8_379_727.582).abs() < 0.01);
        let (lon, lat) = OutCrs::WebMercator.unproject(x, y);
        assert!((lon - 10.75).abs() < 1e-9 && (lat - 59.91).abs() < 1e-9);
        let mut c = json!({ "type": "GeometryCollection", "geometries": [
            { "type": "Point", "coordinates": [0.0, 0.0] } ] });
        reproject(&mut c, OutCrs::WebMercator);
        assert_eq!(c["geometries"][0]["coordinates"], json!([0.0, 0.0]));
        assert!(bbox("2000000,0,1000000,1", OutCrs::WebMercator).is_err());
    }

    #[test]
    fn percent_round_trip() {
        let iri = "http://example.com/a b#c/d?e";
        assert_eq!(percent_decode(&percent_encode(iri)).unwrap(), iri);
        assert!(percent_decode("%zz").is_none());
    }

    #[test]
    fn a_name_from_an_iri_is_decoded_when_it_can_be() {
        let name = |local: &str| shown_name(&format!("http://example.org/ns#{local}"));
        assert_eq!(name("In%20dienst"), "In dienst");
        assert_eq!(name("Vermogen%20%28kW%29"), "Vermogen (kW)");
        for as_is in ["label", "100%", "a%2", "a%zz", "a%FF", "a%0Ab", "%20"] {
            assert_eq!(name(as_is), as_is);
        }
    }
}
