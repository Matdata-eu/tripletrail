//! The CRS that a file says its coordinates are in: the WKT of a Shapefile's `.prj`, or the name
//! in a GeoJSON file's `crs`. Such files write x (easting, longitude) before y whatever the axis
//! order of the CRS is, so longitudes and latitudes are CRS84 here, never EPSG:4326, whose
//! coordinates start with the latitude.
//!
//! A `.prj` names its EPSG code only when it comes from GDAL. That of ArcGIS and QGIS has other
//! names than the EPSG registry, so it is recognised by its definition: the projection, its
//! parameters, the unit, the ellipsoid and the datum all have to be those of a CRS in the
//! registry (`crs-definitions`). Nothing is taken for a CRS that is only close to it.

use crate::crs::{Projection, is_supported, projection};
use crate::literal::Crs;
use std::sync::Mutex;

const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0/";

/// The CRS of a `.prj` file. The error is the name the file gives a CRS that is not recognised,
/// or that no coordinates can be converted from.
pub fn crs_of_prj(text: &str) -> Result<Crs, String> {
    // Queries that read a file many times: the search of the registry takes a while.
    static LAST: Mutex<Option<(String, Result<Crs, String>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((of, crs)) = &*last
        && of == text
    {
        return crs.clone();
    }
    let crs = recognised(text);
    *last = Some((text.to_owned(), crs.clone()));
    crs
}

fn recognised(text: &str) -> Result<Crs, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let Some(root) = Node::parse(text) else {
        return Err(text.chars().take(60).collect());
    };
    let name = root.name().unwrap_or(&root.keyword).to_owned();
    let Some(node) = root.horizontal() else {
        return Err(name);
    };
    if let Some(code) = node.epsg() {
        return by_code(code).ok_or(name);
    }
    by_definition(node).ok_or(name)
}

/// The CRS of the name in a GeoJSON file's `crs`: `urn:ogc:def:crs:EPSG::31370`, `EPSG:31370`,
/// `http://www.opengis.net/def/crs/EPSG/0/31370` or `urn:ogc:def:crs:OGC:1.3:CRS84`. The error
/// is the name.
pub fn crs_of_name(name: &str) -> Result<Crs, String> {
    let lower = name.trim().to_ascii_lowercase();
    let rest = [
        "urn:ogc:def:crs:",
        "urn:x-ogc:def:crs:",
        "http://www.opengis.net/def/crs/",
        "https://www.opengis.net/def/crs/",
    ]
    .iter()
    .find_map(|p| lower.strip_prefix(p))
    .unwrap_or(&lower);
    let mut parts = rest.split([':', '/']);
    let crs = match (parts.next(), parts.next_back()) {
        (Some("epsg"), Some(code)) => code.parse().ok().and_then(by_code),
        (Some("ogc"), Some("crs84" | "crs84h")) | (Some("crs84"), None) => Some(Crs::Crs84),
        _ => None,
    };
    crs.ok_or_else(|| name.trim().to_owned())
}

/// The CRS of an EPSG code, if its coordinates can be converted. Longitudes and latitudes that
/// agree with WGS 84 to a metre or two (ETRS89, NAD83, GDA94) are CRS84: no shift is applied to
/// the projected CRSs on those datums either.
fn by_code(code: u32) -> Option<Crs> {
    let crs = Crs::from_iri(&format!("{EPSG}{code}"));
    if crs.is_geographic() || code == 4979 {
        return Some(Crs::Crs84);
    }
    if is_supported(&crs) {
        return Some(crs);
    }
    let def = crs_definitions::from_code(u16::try_from(code).ok()?)?;
    near_wgs84(def.proj4).then_some(Crs::Crs84)
}

/// Whether a PROJ.4 text is that of longitudes and latitudes that are WGS 84's to a metre or two.
fn near_wgs84(proj4: &str) -> bool {
    let param = |name: &str| {
        proj4
            .split_whitespace()
            .find_map(|w| w.strip_prefix(name)?.strip_prefix('='))
    };
    if param("+proj") != Some("longlat") || param("+pm").is_some() || param("+axis").is_some() {
        return false;
    }
    if let Some(datum) = param("+datum") {
        return matches!(datum, "WGS84" | "NAD83");
    }
    let small = |shift: &str| {
        shift.split(',').enumerate().all(|(i, v)| {
            // Metres, then seconds of arc (0.03" is a metre), then millionths.
            let most = if i < 3 { 2.0 } else { 0.05 };
            v.parse::<f64>().is_ok_and(|v| v.abs() <= most)
        })
    };
    matches!(param("+ellps"), Some("GRS80" | "WGS84")) && param("+towgs84").is_none_or(small)
}

