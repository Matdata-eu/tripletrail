//! The geometry columns of a CSV import (#1496): a record's geometry from a latitude and a
//! longitude, from an X and a Y in a CRS, or from WKT.
//!
//! ```json
//! "geometry": { "lat": "Lat", "lon": "Lon" }
//! "geometry": { "x": "X", "y": "Y", "crs": "EPSG:31370" }
//! "geometry": { "wkt": "Geometry", "crs": "EPSG:31370" }
//! ```
//!
//! Latitude and longitude are WGS 84 degrees. X and Y are the CRS's easting and northing (or
//! longitude and latitude, whatever the CRS's axis order). WKT is in `crs` (WGS 84 without
//! one), X first as X and Y are (longitude first in EPSG:4326 too), unless a cell starts with
//! its own `<crs IRI>`: then it is a `geo:wktLiteral`, in that CRS's axis order. A number may have a decimal comma. A row whose cells are all empty
//! leaves the geometry as it is; a value that cannot be read, or a point outside the CRS's area
//! of use, rejects the row.

use crate::HttpError;
use serde_json::Value;
use tripletrail::geo::{Crs, Geom};
use tripletrail::oxigraph::model::{Literal, NamedNode, Term};

/// The CRS IRI of WGS 84 longitude and latitude.
const CRS84: &str = "http://www.opengis.net/def/crs/OGC/1.3/CRS84";

/// How a CSV's columns make a geometry.
pub(super) struct Columns {
    form: Form,
}

enum Form {
    LatLon { lat: usize, lon: usize },
    Xy { x: usize, y: usize, crs: Known },
    Wkt { wkt: usize, crs: Option<Known> },
}

/// A CRS that can be transformed, with the name a message gives it and its area of use.
#[derive(Clone)]
struct Known {
    crs: Crs,
    iri: String,
    name: String,
    /// West, south, east, north in degrees, when it is known.
    area: Option<[f64; 4]>,
}

const SHAPE: &str = "geometry is {\"lat\": …, \"lon\": …}, {\"x\": …, \"y\": …, \"crs\": …} or {\"wkt\": …, \"crs\": …}, each naming columns of the CSV (crs is a code such as EPSG:31370)";

impl Columns {
    /// The columns `spec` (the request's `geometry`) names, or `None` without one.
    pub(super) fn read(
        spec: Option<&Value>,
        headers: &[String],
    ) -> Result<Option<Self>, HttpError> {
        let spec = match spec {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Object(o)) => o,
            Some(_) => return Err(HttpError::bad_request(SHAPE)),
        };
        let has = |k: &str| spec.contains_key(k);
        let allowed: &[&str] = if has("lat") || has("lon") {
            &["lat", "lon"]
        } else if has("x") || has("y") {
            &["x", "y", "crs"]
        } else if has("wkt") {
            &["wkt", "crs"]
        } else {
            return Err(HttpError::bad_request(SHAPE));
        };
        if let Some(k) = spec.keys().find(|k| !allowed.contains(&k.as_str())) {
            return Err(HttpError::bad_request(format!(
                "geometry has {k} too: {SHAPE}"
            )));
        }
        let column = |k: &str| -> Result<usize, HttpError> {
            let name = spec.get(k).and_then(Value::as_str).ok_or_else(|| {
                HttpError::bad_request(format!("geometry needs {k}, a column of the CSV: {SHAPE}"))
            })?;
            headers.iter().position(|h| h == name).ok_or_else(|| {
                HttpError::bad_request(format!(
                    "geometry's {k} names {name}, which is no column of the CSV"
                ))
            })
        };
        let crs = |required: bool| -> Result<Option<Known>, HttpError> {
            match spec.get("crs") {
                None | Some(Value::Null) if !required => Ok(None),
                Some(Value::String(code)) => known(code).map(Some).ok_or_else(|| {
                    HttpError::bad_request(format!(
                        "geometry's crs {code} is no CRS TripleTrail can transform: give an EPSG code such as EPSG:31370"
                    ))
                }),
                _ => Err(HttpError::bad_request(format!(
                    "geometry needs crs, the code of the CRS of X and Y (such as EPSG:31370): {SHAPE}"
                ))),
            }
        };
        let form = if allowed[0] == "lat" {
            Form::LatLon {
                lat: column("lat")?,
                lon: column("lon")?,
            }
        } else if allowed[0] == "x" {
            Form::Xy {
                x: column("x")?,
                y: column("y")?,
                crs: crs(true)?.unwrap_or_else(wgs84),
            }
        } else {
            Form::Wkt {
                wkt: column("wkt")?,
                crs: crs(false)?,
            }
        };
        Ok(Some(Columns { form }))
    }

    /// The columns it reads, by their place.
    pub(super) fn columns(&self) -> Vec<usize> {
        match &self.form {
            Form::LatLon { lat, lon } => vec![*lat, *lon],
            Form::Xy { x, y, .. } => vec![*x, *y],
            Form::Wkt { wkt, .. } => vec![*wkt],
        }
    }

    /// A row's geometry, in the CRS it is given in, and as WKT in WGS 84 longitude and latitude
    /// (what the report shows); `None` when its cells are empty; why it cannot be read.
    pub(super) fn geometry(
        &self,
        row: &[String],
        headers: &[String],
    ) -> Result<Option<(Geom, String)>, (String, String)> {
        let cell = |c: usize| row[c].trim();
        let number = |c: usize| -> Result<f64, (String, String)> {
            let v = cell(c);
            let text = if v.contains('.') {
                v.to_owned()
            } else {
                v.replacen(',', ".", 1)
            };
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| (v.to_owned(), format!("{} {v} is no number", headers[c])))
        };
        let both = |a: usize, b: usize| -> Result<Option<(f64, f64)>, (String, String)> {
            match (cell(a).is_empty(), cell(b).is_empty()) {
                (true, true) => Ok(None),
                (false, true) | (true, false) => {
                    let (given, empty) = if cell(a).is_empty() { (b, a) } else { (a, b) };
                    Err((
                        cell(given).to_owned(),
                        format!(
                            "{} is given but {} is empty",
                            headers[given], headers[empty]
                        ),
                    ))
                }
                (false, false) => Ok(Some((number(a)?, number(b)?))),
            }
        };
        let (geom, known) = match &self.form {
            Form::LatLon { lat, lon } => {
                let Some((la, lo)) = both(*lat, *lon)? else {
                    return Ok(None);
                };
                if !(-90.0..=90.0).contains(&la) {
                    return Err((
                        cell(*lat).to_owned(),
                        format!("{} {} is not between -90 and 90", headers[*lat], cell(*lat)),
                    ));
                }
                if !(-180.0..=180.0).contains(&lo) {
                    return Err((
                        cell(*lon).to_owned(),
                        format!(
                            "{} {} is not between -180 and 180",
                            headers[*lon],
                            cell(*lon)
                        ),
                    ));
                }
                let point = geo::Point::new(lo, la).into();
                (Geom::new(point, Crs::Crs84), wgs84())
            }
            Form::Xy { x, y, crs } => {
                let Some((xv, yv)) = both(*x, *y)? else {
                    return Ok(None);
                };
                let point = geo::Point::new(xv, yv).into();
                (Geom::new(point, crs.crs.clone()), crs.clone())
            }
            Form::Wkt { wkt, crs } => {
                let v = cell(*wkt);
                if v.is_empty() {
                    return Ok(None);
                }
                let (own, text) = match v.strip_prefix('<').and_then(|r| r.split_once('>')) {
                    Some((iri, rest)) => (Some(iri), rest.trim()),
                    None => (None, v),
                };
                let known = match (own, crs) {
                    (Some(iri), _) => known(iri).ok_or_else(|| {
                        (
                            v.to_owned(),
                            format!("<{iri}> is no CRS TripleTrail can transform"),
                        )
                    })?,
                    (None, Some(k)) => k.clone(),
                    (None, None) => wgs84(),
                };
                // The mapping's CRS reads X (longitude) first, as X and Y do and as spreadsheets
                // and GIS exports write WKT; only a cell's own <CRS IRI> keeps the order of a
                // geo:wktLiteral (latitude first in EPSG:4326). A geographic CRS keeps its
                // coordinates longitude first, so the text is read as CRS84 and labelled.
                let lat_first = own.is_none() && known.crs.is_lat_lon();
                let read_as = if lat_first { CRS84 } else { known.iri.as_str() };
                let literal = Term::Literal(Literal::new_typed_literal(
                    format!("<{read_as}> {text}"),
                    tripletrail::geo::WKT_LITERAL,
                ));
                let geom =
                    tripletrail::geo::parse_wkt_literal_uncached(&literal).ok_or_else(|| {
                        (
                            v.to_owned(),
                            format!("{} cannot be read as WKT: {}", headers[*wkt], short(v)),
                        )
                    })?;
                let mut geom = (*geom).clone();
                if lat_first {
                    geom.crs = known.crs.clone();
                }
                (geom, known)
            }
        };
        let lon_lat = lon_lat_of(&geom, &known).map_err(|why| {
            let given = self
                .columns()
                .iter()
                .map(|c| cell(*c))
                .collect::<Vec<_>>()
                .join(" ");
            let message = format!("{given} {why}");
            (given, message)
        })?;
        // To about a centimetre, as the OGC API's features give it.
        let rounded = geo::MapCoords::map_coords(&lon_lat.geometry, |c| geo::Coord {
            x: (c.x * 1e7).round() / 1e7,
            y: (c.y * 1e7).round() / 1e7,
        });
        let wkt = tripletrail::geo::geom_literal(&Geom::new(rounded, Crs::Crs84));
        let wkt = match &wkt {
            Term::Literal(l) => l.value().to_owned(),
            other => other.to_string(),
        };
        Ok(Some((geom, wkt)))
    }
}