// --- Well-known text ---------------------------------------------------------------------

/// `KEYWORD[…]`, in WKT 1 or 2.
struct Node {
    keyword: String,
    texts: Vec<String>,
    numbers: Vec<f64>,
    nodes: Vec<Node>,
}

/// How deeply nodes may nest; a CRS needs six levels.
const MAX_DEPTH: usize = 32;

impl Node {
    fn parse(text: &str) -> Option<Self> {
        Self::read(&mut text.trim_start(), 0)
    }

    fn read(rest: &mut &str, depth: usize) -> Option<Self> {
        if depth > MAX_DEPTH {
            return None;
        }
        let open = rest.find(['[', '('])?;
        let mut node = Self {
            keyword: rest[..open].trim().to_ascii_uppercase(),
            texts: Vec::new(),
            numbers: Vec::new(),
            nodes: Vec::new(),
        };
        *rest = &rest[open + 1..];
        loop {
            *rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
            if let Some(after) = rest.strip_prefix([']', ')']) {
                *rest = after;
                return Some(node);
            }
            if let Some(quoted) = rest.strip_prefix('"') {
                let end = quoted.find('"')?;
                node.texts.push(quoted[..end].to_owned());
                *rest = &quoted[end + 1..];
                continue;
            }
            let end = rest.find([',', '[', '(', ']', ')'])?;
            if rest[end..].starts_with(['[', '(']) {
                node.nodes.push(Self::read(rest, depth + 1)?);
            } else {
                // A word, such as an axis's direction, says nothing that is needed.
                node.numbers.extend(rest[..end].trim().parse::<f64>());
                *rest = &rest[end..];
            }
        }
    }

    fn name(&self) -> Option<&str> {
        self.texts.first().map(String::as_str)
    }

    fn child(&self, keywords: &[&str]) -> Option<&Self> {
        self.nodes
            .iter()
            .find(|n| keywords.contains(&n.keyword.as_str()))
    }

    /// The CRS itself, or the one without the heights in a compound CRS.
    fn horizontal(&self) -> Option<&Self> {
        match self.keyword.as_str() {
            "PROJCS" | "GEOGCS" | "PROJCRS" | "GEOGCRS" | "GEODCRS" | "PROJECTEDCRS"
            | "GEOGRAPHICCRS" => Some(self),
            "COMPD_CS" | "COMPOUNDCRS" | "BOUNDCRS" | "SOURCECRS" => {
                self.nodes.iter().find_map(Self::horizontal)
            }
            _ => None,
        }
    }

    /// The EPSG code of this node: `AUTHORITY["EPSG","31370"]` or `ID["EPSG",31370]`.
    fn epsg(&self) -> Option<u32> {
        let id = self.child(&["AUTHORITY", "ID"])?;
        if !id.name()?.eq_ignore_ascii_case("EPSG") {
            return None;
        }
        match id.texts.get(1) {
            Some(code) => code.trim().parse().ok(),
            None => id.numbers.first().map(|n| *n as u32),
        }
    }
}

// --- By definition -----------------------------------------------------------------------

/// What makes a CRS the one it is, under one name each.
struct Definition {
    /// The projection's method, empty for longitudes and latitudes.
    method: String,
    /// The parameters that are not at their default, by name.
    parameters: Vec<(String, f64)>,
    /// The size of the unit, in metres or radians.
    unit: f64,
    /// The equatorial radius and the inverse flattening.
    ellipsoid: (f64, f64),
    datum: String,
    meridian: f64,
}