/// `g`, in the CRS `known`, in WGS 84; or why its coordinates can't be of that CRS.
fn lon_lat_of(g: &Geom, known: &Known) -> Result<Geom, String> {
    let lon_lat = tripletrail::geo::transform_geom(g, &Crs::Crs84)
        .filter(on_the_globe)
        .ok_or_else(|| format!("cannot be brought from {} to WGS 84", known.name))?;
    match known.area {
        Some(area) if !within(&lon_lat, area) => {
            Err(format!("lies outside the area of {}", known.name))
        }
        _ => Ok(lon_lat),
    }
}

/// Why `g`, whose coordinates a client gave in its CRS, can't be there (#2220); `None` when it
/// can.
pub(crate) fn misplaced(g: &Geom) -> Option<String> {
    match known(g.crs.iri()) {
        Some(known) => lon_lat_of(g, &known).err(),
        None => Some(format!("is in <{}>, which is not known", g.crs.iri())),
    }
}

/// WGS 84 longitude and latitude.
fn wgs84() -> Known {
    Known {
        crs: Crs::Crs84,
        iri: CRS84.to_owned(),
        name: "WGS 84".to_owned(),
        area: None,
    }
}

/// The CRS a code names (`EPSG:31370`, `31370`, a CRS IRI or URN), when TripleTrail can
/// transform it.
fn known(code: &str) -> Option<Known> {
    let code = code.trim();
    let listed = tripletrail::geo::srs::lookup(code);
    let iri = match &listed {
        Some(s) => s.iri(),
        None => {
            let number = code
                .strip_prefix("EPSG:")
                .or_else(|| code.strip_prefix("epsg:"))
                .unwrap_or(code);
            if number.chars().all(|c| c.is_ascii_digit()) && !number.is_empty() {
                format!("http://www.opengis.net/def/crs/EPSG/0/{number}")
            } else {
                code.to_owned()
            }
        }
    };
    let crs = tripletrail::geo::crs_arg(&Term::NamedNode(NamedNode::new(iri.as_str()).ok()?))?;
    if !tripletrail::geo::is_supported_crs(&crs) {
        return None;
    }
    let name = match &listed {
        Some(s) if s.auth_name == "OGC" => "WGS 84".to_owned(),
        Some(s) => format!("{}:{} ({})", s.auth_name, s.auth_srid, s.srname),
        None => iri
            .strip_prefix("http://www.opengis.net/def/crs/EPSG/0/")
            .map_or_else(|| format!("<{iri}>"), |n| format!("EPSG:{n}")),
    };
    // The whole globe is no area to check.
    let area = listed
        .map(|s| s.area)
        .filter(|a| a[2] - a[0] < 359.0 || a[3] - a[1] < 179.0);
    Some(Known {
        crs,
        iri,
        name,
        area,
    })
}