impl Definition {
    /// The definition that a WKT 1 node gives.
    fn of(node: &Node) -> Option<Self> {
        let geographic = match node.keyword.as_str() {
            "GEOGCS" => node,
            _ => node.child(&["GEOGCS"])?,
        };
        let datum = geographic.child(&["DATUM"])?;
        let ellipsoid = &datum.child(&["SPHEROID"])?.numbers;
        let mut method = match node.child(&["PROJECTION"]) {
            Some(p) => p.name()?.to_ascii_lowercase(),
            None if node.keyword == "GEOGCS" => String::new(),
            None => return None,
        };
        let mut parameters: Vec<(String, f64)> = Vec::new();
        for p in node.nodes.iter().filter(|n| n.keyword == "PARAMETER") {
            let name = match p.name()?.to_ascii_lowercase().as_str() {
                "latitude_of_center" => "latitude_of_origin".to_owned(),
                "longitude_of_center" | "longitude_of_origin" => "central_meridian".to_owned(),
                name => name.to_owned(),
            };
            parameters.push((name, *p.numbers.first()?));
        }
        let at = |name: &str| parameters.iter().position(|(n, _)| n == name);
        // ArcGIS's names of the methods, and its cone with one parallel, which it gives twice.
        match method.as_str() {
            "gauss_kruger" => method = "transverse_mercator".to_owned(),
            "double_stereographic" => method = "oblique_stereographic".to_owned(),
            "albers" => method = "albers_conic_equal_area".to_owned(),
            "lambert_conformal_conic" if at("standard_parallel_2").is_some() => {
                method.push_str("_2sp");
            }
            "lambert_conformal_conic" => {
                let (parallel, origin) = (at("standard_parallel_1")?, at("latitude_of_origin")?);
                if parameters[parallel].1 != parameters[origin].1 {
                    return None;
                }
                parameters.remove(parallel);
                method.push_str("_1sp");
            }
            // Mercator by the parallel that is true to scale: the equator is a scale of 1.
            "mercator" => {
                method = if parameters[at("standard_parallel_1")?].1 == 0.0 {
                    "mercator_1sp".to_owned()
                } else {
                    "mercator_2sp".to_owned()
                };
            }
            "stereographic_north_pole" | "stereographic_south_pole" => {
                let parallel = at("standard_parallel_1")?;
                parameters[parallel].0 = "latitude_of_origin".to_owned();
                method = "polar_stereographic".to_owned();
            }
            // The registry says that the grid has the angle of the line, ArcGIS doesn't.
            "hotine_oblique_mercator_azimuth_center" => {
                if let (Some(line), Some(grid)) = (at("azimuth"), at("rectified_grid_angle"))
                    && parameters[line].1 == parameters[grid].1
                {
                    parameters.remove(grid);
                }
            }
            // Coordinates to the east and the north; without these three, or with others, they
            // are to the south and the west.
            "krovak" if at("x_scale").is_some() => {
                let is = |name: &str, v: f64| at(name).is_some_and(|i| parameters[i].1 == v);
                if !(is("x_scale", -1.0) && is("y_scale", 1.0) && is("xy_plane_rotation", 90.0)) {
                    return None;
                }
                parameters.retain(|(n, _)| {
                    !matches!(n.as_str(), "x_scale" | "y_scale" | "xy_plane_rotation")
                });
            }
            _ => {}
        }
        // The two parallels of a cone, in either order.
        let at = |name: &str| parameters.iter().position(|(n, _)| n == name);
        if let (Some(a), Some(b)) = (at("standard_parallel_1"), at("standard_parallel_2"))
            && parameters[a].1 < parameters[b].1
        {
            let first = parameters[a].1;
            parameters[a].1 = parameters[b].1;
            parameters[b].1 = first;
        }
        parameters.retain(|(n, v)| *v != if n == "scale_factor" { 1.0 } else { 0.0 });
        parameters.sort_by(|a, b| a.0.cmp(&b.0));
        Some(Self {
            method,
            parameters,
            unit: *node.child(&["UNIT"])?.numbers.first()?,
            ellipsoid: (*ellipsoid.first()?, *ellipsoid.get(1)?),
            datum: datum_name(datum.name()?),
            meridian: match geographic.child(&["PRIMEM"]) {
                Some(p) => *p.numbers.first()?,
                None => 0.0,
            },
        })
    }

    /// Whether the two place coordinates within about a centimetre of each other.
    fn same(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64, most: f64| (a - b).abs() <= most;
        self.method == other.method
            && self.datum == other.datum
            && near(self.ellipsoid.0, other.ellipsoid.0, 1e-3)
            && near(self.ellipsoid.1, other.ellipsoid.1, 1e-5)
            && near(self.unit, other.unit, 1e-9)
            && near(self.meridian, other.meridian, 1e-7)
            && self.parameters.len() == other.parameters.len()
            && self
                .parameters
                .iter()
                .zip(&other.parameters)
                .all(|((a, v), (b, w))| {
                    let most = match a.as_str() {
                        "false_easting" | "false_northing" => 1e-3,
                        "scale_factor" => 1e-9,
                        _ => 1e-7,
                    };
                    a == b && near(*v, *w, most)
                })
    }
}

/// One name for a datum that the EPSG registry, GDAL and ArcGIS (`D_…`) name differently.
fn datum_name(name: &str) -> String {
    let name = name.strip_prefix("D_").unwrap_or(name).to_ascii_lowercase();
    let name: String = name
        .chars()
        // CH1903 and CH1903+ are two.
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+')
        .collect();
    let name = name.replace("datum", "").replace("ensemble", "");
    match DATUMS.iter().find(|(other, _)| *other == name) {
        Some((_, registry)) => (*registry).to_owned(),
        None => name,
    }
}

/// Names of datums, as [`datum_name`] leaves them, and those of the same datum in the registry.
const DATUMS: &[(&str, &str)] = &[
    ("australian1966", "australiangeodetic1966"),
    ("australian1984", "australiangeodetic1984"),
    ("bd72", "reseaunationalbelge1972"),
    ("belge1950", "reseaunationalbelge1950"),
    ("belge1972", "reseaunationalbelge1972"),
    ("bogota", "bogota1975"),
    ("etrf2000poland", "europeanterrestrialreferencesystem1989"),
    ("etrs1989", "europeanterrestrialreferencesystem1989"),
    ("etrs89", "europeanterrestrialreferencesystem1989"),
    ("eureffin", "europeanterrestrialreferencesystem1989"),
    ("european1950ed77", "european19501977"),
    ("gda1994", "geocentricofaustralia1994"),
    ("gda2020", "geocentricofaustralia2020"),
    ("gdm2000", "geodeticofmalaysia2000"),
    ("ggrs1987", "greekgeodeticreferencesystem1987"),
    ("hartebeesthoek1994", "hartebeesthoek94"),
    ("igm1995", "istitutogeograficomilitaire1995"),
    ("israel", "israel1993"),
    ("jgd2000", "japanesegeodetic2000"),
    ("jgd2011", "japanesegeodetic2011"),
    ("kkj", "kartastokoordinaattijarjestelma1966"),
    ("koreageodetic2002", "geocentricofkorea"),
    ("lithuania1994", "lithuania1994etrs89"),
    ("luxembourgreferenceframe", "luxembourg1930"),
    ("magna", "marcogeocentriconacionaldereferencia"),
    ("mgi", "militargeographischeinstitute"),
    (
        "militargeographischeinstitut",
        "militargeographischeinstitute",
    ),
    (
        "militargeographischesinstitut",
        "militargeographischeinstitute",
    ),
    ("nad1927cgq77", "northamerican1927cgq77"),
    ("nad1927definition1976", "northamerican19271976"),
    ("nad19832011", "nad83nationalspatialreferencesystem2011"),
    (
        "nad1983cors96",
        "nad83continuouslyoperatingreferencestation1996",
    ),
    ("nad1983ma11", "nad83nationalspatialreferencesystemma11"),
    ("nad1983nsrs2007", "nad83nationalspatialreferencesystem2007"),
    ("nad1983pa11", "nad83nationalspatialreferencesystempa11"),
    ("newzealand1949", "newzealandgeodetic1949"),
    (
        "northamerican1983csrs",
        "nad83canadianspatialreferencesystem",
    ),
    ("northamerican1983harn", "nad83highaccuracyreferencenetwork"),
    (
        "nouvelletriangulationfrancaiseparis",
        "nouvelletriangulationfrancaise",
    ),
    ("ntf", "nouvelletriangulationfrancaise"),
    ("nzgd2000", "newzealandgeodetic2000"),
    ("ordnancesurveyofgreatbritain1936", "osgb1936"),
    ("osgb36", "osgb1936"),
    ("posgar1994", "posicionesgeodesicasargentinas1994"),
    ("posgar1998", "posicionesgeodesicasargentinas1998"),
    ("posgar2007", "posicionesgeodesicasargentinas2007"),
    ("potsdam1983", "potsdam83"),
    ("provisionalsamerican1956", "provisionalsouthamerican1956"),
    ("ptra08", "autonomousregionsofportugal2008"),
    ("pulkovo1942adj1958", "pulkovo194258"),
    ("pulkovo1942adj1983", "pulkovo194283"),
    ("rauenberg1983", "rauenberg83"),
    (
        "reseaugeodesiquefrancais1993v1",
        "reseaugeodesiquefrancais1993",
    ),
    ("rgf1993", "reseaugeodesiquefrancais1993"),
    ("rgf93", "reseaugeodesiquefrancais1993"),
    ("rt1990", "riketskoordinatsystem1990"),
    ("rt90", "riketskoordinatsystem1990"),
    (
        "sirgas",
        "sistemadereferenciageocentricoparaamericadelsur1995",
    ),
    (
        "sirgas2000",
        "sistemadereferenciageocentricoparalasamericas2000",
    ),
    ("sjtsk", "systemjednotnetrigonometrickesitekatastralni"),
    (
        "sjtskjtsk03",
        "systemoftheunifiedtrigonometricalcadastralnetworkjtsk03",
    ),
    ("swisstrf1995", "swissterrestrialreferenceframe1995"),
    ("tm75", "geodeticof1965"),
    ("twd1967", "taiwan1967"),
    ("twd1997", "taiwan1997"),
    ("wgs1972be", "wgs1972transitbroadcastephemeris"),
    ("wgs84", "wgs1984"),
    ("worldgeodeticsystem1984", "wgs1984"),
];