/// The name a message gives `crs`.
pub(super) fn crs_name(crs: &Crs) -> String {
    known(crs.iri()).map_or_else(|| format!("<{}>", crs.iri()), |k| k.name)
}

/// Every coordinate of `g` (WGS 84) is a longitude and latitude.
fn on_the_globe(g: &Geom) -> bool {
    use geo::CoordsIter;
    g.geometry.coords_iter().all(|c| {
        c.x.is_finite()
            && c.y.is_finite()
            && (-180.0..=180.0).contains(&c.x)
            && (-90.0..=90.0).contains(&c.y)
    })
}

/// Every coordinate of `g` (WGS 84) lies in `area`, give or take a tenth of a degree (the
/// areas of use are rounded).
fn within(g: &Geom, area: [f64; 4]) -> bool {
    use geo::CoordsIter;
    const MARGIN: f64 = 0.1;
    g.geometry.coords_iter().all(|c| {
        c.x >= area[0] - MARGIN
            && c.x <= area[2] + MARGIN
            && c.y >= area[1] - MARGIN
            && c.y <= area[3] + MARGIN
    })
}

/// A cell, cut to 60 characters for a message.
fn short(v: &str) -> String {
    if v.chars().count() <= 60 {
        v.to_owned()
    } else {
        format!("{}…", v.chars().take(60).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn headers() -> Vec<String> {
        ["Name", "Lat", "Lon", "X", "Y", "WKT"]
            .map(String::from)
            .to_vec()
    }

    fn row(cells: [&str; 6]) -> Vec<String> {
        cells.map(String::from).to_vec()
    }

    #[test]
    fn lat_and_lon_make_a_point_with_a_decimal_comma_too() {
        let c = Columns::read(Some(&json!({"lat": "Lat", "lon": "Lon"})), &headers())
            .unwrap()
            .unwrap();
        let (_, wkt) = c
            .geometry(&row(["a", "50,845", "4.357", "", "", ""]), &headers())
            .unwrap()
            .unwrap();
        assert_eq!(wkt, "POINT(4.357 50.845)");
        assert!(
            c.geometry(&row(["a", "", "", "", "", ""]), &headers())
                .unwrap()
                .is_none()
        );
        let e = c
            .geometry(&row(["a", "95", "4", "", "", ""]), &headers())
            .unwrap_err();
        assert_eq!(e.1, "Lat 95 is not between -90 and 90");
        let e = c
            .geometry(&row(["a", "50", "", "", "", ""]), &headers())
            .unwrap_err();
        assert_eq!(e.1, "Lat is given but Lon is empty");
        let e = c
            .geometry(&row(["a", "fifty", "4", "", "", ""]), &headers())
            .unwrap_err();
        assert_eq!(e.1, "Lat fifty is no number");
    }

    #[test]
    fn x_and_y_in_belgian_lambert_72_come_to_brussels_and_must_be_in_belgium() {
        let c = Columns::read(
            Some(&json!({"x": "X", "y": "Y", "crs": "EPSG:31370"})),
            &headers(),
        )
        .unwrap()
        .unwrap();
        let (g, wkt) = c
            .geometry(&row(["a", "", "", "149000", "170000", ""]), &headers())
            .unwrap()
            .unwrap();
        assert!(
            matches!(&g.crs, Crs::Other(iri) if iri.ends_with("/31370")),
            "{:?}",
            g.crs
        );
        assert!(wkt.starts_with("POINT(4.3"), "{wkt}");
        let e = c
            .geometry(&row(["a", "", "", "4.35", "50.85", ""]), &headers())
            .unwrap_err();
        assert!(e.1.contains("outside the area of EPSG:31370"), "{}", e.1);
        let Err(e) = Columns::read(
            Some(&json!({"x": "X", "y": "Y", "crs": "EPSG:99999"})),
            &headers(),
        ) else {
            panic!("an unknown code");
        };
        assert!(e.1.contains("no CRS TripleTrail can transform"), "{}", e.1);
        let Err(e) = Columns::read(Some(&json!({"x": "X", "y": "Y"})), &headers()) else {
            panic!("no crs");
        };
        assert!(e.1.contains("needs crs"), "{}", e.1);
    }

    #[test]
    fn wkt_is_read_in_its_crs_or_the_mapping_s_or_wgs_84() {
        let plain = Columns::read(Some(&json!({"wkt": "WKT"})), &headers())
            .unwrap()
            .unwrap();
        let (_, wkt) = plain
            .geometry(
                &row(["a", "", "", "", "", "LINESTRING(4 50, 5 51)"]),
                &headers(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(wkt, "LINESTRING(4 50,5 51)");
        let own = "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)";
        let (g, _) = plain
            .geometry(&row(["a", "", "", "", "", own]), &headers())
            .unwrap()
            .unwrap();
        assert!(matches!(&g.crs, Crs::Other(iri) if iri.ends_with("/31370")));
        let e = plain
            .geometry(&row(["a", "", "", "", "", "POINT(4 x)"]), &headers())
            .unwrap_err();
        assert_eq!(e.1, "WKT cannot be read as WKT: POINT(4 x)");
        // EPSG:4326 in the mapping reads longitude first, as X and Y do; a cell's own IRI
        // keeps the literal's order, latitude first.
        let wgs = Columns::read(Some(&json!({"wkt": "WKT", "crs": "EPSG:4326"})), &headers())
            .unwrap()
            .unwrap();
        let (g, wkt) = wgs
            .geometry(&row(["a", "", "", "", "", "POINT(4.35 50.85)"]), &headers())
            .unwrap()
            .unwrap();
        assert_eq!(wkt, "POINT(4.35 50.85)");
        assert_eq!(g.crs, Crs::Epsg4326);
        let own = "<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(50.85 4.35)";
        let (_, wkt) = wgs
            .geometry(&row(["a", "", "", "", "", own]), &headers())
            .unwrap()
            .unwrap();
        assert_eq!(wkt, "POINT(4.35 50.85)");
        let xy = Columns::read(
            Some(&json!({"x": "X", "y": "Y", "crs": "EPSG:4326"})),
            &headers(),
        )
        .unwrap()
        .unwrap();
        let (_, wkt) = xy
            .geometry(&row(["a", "", "", "4.35", "50.85", ""]), &headers())
            .unwrap()
            .unwrap();
        assert_eq!(wkt, "POINT(4.35 50.85)");
        let lambert = Columns::read(Some(&json!({"wkt": "WKT", "crs": "31370"})), &headers())
            .unwrap()
            .unwrap();
        assert!(
            lambert
                .geometry(
                    &row(["a", "", "", "", "", "POINT(149000 170000)"]),
                    &headers()
                )
                .is_ok()
        );
    }

    #[test]
    fn a_geometry_spec_must_be_one_form_of_columns_of_the_csv() {
        for spec in [
            json!("Lat"),
            json!({"lat": "Lat"}),
            json!({"lat": "Lat", "lon": "Nope"}),
            json!({"lat": "Lat", "lon": "Lon", "crs": "EPSG:4326"}),
            json!({"point": "X"}),
        ] {
            assert!(Columns::read(Some(&spec), &headers()).is_err(), "{spec}");
        }
    }
}