/// Web Mercator, which WKT 1 can only tell from the Mercator projection of the ellipsoid by a
/// PROJ.4 text, or by ArcGIS's own method.
fn is_web_mercator(node: &Node, definition: &Definition) -> bool {
    let extension = node
        .child(&["EXTENSION"])
        .is_some_and(|e| e.texts.iter().any(|t| t.contains("+b=6378137 ")));
    (extension || definition.method == "mercator_auxiliary_sphere")
        && definition.parameters.is_empty()
        && definition.datum == "wgs1984"
        && definition.unit == 1.0
}

/// The CRS of the EPSG registry with the definition of `node`.
fn by_definition(node: &Node) -> Option<Crs> {
    let wanted = Definition::of(node)?;
    if is_web_mercator(node, &wanted) {
        return by_code(3857);
    }
    if node.child(&["EXTENSION"]).is_some() {
        return None;
    }
    let mut found: Vec<(bool, bool, u32, Crs)> = Vec::new();
    let national = crate::national::NATIONAL.iter().map(|n| (n.code, n.wkt));
    let registry = (0..=u16::MAX).filter_map(|code| {
        let def = crs_definitions::from_code(code)?;
        Some((u32::from(code), def.wkt))
    });
    for (code, wkt) in national.chain(registry) {
        // Several codes can have one definition: the order of their axes differs, or a newer one
        // replaced another. The one taken is computed here, or else has no remark such as
        // `(N-E)` in its name, or else is the newest.
        if wkt.contains("EXTENSION[") {
            continue;
        }
        // Coordinates to the south or the west, which the parameters don't say.
        if wkt.contains(",SOUTH]") || wkt.contains(",WEST]") {
            continue;
        }
        let same = Node::parse(wkt)
            .and_then(|n| Some((Definition::of(&n)?.same(&wanted), n)))
            .filter(|(same, _)| *same);
        if let Some((_, n)) = same
            && let Some(crs) = by_code(code)
        {
            let own = !matches!(projection(&crs), Some(Projection::Registry(_)));
            let remark = n.name().is_some_and(|n| n.contains('('));
            found.push((!own, remark, code, crs));
        }
    }
    found.sort_by_key(|(own, remark, code, _)| (*own, *remark, std::cmp::Reverse(*code)));
    found.into_iter().next().map(|(_, _, _, crs)| crs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epsg(code: u32) -> Result<Crs, String> {
        Ok(Crs::from_iri(&format!("{EPSG}{code}")))
    }

    #[test]
    fn names_in_geojson() {
        for name in [
            "urn:ogc:def:crs:EPSG::31370",
            "urn:ogc:def:crs:EPSG:9.8:31370",
            "EPSG:31370",
            "epsg:31370",
            "http://www.opengis.net/def/crs/EPSG/0/31370",
        ] {
            assert_eq!(crs_of_name(name), epsg(31370), "{name}");
        }
        for name in [
            "urn:ogc:def:crs:OGC:1.3:CRS84",
            "OGC:CRS84",
            "CRS84",
            "EPSG:4326",
            "urn:ogc:def:crs:EPSG::4326",
            "EPSG:4258",
            "EPSG:4269",
        ] {
            assert_eq!(crs_of_name(name), Ok(Crs::Crs84), "{name}");
        }
        // Belge 1972 as longitudes and latitudes is 100 m off WGS 84; no such code; no code.
        for name in ["EPSG:4313", "EPSG:99999", "EPSG:", "Lambert", ""] {
            assert_eq!(crs_of_name(name), Err(name.to_owned()), "{name}");
        }
    }

    const BELGE: &str = r#"GEOGCS["GCS_Belge_1972",DATUM["D_Belge_1972",SPHEROID["International_1924",6378388.0,297.0]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;
    const ETRS: &str = r#"GEOGCS["GCS_ETRS_1989",DATUM["D_ETRS_1989",SPHEROID["GRS_1980",6378137.0,298.257222101]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;
    const WGS: &str = r#"GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]"#;

    fn projected(name: &str, geographic: &str, method: &str, parameters: &[(&str, f64)]) -> String {
        let parameters: String = parameters
            .iter()
            .map(|(n, v)| format!(r#"PARAMETER["{n}",{v:?}],"#))
            .collect();
        format!(
            r#"PROJCS["{name}",{geographic},PROJECTION["{method}"],{parameters}UNIT["Meter",1.0]]"#
        )
    }

    fn utm(name: &str, geographic: &str, meridian: f64) -> String {
        let parameters = [
            ("False_Easting", 500_000.0),
            ("False_Northing", 0.0),
            ("Central_Meridian", meridian),
            ("Scale_Factor", 0.9996),
            ("Latitude_Of_Origin", 0.0),
        ];
        projected(name, geographic, "Transverse_Mercator", &parameters)
    }

    fn belgian(easting: f64) -> String {
        let parameters = [
            ("False_Easting", easting),
            ("False_Northing", 5_400_088.438),
            ("Central_Meridian", 4.367486666666666),
            ("Standard_Parallel_1", 49.8333339),
            ("Standard_Parallel_2", 51.16666723333333),
            ("Latitude_Of_Origin", 90.0),
        ];
        projected(
            "Belge_Lambert_1972",
            BELGE,
            "Lambert_Conformal_Conic",
            &parameters,
        )
    }

    #[test]
    fn a_prj_of_arcgis_is_known_by_its_definition() {
        assert_eq!(crs_of_prj(&belgian(150_000.013)), epsg(31370));
        assert_eq!(crs_of_prj(&belgian(150_000.012_56)), epsg(31370));
        assert_eq!(crs_of_prj(&utm("any name", WGS, 3.0)), epsg(32631));
        assert_eq!(crs_of_prj(&utm("any name", ETRS, 3.0)), epsg(25831));
        let web = [
            ("False_Easting", 0.0),
            ("False_Northing", 0.0),
            ("Central_Meridian", 0.0),
            ("Standard_Parallel_1", 0.0),
            ("Auxiliary_Sphere_Type", 0.0),
        ];
        let web = projected("Web", WGS, "Mercator_Auxiliary_Sphere", &web);
        assert_eq!(crs_of_prj(&web), epsg(3857));
        assert_eq!(crs_of_prj(WGS), Ok(Crs::Crs84));
        assert_eq!(crs_of_prj(&format!("\u{feff}{ETRS}\r\n")), Ok(Crs::Crs84));
        let nad83 = ETRS
            .replace("D_ETRS_1989", "D_North_American_1983")
            .replace("GCS_ETRS_1989", "GCS_North_American_1983");
        assert_eq!(crs_of_prj(&nad83), Ok(Crs::Crs84));
    }

    #[test]
    fn methods_that_arcgis_names_or_writes_differently() {
        let bessel = |datum: &str| {
            BELGE.replace("D_Belge_1972", datum).replace(
                r#""International_1924",6378388.0,297.0"#,
                r#""Bessel_1841",6377397.155,299.1528128"#,
            )
        };
        let swiss = [
            ("False_Easting", 2_600_000.0),
            ("False_Northing", 1_200_000.0),
            ("Scale_Factor", 1.0),
            ("Azimuth", 90.0),
            ("Longitude_Of_Center", 7.43958333333333),
            ("Latitude_Of_Center", 46.9524055555556),
        ];
        let method = "Hotine_Oblique_Mercator_Azimuth_Center";
        let swiss = projected("CH1903+_LV95", &bessel("D_CH1903+"), method, &swiss);
        assert_eq!(crs_of_prj(&swiss), epsg(2056));
        let krovak = |x: f64, turned: f64| {
            let parameters = [
                ("Pseudo_Standard_Parallel_1", 78.5),
                ("Scale_Factor", 0.9999),
                ("Azimuth", 30.28813975277778),
                ("Longitude_Of_Center", 24.83333333333333),
                ("Latitude_Of_Center", 49.5),
                ("X_Scale", x),
                ("Y_Scale", 1.0),
                ("XY_Plane_Rotation", turned),
            ];
            crs_of_prj(&projected(
                "Krovak",
                &bessel("D_S_JTSK"),
                "Krovak",
                &parameters,
            ))
        };
        assert_eq!(krovak(-1.0, 90.0), epsg(5514));
        // To the south and the west.
        assert_eq!(krovak(1.0, 0.0), Err("Krovak".to_owned()));
        let mercator = projected("M", WGS, "Mercator", &[("Standard_Parallel_1", 0.0)]);
        assert_eq!(crs_of_prj(&mercator), epsg(3395));
        let pole = projected(
            "P",
            WGS,
            "Stereographic_South_Pole",
            &[("Standard_Parallel_1", -71.0)],
        );
        assert_eq!(crs_of_prj(&pole), epsg(3031));
    }

    #[test]
    fn what_is_only_close_is_not_known() {
        // Moved by a metre, on another datum, and with no transformation.
        let other = belgian(150_001.013);
        assert_eq!(crs_of_prj(&other), Err("Belge_Lambert_1972".to_owned()));
        let other = belgian(150_000.013).replace("D_Belge_1972", "D_Mine");
        assert_eq!(crs_of_prj(&other), Err("Belge_Lambert_1972".to_owned()));
        assert_eq!(crs_of_prj(BELGE), Err("GCS_Belge_1972".to_owned()));
        // World Mercator (EPSG:3395) is not Web Mercator.
        let world = [("Central_Meridian", 0.0), ("Scale_Factor", 1.0)];
        let world = projected("World", WGS, "Mercator_1SP", &world);
        assert_ne!(crs_of_prj(&world), epsg(3857));
        for text in [
            "",
            "nonsense",
            "PROJCS[",
            r#"PROJCS["a"]"#,
            "LOCAL_CS[\"Site\"]",
        ] {
            assert!(crs_of_prj(text).is_err(), "{text}");
        }
        assert!(crs_of_prj(&"A[".repeat(100_000)).is_err());
    }

    #[test]
    fn a_code_in_a_prj_is_taken() {
        let with = belgian(1.0).replace(
            r#"UNIT["Meter",1.0]]"#,
            r#"UNIT["Meter",1.0],AUTHORITY["EPSG","31370"]]"#,
        );
        assert_eq!(crs_of_prj(&with), epsg(31370));
        let compound = format!(r#"COMPD_CS["with heights",{with},VERT_CS["Ostend"]]"#);
        assert_eq!(crs_of_prj(&compound), epsg(31370));
        let wkt2 = r#"PROJCRS["x",BASEGEOGCRS["y",ID["EPSG",4313]],ID["EPSG",31370]]"#;
        assert_eq!(crs_of_prj(wkt2), epsg(31370));
    }

    /// Every definition of the registry that can be used is found again without its code: as a
    /// CRS that is the same but for its name.
    #[test]
    fn the_registry_knows_its_own_definitions() {
        for code in [
            2154, 28992, 27700, 3035, 3006, 2056, 21781, 31467, 5514, 2263, 26918, 3812,
        ] {
            let def = crs_definitions::from_code(code).unwrap();
            let mut node = Node::parse(def.wkt).unwrap();
            node.nodes.retain(|n| n.keyword != "AUTHORITY");
            assert_eq!(
                by_definition(&node).ok_or_else(String::new),
                epsg(code.into()),
                "{code}"
            );
        }
    }
}
