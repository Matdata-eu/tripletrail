//! Coordinate transformations between the CRSs common in European railway data, without PROJ.
//!
//! Supported: CRS84 / EPSG:4326 / EPSG:4258 (geographic), EPSG:3857 (Web Mercator), UTM on
//! WGS 84 (EPSG:326zz, 327zz) and ETRS89 (EPSG:258zz), SWEREF99 TM (EPSG:3006) and
//! ETRS89-LAEA Europe (EPSG:3035), computed here; and the national CRSs of
//! [`crate::national`] (Belgian Lambert 72 and 2008, Lambert-93, RD New, Gauss-Krüger,
//! LV95, British National Grid…), through `proj4rs` with their datum shifts; and any other
//! projected CRS of the EPSG registry (`crs-definitions`), with the datum shift its proj4
//! definition gives (none for some: then off by up to a few hundred metres). ETRS89 and
//! WGS 84 are treated as identical (they differ by well under a metre in Europe, below what
//! these datasets resolve). Everything converts through longitude/latitude in degrees.

use crate::literal::{Crs, Geom, Zm};
use geo::{Coord, Geometry, MapCoords};
use oxigraph::model::Term;
use std::sync::Arc;

const A: f64 = 6_378_137.0;
const F: f64 = 1.0 / 298.257_223_563;
const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0/";

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Projection {
    Geographic,
    WebMercator,
    /// EPSG method 1028 at the equator, on WGS 84 ([`EQUIDISTANT_CYLINDRICAL`]).
    EquidistantCylindrical,
    TransverseMercator {
        lon0: f64,
        k0: f64,
        false_easting: f64,
        false_northing: f64,
    },
    LambertAzimuthalEqualArea {
        lat0: f64,
        lon0: f64,
        false_easting: f64,
        false_northing: f64,
    },
    /// The CRS at this position in [`crate::national::NATIONAL`].
    National(usize),
    /// Another projected CRS of the EPSG registry (`crs-definitions`), parsed once.
    Registry(Registry),
}

/// A projected CRS of the EPSG registry: its code and parsed definition.
#[derive(Clone, Copy)]
pub(crate) struct Registry {
    code: u16,
    proj: &'static proj4rs::Proj,
    /// The central meridian of a cylindrical projection or Equal Earth ([`stretched_from`]).
    stretched_from: Option<f64>,
}

impl PartialEq for Registry {
    fn eq(&self, other: &Self) -> bool {
        self.code == other.code
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EPSG:{}", self.code)
    }
}

/// NAD27 as a 3-parameter shift to WGS 84 (EPSG:1173, the mean for the contiguous US, good to
/// about 10 m there): `proj4rs` has no NAD27 datum, which PROJ shifts with grid files.
const NAD27: &str = "+ellps=clrk66 +towgs84=-8,160,176,0,0,0,0";

/// Registry codes left out because `proj4rs` disagrees with PROJ 9.8 by a kilometre or more
/// at the centre of their area of use, or does not convert them back (oblique Mercator with
/// `+gamma`, some 7-parameter shifts with large scale terms); found by comparing every
/// projected code with pyproj (#755).
const REGISTRY_SKIP: &[u16] = &[3167, 3303];

/// WGS 84 / World Equidistant Cylindrical, and the two codes it replaced (Plate Carree): their
/// northing is the arc of the meridian, which `proj4rs` takes on a sphere, 25 km off in
/// Belgium (#2053). Those of a sphere (EPSG:4088, 3786) it gets right.
const EQUIDISTANT_CYLINDRICAL: [u32; 3] = [4087, 32662, 32663];

/// The definition of a projected CRS of the EPSG registry (`crs-definitions`) as `proj4rs`
/// reads it: code, PROJ.4 text and OGC WKT 1. Left out: longitude/latitude CRSs (whose axis
/// order the definition doesn't give), geocentric ones, those needing grid files, those
/// whose axes point south or west (Krovak's south-west form, say: PROJ.4 text gives east and
/// north) and [`REGISTRY_SKIP`]. NAD27 gets the shift of [`NAD27`].
pub(crate) fn registry_def(
    code: u32,
) -> Option<(u16, std::borrow::Cow<'static, str>, &'static str)> {
    let code = u16::try_from(code).ok()?;
    if REGISTRY_SKIP.contains(&code) {
        return None;
    }
    let def = crs_definitions::from_code(code)?;
    let p = def.proj4;
    if [
        "+proj=longlat",
        "+proj=latlong",
        "+proj=geocent",
        "+nadgrids",
        "+geoidgrids",
        "+axis=",
    ]
    .iter()
    .any(|x| p.contains(x))
    {
        return None;
    }
    // The axes of the WKT: east and north (or none named, or north first, which the PROJ.4
    // text still gives as east, north).
    let mut axes = def.wkt.split("AXIS[").skip(1).map(|a| {
        a.split(']')
            .next()
            .unwrap_or_default()
            .rsplit(',')
            .next()
            .unwrap_or_default()
    });
    if axes.any(|a| !matches!(a, "EAST" | "NORTH" | "UP")) {
        return None;
    }
    if def.wkt.matches("AXIS[").count() == 1 {
        return None;
    }
    let proj4 = if p.contains("+datum=NAD27") {
        p.replace("+datum=NAD27", NAD27).into()
    } else {
        p.into()
    };
    Some((code, proj4, def.wkt))
}

/// Whether the transforms convert EPSG `code` through the registry.
pub(crate) fn registry_supported(code: u32) -> bool {
    registry(code).is_some()
}

/// The parsed definition of EPSG `code` from the registry, parsed once per code.
fn registry(code: u32) -> Option<Registry> {
    static PARSED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<u16, Option<Registry>>>,
    > = std::sync::OnceLock::new();
    let (code, proj4, _) = registry_def(code)?;
    let mut parsed = PARSED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *parsed.entry(code).or_insert_with(|| {
        // Leaked: at most one per code of the registry, kept for the process.
        let proj = &*Box::leak(Box::new(proj4rs::Proj::from_proj_string(&proj4).ok()?));
        let param = |name: &str| proj4.split_whitespace().find_map(|w| w.strip_prefix(name));
        let stretched_from = matches!(param("+proj="), Some("merc" | "eqc" | "cea" | "eqearth"))
            .then(|| param("+lon_0=").and_then(|v| v.parse().ok()).unwrap_or(0.0));
        Some(Registry {
            code,
            proj,
            stretched_from,
        })
    })
}

/// The parsed definitions of [`crate::national::NATIONAL`] (`None` for one `proj4rs` cannot
/// read), and WGS 84 longitude/latitude.
#[allow(
    clippy::expect_used,
    reason = "a fixed proj string that the tests parse"
)]
fn wgs84() -> proj4rs::Proj {
    proj4rs::Proj::from_proj_string("+proj=longlat +datum=WGS84 +no_defs").expect("WGS 84")
}

fn national() -> &'static (Vec<Option<proj4rs::Proj>>, proj4rs::Proj) {
    static PROJS: std::sync::OnceLock<(Vec<Option<proj4rs::Proj>>, proj4rs::Proj)> =
        std::sync::OnceLock::new();
    PROJS.get_or_init(|| {
        (
            crate::national::NATIONAL
                .iter()
                .map(|n| proj4rs::Proj::from_proj_string(n.proj4).ok())
                .collect(),
            wgs84(),
        )
    })
}

/// The EPSG code of Belgian Lambert 72, on BD72, which the BD72 → ETRS89 grid serves (#527).
const BD72_LAMBERT: u32 = 31370;

/// The BD72 → ETRS89 grid (EPSG:8369) given by [`set_bd72_grid`], or else the one
/// `TRIPLETRAIL_BD72_GRID` names, or else the grid built in ([`BUNDLED_BD72_GRID`]), read when
/// first needed; `None` when the 7-parameter datum shift was chosen (`none`).
static BD72_GRID: std::sync::OnceLock<Option<crate::grid::Grid>> = std::sync::OnceLock::new();

/// PROJ-data's `be_ign_bd72lb72_etrs89lb08.tif` (#1033): (c)2014-2016 Grid created by Nicolas
/// SIMON, IGN Belgium, under CC BY 4.0; see `data/README.md` and NOTICE.
const BUNDLED_BD72_GRID: &[u8] = include_bytes!("../data/be_ign_bd72lb72_etrs89lb08.tif");

/// The grid built in (read once a process needs it; a test checks that it reads).
fn bundled_bd72_grid() -> Option<crate::grid::Grid> {
    match crate::grid::Grid::parse(BUNDLED_BD72_GRID) {
        Ok(grid) => Some(grid),
        Err(e) => {
            crate::messages::warning(format_args!(
                "warning: the built-in BD72 grid: {e}; the 7-parameter shift is used"
            ));
            None
        }
    }
}

/// The word that chooses the 7-parameter datum shift over a grid, for `--bd72-grid` and
/// `TRIPLETRAIL_BD72_GRID`.
pub const NO_BD72_GRID: &str = "none";

/// Uses the BD72 → ETRS89 NTv2 grid in `path` (`.gsb`, or PROJ's GeoTIFF `.tif`) for Belgian
/// Lambert 72 (EPSG:31370) in place of the grid built in (#527, #1033), or with `path`
/// [`NO_BD72_GRID`] the 7-parameter datum shift, 10 to 30 cm off. Returns the area the grid
/// covers (west, south, east, north, in degrees; `None` for the datum shift); an error for a
/// file that is not such a grid, or when a grid is already in use (set once, before the first
/// conversion).
pub fn set_bd72_grid(path: &std::path::Path) -> Result<Option<[f64; 4]>, String> {
    let (grid, area) = if path.as_os_str() == NO_BD72_GRID {
        (None, None)
    } else {
        let grid = crate::grid::Grid::read(path)?;
        let area = bd72_area(&grid)?;
        (Some(grid), Some(area))
    };
    BD72_GRID
        .set(grid)
        .map_err(|_| "a BD72 grid is already in use".to_owned())?;
    Ok(area)
}

/// The area `grid` covers, or an error when it is not over Belgium.
fn bd72_area(grid: &crate::grid::Grid) -> Result<[f64; 4], String> {
    let area = grid.area();
    let [w, s, e, n] = crate::national::NATIONAL
        .iter()
        .find(|n| n.code == BD72_LAMBERT)
        .map_or([2.5, 49.5, 6.4, 51.51], |n| n.area);
    if area[0] > e || area[2] < w || area[1] > n || area[3] < s {
        return Err("the grid does not cover Belgium, so it is not the BD72 grid".into());
    }
    Ok(area)
}

/// The BD72 grid in use, if any: on first use without [`set_bd72_grid`], the one
/// `TRIPLETRAIL_BD72_GRID` names (a file that is not the grid is warned of, and the grid built
/// in used instead), none for [`NO_BD72_GRID`], else the grid built in.
fn bd72_grid() -> Option<&'static crate::grid::Grid> {
    BD72_GRID
        .get_or_init(|| {
            let Some(path) = std::env::var_os("TRIPLETRAIL_BD72_GRID").filter(|p| !p.is_empty())
            else {
                return bundled_bd72_grid();
            };
            if path == NO_BD72_GRID {
                return None;
            }
            match crate::grid::Grid::read(std::path::Path::new(&path))
                .and_then(|g| bd72_area(&g).map(|_| g))
            {
                Ok(grid) => Some(grid),
                Err(e) => {
                    crate::messages::warning(format_args!(
                        "warning: TRIPLETRAIL_BD72_GRID: {e}; not used, the built-in BD72 grid is"
                    ));
                    bundled_bd72_grid()
                }
            }
        })
        .as_ref()
}

/// The stamp of the transformations in use, saved with the boxes a store derives in the
/// lon/lat frame ([`frame_box`]): [`TRANSFORM_VERSION`], and in the high 32 bits a hash of
/// the BD72 grid in use (0 without one), so that boxes derived with or without it, or with
/// another grid, are derived again (#527).
pub fn transform_stamp() -> u64 {
    u64::from(TRANSFORM_VERSION) | u64::from(bd72_grid().map_or(0, |g| g.fingerprint())) << 32
}

/// The high 32 bits of the stamp of derived data that holds no geometry the BD72 grid converts
/// ([`transform_stamp_for`]): it stays current with any grid or none (#1033).
pub const NO_BD72_GEOMETRY: u32 = u32::MAX;

/// The stamp to save with derived data (#523, #1033): [`transform_stamp`] when it holds a
/// geometry that goes through the BD72 grid ([`uses_bd72_grid`]), else [`TRANSFORM_VERSION`]
/// with [`NO_BD72_GEOMETRY`], so that the grid in use (built in, another, or none) does not
/// make it stale.
pub fn transform_stamp_for(holds_bd72: bool) -> u64 {
    if holds_bd72 {
        transform_stamp()
    } else {
        u64::from(TRANSFORM_VERSION) | u64::from(NO_BD72_GEOMETRY) << 32
    }
}

/// Whether derived data saved with `saved` is current for this build (#523, #1033): saved
/// with this build's stamp, or with this [`TRANSFORM_VERSION`] and holding no geometry the
/// BD72 grid converts. `holds` says whether it holds a geometry of a kind; it is asked only
/// when the stamp alone does not tell (data saved by an earlier build, or with another grid
/// or none).
///
/// Version 1 differs from this one for [`Affected::Version1`] only: data without a geometry
/// of those stays current, so that other stores do not build their index again (#2053).
pub fn stamp_is_current(saved: u64, holds: impl Fn(Affected) -> bool) -> bool {
    if saved == transform_stamp() {
        return true;
    }
    match u32::try_from(saved & 0xffff_ffff) {
        Ok(TRANSFORM_VERSION) => {}
        Ok(1) if !holds(Affected::Version1) => {}
        _ => return false,
    }
    let grid = saved >> 32;
    grid == u64::from(NO_BD72_GEOMETRY)
        || grid == transform_stamp() >> 32
        || !holds(Affected::Bd72Grid)
}

/// The geometries for which a stamp other than this build's matters ([`stamp_is_current`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Affected {
    /// Those the BD72 grid converts ([`uses_bd72_grid`]).
    Bd72Grid,
    /// Those that [`TRANSFORM_VERSION`] 1 converted otherwise.
    Version1,
}

impl Affected {
    /// Whether geometries in `crs` are among them.
    pub fn includes(self, crs: &Crs) -> bool {
        match self {
            Self::Bd72Grid => uses_bd72_grid(crs),
            Self::Version1 => {
                matches!(crs, Crs::Other(_))
                    && projection(crs) == Some(Projection::EquidistantCylindrical)
            }
        }
    }

    /// Whether geometries in the EPSG CRS `code` are among them.
    pub fn includes_code(self, code: u32) -> bool {
        match self {
            Self::Bd72Grid => code == BD72_LAMBERT,
            Self::Version1 => EQUIDISTANT_CYLINDRICAL.contains(&code),
        }
    }
}

/// Whether geometries in `crs` convert through the BD72 grid when one is in use (#1033):
/// Belgian Lambert 72, EPSG:31370.
pub fn uses_bd72_grid(crs: &Crs) -> bool {
    matches!(projection(crs), Some(Projection::National(at))
        if crate::national::NATIONAL.get(at).is_some_and(|n| n.code == BD72_LAMBERT))
}

/// A transform stamp ([`transform_stamp`]) in words, as `tripletrail disk-usage` and the
/// messages of a rebuild show it (#523): `version 2, BD72 grid 1a2b3c4d`, or `version 2, no
/// BD72 grid`.
pub fn describe_transform_stamp(stamp: u64) -> String {
    let (version, grid) = (stamp & 0xffff_ffff, stamp >> 32);
    if grid == 0 {
        format!("version {version}, no BD72 grid")
    } else if grid == u64::from(NO_BD72_GEOMETRY) {
        format!("version {version}, no BD72 geometry")
    } else {
        format!("version {version}, BD72 grid {grid:08x}")
    }
}

/// Belgian Lambert 72 on BD72 without a datum shift, and BD72 longitude/latitude, for the
/// grid; `None` if `proj4rs` cannot read them.
fn bd72_projs() -> Option<&'static (proj4rs::Proj, proj4rs::Proj)> {
    static PROJS: std::sync::OnceLock<Option<(proj4rs::Proj, proj4rs::Proj)>> =
        std::sync::OnceLock::new();
    PROJS
        .get_or_init(|| {
            let n = crate::national::NATIONAL
                .iter()
                .find(|n| n.code == BD72_LAMBERT)?;
            let plain: Vec<&str> = n
                .proj4
                .split_whitespace()
                .filter(|p| !p.starts_with("+towgs84="))
                .collect();
            Some((
                proj4rs::Proj::from_proj_string(&plain.join(" ")).ok()?,
                proj4rs::Proj::from_proj_string("+proj=longlat +ellps=intl +no_defs").ok()?,
            ))
        })
        .as_ref()
}

/// [`forward`] to the national CRS `at` through the BD72 grid: `None` unless it is Belgian
/// Lambert 72, a grid is in use and holds `c` (WGS 84 longitude/latitude in degrees, taken as
/// ETRS89).
fn bd72_forward(at: usize, c: Coord<f64>) -> Option<Coord<f64>> {
    bd72_forward_with(c, bd72_grid_for(at)?)
}

fn bd72_forward_with(c: Coord<f64>, grid: &crate::grid::Grid) -> Option<Coord<f64>> {
    let (lcc, longlat) = bd72_projs()?;
    let (lon, lat) = grid.inverse(c.x, c.y)?;
    let (x, y) = proj4(longlat, lcc, (lon.to_radians(), lat.to_radians()));
    Some(Coord { x, y })
}

/// [`inverse`] from the national CRS `at` through the BD72 grid, as [`bd72_forward`].
fn bd72_inverse(at: usize, c: Coord<f64>) -> Option<Coord<f64>> {
    bd72_inverse_with(c, bd72_grid_for(at)?)
}

fn bd72_inverse_with(c: Coord<f64>, grid: &crate::grid::Grid) -> Option<Coord<f64>> {
    let (lcc, longlat) = bd72_projs()?;
    let (lon, lat) = proj4(lcc, longlat, (c.x, c.y));
    let (lon, lat) = grid.forward(lon.to_degrees(), lat.to_degrees())?;
    Some(Coord { x: lon, y: lat })
}

/// The BD72 grid, when the national CRS `at` is Belgian Lambert 72.
fn bd72_grid_for(at: usize) -> Option<&'static crate::grid::Grid> {
    if crate::national::NATIONAL.get(at)?.code != BD72_LAMBERT {
        return None;
    }
    bd72_grid()
}

/// `c` converted by `proj4rs` from `src` to `dst` (radians for longitude/latitude); NaN if
/// it fails.
pub(crate) fn proj4(src: &proj4rs::Proj, dst: &proj4rs::Proj, c: (f64, f64)) -> (f64, f64) {
    let mut p = (c.0, c.1, 0.0);
    match proj4rs::transform::transform(src, dst, &mut p) {
        Ok(()) => (p.0, p.1),
        Err(_) => (f64::NAN, f64::NAN),
    }
}

pub(crate) fn projection(crs: &Crs) -> Option<Projection> {
    let iri = match crs {
        Crs::Other(iri) => iri,
        _ => return Some(Projection::Geographic),
    };
    let code: u32 = iri.strip_prefix(EPSG)?.parse().ok()?;
    let utm = |zone: u32, south: bool| Projection::TransverseMercator {
        lon0: zone as f64 * 6.0 - 183.0,
        k0: 0.9996,
        false_easting: 500_000.0,
        false_northing: if south { 10_000_000.0 } else { 0.0 },
    };
    Some(match code {
        3857 | 900_913 => Projection::WebMercator,
        code if EQUIDISTANT_CYLINDRICAL.contains(&code) => Projection::EquidistantCylindrical,
        32601..=32660 => utm(code - 32600, false),
        32701..=32760 => utm(code - 32700, true),
        25828..=25838 => utm(code - 25800, false),
        3006 => Projection::TransverseMercator {
            lon0: 15.0,
            k0: 0.9996,
            false_easting: 500_000.0,
            false_northing: 0.0,
        },
        3035 => Projection::LambertAzimuthalEqualArea {
            lat0: 52.0,
            lon0: 10.0,
            false_easting: 4_321_000.0,
            false_northing: 3_210_000.0,
        },
        _ => match crate::national::NATIONAL
            .iter()
            .position(|n| n.code == code)
        {
            Some(at) => {
                national().0[at].as_ref()?;
                Projection::National(at)
            }
            None => Projection::Registry(registry(code)?),
        },
    })
}

/// The central meridian of a projection of the whole world whose unit is a metre near the
/// equator only: Mercator in any form (Web Mercator, World Mercator), 1.6 of them to a metre
/// on the ground in Brussels, equidistant cylindrical, 1.6 from west to east there, and the
/// equal-area ones, cylindrical (EPSG:6933, 1.4) and Equal Earth (EPSG:8857) (#2262). `None` for
/// any other CRS.
pub(crate) fn stretched_from(crs: &Crs) -> Option<f64> {
    if !matches!(crs, Crs::Other(_)) {
        return None;
    }
    match projection(crs)? {
        Projection::WebMercator | Projection::EquidistantCylindrical => Some(0.0),
        Projection::Registry(r) => r.stretched_from,
        _ => None,
    }
}

/// Whether a measure in metres of a geometry in `crs` is taken on the ground, as for
/// longitude and latitude, and not in the plane: in Mercator, whatever its form, in
/// equidistant cylindrical (#1795, #2054), and in the equal-area projections of the world
/// (#2262).
pub fn is_measured_on_the_ground(crs: &Crs) -> bool {
    stretched_from(crs).is_some()
}

/// For a CRS [measured on the ground](is_measured_on_the_ground), the latitude in degrees of
/// its ordinate `y`; NaN past a pole.
pub fn ground_latitude(crs: &Crs, y: f64) -> f64 {
    projection(crs).map_or(f64::NAN, |p| inverse(p, Coord { x: 0.0, y }).y)
}

/// The most units of a CRS [measured on the ground](is_measured_on_the_ground) that a metre
/// takes, in any direction, at latitude `lat` (degrees) or nearer the equator: 1/cos(latitude)
/// times 1 in Mercator, 1.155 in the cylindrical equal-area projections (true at 30 degrees)
/// and at most 1.21 in Equal Earth (at its edges), by pyproj's `get_factors`, with 1% more for
/// the ellipsoid.
pub fn most_units_per_metre(crs: &Crs, lat: f64) -> f64 {
    let flat = matches!(
        projection(crs),
        Some(Projection::WebMercator | Projection::EquidistantCylindrical)
    );
    (if flat { 1.01 } else { 1.23 }) / lat.to_radians().cos()
}

/// The vertical system that the heights of `crs` are in, as far as its definition names one:
/// that of a compound CRS (`VERT_CS[…]` with its datum and unit), or the ellipsoid for
/// EPSG:4937. `None` for a two-dimensional CRS, which says nothing of heights.
fn heights_of(crs: &Crs) -> Option<&'static str> {
    match crs {
        Crs::Epsg4937 => Some("ellipsoid"),
        Crs::Other(iri) => {
            let wkt = registry_def(iri.strip_prefix(EPSG)?.parse().ok()?)?.2;
            let vertical = &wkt[wkt.find("VERT_CS[")?..];
            // Without the code of the compound CRS around it.
            Some(
                vertical
                    .rsplit_once(",AUTHORITY[")
                    .map_or(vertical, |v| v.0),
            )
        }
        _ => None,
    }
}

/// [`transform_geom_rounded`] for a query that asks for it (`geof:transform`,
/// `st:ST_Transform`): the heights of `g` are copied, so when the two CRSs measure them from
/// different surfaces, that is noted for the query's user (#2282).
pub(crate) fn transform_for_query(g: &Geom, to: &Crs, decimals: Option<i32>) -> Option<Geom> {
    if g.zm.as_ref().is_some_and(|zm| zm.has_z)
        && g.crs != *to
        && let (Some(a), Some(b)) = (heights_of(&g.crs), heights_of(to))
        && a != b
    {
        crate::mixed::heights_copied(&g.crs, to);
    }
    transform_geom_rounded(g, to, decimals)
}

/// Metres in one unit of a projected CRS's coordinates: 1 for the projections computed here,
/// and from `+to_meter` or `+units` of the PROJ.4 definition otherwise (metres when it names
/// neither, as PROJ reads it). `None` for a geographic CRS, one this module does not know, or
/// a unit it does not know (#529).
pub fn metres_per_unit(crs: &Crs) -> Option<f64> {
    match projection(crs)? {
        Projection::Geographic => None,
        Projection::WebMercator
        | Projection::EquidistantCylindrical
        | Projection::TransverseMercator { .. }
        | Projection::LambertAzimuthalEqualArea { .. } => Some(1.0),
        Projection::National(at) => proj4_metres_per_unit(crate::national::NATIONAL[at].proj4),
        Projection::Registry(r) => proj4_metres_per_unit(&registry_def(r.code.into())?.1),
    }
}

/// [`metres_per_unit`] for a measure in metres; a projected CRS without one is noted for the
/// query's user (#2248).
pub(crate) fn metres_or_note(crs: &Crs) -> Option<f64> {
    let metres = metres_per_unit(crs);
    if metres.is_none() && !crs.is_geographic() {
        crate::mixed::unmeasured(crs);
    }
    metres
}

/// Metres in the unit of a PROJ.4 definition: its `+to_meter`, else the unit `+units` names
/// (PROJ's own list, `proj -lu`), else metres.
fn proj4_metres_per_unit(def: &str) -> Option<f64> {
    let param = |name: &str| {
        def.split_whitespace()
            .find_map(|w| w.strip_prefix(name)?.strip_prefix('='))
    };
    if let Some(f) = param("+to_meter") {
        return f.parse().ok().filter(|f: &f64| f.is_finite() && *f > 0.0);
    }
    Some(match param("+units").unwrap_or("m") {
        "km" => 1000.0,
        "m" => 1.0,
        "cm" => 0.01,
        "mm" => 0.001,
        "kmi" => 1852.0,
        "fath" => 1.8288,
        "ft" => 0.3048,
        "us-ft" => 1200.0 / 3937.0,
        "ind-ft" => 0.304_798_41,
        "yd" => 0.9144,
        "us-yd" => 3600.0 / 3937.0,
        "ind-yd" => 0.914_395_23,
        "mi" => 1609.344,
        "us-mi" => 6_336_000.0 / 3937.0,
        "ch" => 20.1168,
        "us-ch" => 79_200.0 / 3937.0,
        "ind-ch" => 20.116_695_06,
        "link" => 0.201_168,
        _ => return None,
    })
}

/// Whether the unit of `crs` is the degree, for a system this module knows.
pub fn in_degrees(crs: &Crs) -> bool {
    is_supported(crs) && metres_per_unit(crs).is_none()
}

/// Whether [`transform`] can convert from and to this CRS.
pub fn is_supported(crs: &Crs) -> bool {
    projection(crs).is_some()
}

/// The CRS a CRS IRI denotes.
pub fn crs_from_iri(iri: &str) -> Crs {
    crate::literal::crs_from_iri(iri)
}

/// A CRS argument: an IRI, or (as Jena accepts) an `xsd:anyURI` or string literal holding
/// one, possibly in angle brackets.
pub fn crs_arg(t: &Term) -> Option<Crs> {
    let iri = match t {
        Term::NamedNode(n) => n.as_str(),
        Term::Literal(l) => {
            let v = l.value().trim();
            v.strip_prefix('<')
                .and_then(|v| v.strip_suffix('>'))
                .unwrap_or(v)
        }
        _ => return None,
    };
    oxiri_like(iri).then(|| crs_from_iri(iri))
}

/// A cheap check that a string is an absolute IRI (a scheme, then a colon).
fn oxiri_like(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && !s.contains(char::is_whitespace)
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The version of the transformations to CRS84 (#522, decision record 0011): a store saves it
/// with the boxes it derives in the lon/lat index frame ([`frame_box`]), and recomputes those
/// of another version. Bump it by hand with any change that can move a transformed coordinate:
/// a `proj4rs` or `crs-definitions` update, [`crate::national`], the projections computed here,
/// or the densification of [`frame_box`]. The test `the_transform_version_is_pinned` hashes
/// the definitions and the two crates' versions, and fails until it is bumped.
///
/// - 2 (#2053): EPSG:4087, 32662 and 32663 on the ellipsoid ([`Affected::Version1`]).
pub const TRANSFORM_VERSION: u32 = 2;

/// The longest edge [`frame_box`] transforms without densifying it, in metres.
const FRAME_EDGE: f64 = 1000.0;

/// The padding of a [`frame_box`], in degrees.
const FRAME_PAD: f64 = 1e-6;

/// The box (`[min lon, min lat, max lon, max lat]`, degrees) in the lon/lat index frame of
/// `g` in the projected CRS `from` (#522, decision record 0011): its vertices, with every edge
/// densified to at most a kilometre in the CRS's unit (10 m past 80 degrees of latitude),
/// transformed to CRS84, padded by 1e-6 degree (and 1e-4 more on a pole's side past 80) (within the globe). `None` for a geographic CRS (whose own box is its frame
/// box), a CRS without a transform or unit here, an empty geometry, a vertex that does not
/// transform (or lands off the globe), or a box wider than 180 degrees.
pub fn frame_box(g: &Geometry<f64>, from: &Crs) -> Option<[f64; 4]> {
    let p = projection(from)?;
    if p == Projection::Geographic {
        return None;
    }
    let step = FRAME_EDGE / metres_per_unit(from)?;
    let mut b = sampled(g, p, step)?;
    let mut pole = 0.0;
    // Near a pole a parallel curves fast: the latitude of an edge strays from its samples by
    // up to half a step on the pole's side (25 m for a kilometre 5 km from the pole). There
    // the edges are sampled every 10 m, and the pole's side padded by the most that can
    // still stray (5 m, where an edge passes the pole).
    if b[1] < -POLAR || b[3] > POLAR {
        b = sampled(g, p, step / 100.0)?;
        pole = FRAME_POLE_PAD;
    }
    let ok = b[0] <= b[2] && b[1] <= b[3] && b[2] - b[0] <= 180.0;
    ok.then(|| {
        let south = if b[1] < -POLAR { pole } else { 0.0 };
        let north = if b[3] > POLAR { pole } else { 0.0 };
        [
            (b[0] - FRAME_PAD).max(-180.0),
            (b[1] - FRAME_PAD - south).max(-90.0),
            (b[2] + FRAME_PAD).min(180.0),
            (b[3] + FRAME_PAD + north).min(90.0),
        ]
    })
}

/// The latitude past which [`frame_box`] samples edges finer.
const POLAR: f64 = 80.0;

/// The extra padding of a [`frame_box`] on a pole's side, in degrees: half of its 10 m step
/// there, rounded up.
const FRAME_POLE_PAD: f64 = 1e-4;

/// The box of `g`'s vertices in projection `p` and of the points every `step` (in its unit)
/// along its edges, transformed to CRS84 and unpadded; `None` when one does not transform or
/// lands off the globe, or `g` is empty.
fn sampled(g: &Geometry<f64>, p: Projection, step: f64) -> Option<[f64; 4]> {
    use geo::CoordsIter;
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut add = |c: Coord<f64>| -> bool {
        let r = inverse(p, c);
        // NaN where the transform fails; a longitude or latitude off the globe is no place
        // either.
        if !(r.x.abs() <= 180.0 && r.y.abs() <= 90.0) {
            return false;
        }
        b = [b[0].min(r.x), b[1].min(r.y), b[2].max(r.x), b[3].max(r.y)];
        true
    };
    for c in g.coords_iter() {
        if !add(c) {
            return None;
        }
    }
    let mut ok = true;
    each_line(g, &mut |line| {
        let (d, s) = (line.delta(), line.start);
        let n = ((d.x.hypot(d.y) / step).ceil() as usize).min(1 << 24);
        for i in 1..n {
            let t = i as f64 / n as f64;
            ok = ok
                && add(Coord {
                    x: s.x + d.x * t,
                    y: s.y + d.y * t,
                });
        }
    });
    (ok && b[0] <= b[2]).then_some(b)
}

/// Calls `f` with every edge of `g`: of its lines, rings and parts.
fn each_line(g: &Geometry<f64>, f: &mut impl FnMut(geo::Line<f64>)) {
    let rings = |p: &geo::Polygon<f64>, f: &mut dyn FnMut(geo::Line<f64>)| {
        for r in std::iter::once(p.exterior()).chain(p.interiors()) {
            r.lines().for_each(&mut *f);
        }
    };
    match g {
        Geometry::Point(_) | Geometry::MultiPoint(_) => {}
        Geometry::Line(l) => f(*l),
        Geometry::LineString(l) => l.lines().for_each(f),
        Geometry::MultiLineString(m) => m.0.iter().flat_map(|l| l.lines()).for_each(f),
        Geometry::Polygon(p) => rings(p, f),
        Geometry::MultiPolygon(m) => m.0.iter().for_each(|p| rings(p, f)),
        Geometry::Rect(r) => rings(&r.to_polygon(), f),
        Geometry::Triangle(t) => rings(&t.to_polygon(), f),
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| each_line(g, f)),
    }
}

/// Converts a geometry between two supported CRSs. Geographic coordinates are (lon, lat).
pub fn transform(g: &Geometry<f64>, from: &Crs, to: &Crs) -> Option<Geometry<f64>> {
    let (p, q) = (projection(from)?, projection(to)?);
    if p == q {
        return Some(g.clone());
    }
    let ok = std::cell::Cell::new(true);
    let out = g.map_coords(|c| {
        let r = forward(q, inverse(p, c));
        ok.set(ok.get() && r.x.is_finite() && r.y.is_finite());
        r
    });
    ok.get().then_some(out)
}

/// What [`transform`] does to each coordinate from `from` to `to`, and whether it refuses a
/// geometry for a coordinate that is not finite after (it does not when the two are the same).
pub(crate) fn coord_transform(
    from: &Crs,
    to: &Crs,
) -> Option<(impl Fn(Coord<f64>) -> Coord<f64> + Copy + use<>, bool)> {
    let (p, q) = (projection(from)?, projection(to)?);
    let same = p == q;
    Some((
        move |c| if same { c } else { forward(q, inverse(p, c)) },
        !same,
    ))
}

/// [`transform`] for a parsed geometry, keeping its Z and M ordinates.
pub fn transform_geom(g: &Geom, to: &Crs) -> Option<Geom> {
    transform_geom_rounded(g, to, None)
}

/// [`transform_geom`], with the transformed X and Y rounded to `decimals` places (Z and M are
/// kept), as Jena's `spatialf:transformSRS` writes them (6).
pub fn transform_geom_rounded(g: &Geom, to: &Crs, decimals: Option<i32>) -> Option<Geom> {
    use geo::{CoordsIter, MapCoords};
    let round = |v: f64| match decimals {
        Some(d) => {
            let f = 10f64.powi(d);
            let r = (v * f).round() / f;
            // No "-0".
            if r == 0.0 { 0.0 } else { r }
        }
        None => v,
    };
    if let Some(s) = &g.surface {
        // Transform the (x, y) of every vertex; Z is kept as it is.
        let points: Vec<geo::Point<f64>> = s
            .patches
            .iter()
            .flatten()
            .flatten()
            .map(|p| geo::Point::new(p[0], p[1]))
            .collect();
        let Geometry::MultiPoint(moved) =
            transform(&Geometry::MultiPoint(geo::MultiPoint(points)), &g.crs, to)?
        else {
            return None;
        };
        let mut moved = moved.0.into_iter();
        let s = s.map(|p| match moved.next() {
            Some(q) => [round(q.x()), round(q.y()), p[2]],
            None => p,
        });
        return Some(Geom::from_surface(s, to.clone()));
    }
    let mut geometry = transform(&g.geometry, &g.crs, to)?;
    if decimals.is_some() {
        geometry = geometry.map_coords(|c| Coord {
            x: round(c.x),
            y: round(c.y),
        });
    }
    let zm = g.zm.as_ref().map(|zm| {
        let values = g
            .geometry
            .coords_iter()
            .map(|c| zm.at(c).unwrap_or((f64::NAN, f64::NAN)));
        Arc::new(Zm::from_coords(&geometry, zm.has_z, zm.has_m, values))
    });
    Some(Geom {
        geometry,
        crs: to.clone(),
        zm,
        surface: None,
        prepared: Default::default(),
    })
}

/// To geographic CRS84, if the CRS is supported.
pub fn to_lon_lat(g: &Geometry<f64>, from: &Crs) -> Option<Geometry<f64>> {
    transform(g, from, &Crs::Crs84)
}

pub(crate) fn forward(p: Projection, c: Coord<f64>) -> Coord<f64> {
    match p {
        Projection::Geographic => c,
        Projection::WebMercator => Coord {
            x: A * c.x.to_radians(),
            y: A * (std::f64::consts::FRAC_PI_4 + c.y.to_radians() / 2.0)
                .tan()
                .ln(),
        },
        // On its central meridian a transverse Mercator is the arc of the meridian.
        Projection::EquidistantCylindrical => Coord {
            x: A * c.x.to_radians(),
            y: tm::forward(0.0, c.y).1,
        },
        Projection::TransverseMercator {
            lon0,
            k0,
            false_easting,
            false_northing,
        } => {
            let (x, y) = tm::forward(c.x - lon0, c.y);
            Coord {
                x: false_easting + k0 * x,
                y: false_northing + k0 * y,
            }
        }
        Projection::LambertAzimuthalEqualArea {
            lat0,
            lon0,
            false_easting,
            false_northing,
        } => {
            let (x, y) = laea::forward(lat0, c.x - lon0, c.y);
            Coord {
                x: false_easting + x,
                y: false_northing + y,
            }
        }
        Projection::National(at) => {
            let (projs, wgs84) = national();
            let Some(p) = &projs[at] else {
                return Coord {
                    x: f64::NAN,
                    y: f64::NAN,
                };
            };
            if let Some(c) = bd72_forward(at, c) {
                return c;
            }
            let (x, y) = proj4(wgs84, p, (c.x.to_radians(), c.y.to_radians()));
            Coord { x, y }
        }
        Projection::Registry(r) => {
            let (x, y) = proj4(&national().1, r.proj, (c.x.to_radians(), c.y.to_radians()));
            Coord { x, y }
        }
    }
}

pub(crate) fn inverse(p: Projection, c: Coord<f64>) -> Coord<f64> {
    match p {
        Projection::Geographic => c,
        Projection::WebMercator => Coord {
            x: (c.x / A).to_degrees(),
            y: (2.0 * (c.y / A).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees(),
        },
        Projection::EquidistantCylindrical => Coord {
            x: (c.x / A).to_degrees(),
            // Past the pole (to the millimetre) there is nothing.
            y: if c.y.abs() <= tm::forward(0.0, 90.0).1 + 1e-3 {
                tm::inverse(0.0, c.y).1.clamp(-90.0, 90.0)
            } else {
                f64::NAN
            },
        },
        Projection::TransverseMercator {
            lon0,
            k0,
            false_easting,
            false_northing,
        } => {
            let (dlon, lat) = tm::inverse((c.x - false_easting) / k0, (c.y - false_northing) / k0);
            Coord {
                x: dlon + lon0,
                y: lat,
            }
        }
        Projection::LambertAzimuthalEqualArea {
            lat0,
            lon0,
            false_easting,
            false_northing,
        } => {
            let (dlon, lat) = laea::inverse(lat0, c.x - false_easting, c.y - false_northing);
            Coord {
                x: dlon + lon0,
                y: lat,
            }
        }
        Projection::National(at) => {
            let (projs, wgs84) = national();
            let Some(p) = &projs[at] else {
                return Coord {
                    x: f64::NAN,
                    y: f64::NAN,
                };
            };
            if let Some(c) = bd72_inverse(at, c) {
                return c;
            }
            let (lon, lat) = proj4(p, wgs84, (c.x, c.y));
            Coord {
                x: normal_longitude(lon.to_degrees()),
                y: lat.to_degrees(),
            }
        }
        Projection::Registry(r) => {
            let (lon, lat) = proj4(r.proj, &national().1, (c.x, c.y));
            Coord {
                x: normal_longitude(lon.to_degrees()),
                y: lat.to_degrees(),
            }
        }
    }
}

/// A longitude from -180 (included) to 180 degrees: `proj4rs` gives one up to 360 degrees off
/// for a CRS centred on the antimeridian.
fn normal_longitude(lon: f64) -> f64 {
    if (-180.0..180.0).contains(&lon) || !lon.is_finite() {
        lon
    } else {
        (lon + 180.0).rem_euclid(360.0) - 180.0
    }
}

/// Transverse Mercator on WGS 84, Krüger series to third order in n (sub-millimetre within
/// a UTM zone).
mod tm {
    use super::{A, F};

    struct Series {
        a: f64,
        alpha: [f64; 3],
        beta: [f64; 3],
        delta: [f64; 3],
        sqrt_n_term: f64,
    }

    fn series() -> &'static Series {
        static S: std::sync::LazyLock<Series> = std::sync::LazyLock::new(|| {
            let n = F / (2.0 - F);
            let (n2, n3) = (n * n, n * n * n);
            Series {
                a: A / (1.0 + n) * (1.0 + n2 / 4.0 + n2 * n2 / 64.0),
                alpha: [
                    n / 2.0 - 2.0 * n2 / 3.0 + 5.0 * n3 / 16.0,
                    13.0 * n2 / 48.0 - 3.0 * n3 / 5.0,
                    61.0 * n3 / 240.0,
                ],
                beta: [
                    n / 2.0 - 2.0 * n2 / 3.0 + 37.0 * n3 / 96.0,
                    n2 / 48.0 + n3 / 15.0,
                    17.0 * n3 / 480.0,
                ],
                delta: [
                    2.0 * n - 2.0 * n2 / 3.0 - 2.0 * n3,
                    7.0 * n2 / 3.0 - 8.0 * n3 / 5.0,
                    56.0 * n3 / 15.0,
                ],
                sqrt_n_term: 2.0 * n.sqrt() / (1.0 + n),
            }
        });
        &S
    }

    /// (longitude from the central meridian, latitude) in degrees -> (x, y) in metres, k0 = 1.
    pub(super) fn forward(dlon: f64, lat: f64) -> (f64, f64) {
        let s = series();
        let (phi, lambda) = (lat.to_radians(), dlon.to_radians());
        let sin_phi = phi.sin();
        let t = (sin_phi.atanh() - s.sqrt_n_term * (s.sqrt_n_term * sin_phi).atanh()).sinh();
        let xi = (t / lambda.cos()).atan();
        let eta = (lambda.sin() / (1.0 + t * t).sqrt()).atanh();
        let (mut x, mut y) = (eta, xi);
        for (j, a) in s.alpha.iter().enumerate() {
            let k = 2.0 * (j + 1) as f64;
            x += a * (k * xi).cos() * (k * eta).sinh();
            y += a * (k * xi).sin() * (k * eta).cosh();
        }
        (s.a * x, s.a * y)
    }

    /// (x, y) in metres, k0 = 1 -> (longitude from the central meridian, latitude) in degrees.
    pub(super) fn inverse(x: f64, y: f64) -> (f64, f64) {
        let s = series();
        let (xi, eta) = (y / s.a, x / s.a);
        let (mut xi1, mut eta1) = (xi, eta);
        for (j, b) in s.beta.iter().enumerate() {
            let k = 2.0 * (j + 1) as f64;
            xi1 -= b * (k * xi).sin() * (k * eta).cosh();
            eta1 -= b * (k * xi).cos() * (k * eta).sinh();
        }
        let chi = (xi1.sin() / eta1.cosh()).asin();
        let mut phi = chi;
        for (j, d) in s.delta.iter().enumerate() {
            phi += d * (2.0 * (j + 1) as f64 * chi).sin();
        }
        let lambda = (eta1.sinh() / xi1.cos()).atan();
        (lambda.to_degrees(), phi.to_degrees())
    }
}

/// Lambert azimuthal equal-area on the GRS 80 ellipsoid (Snyder, oblique aspect).
mod laea {
    use super::{A, F};

    fn e2() -> f64 {
        F * (2.0 - F)
    }

    fn q(sin_phi: f64) -> f64 {
        let e2 = e2();
        let e = e2.sqrt();
        (1.0 - e2)
            * (sin_phi / (1.0 - e2 * sin_phi * sin_phi)
                - (1.0 / (2.0 * e)) * ((1.0 - e * sin_phi) / (1.0 + e * sin_phi)).ln())
    }

    struct Constants {
        rq: f64,
        d: f64,
        sin_b0: f64,
        cos_b0: f64,
        qp: f64,
    }

    fn constants(lat0: f64) -> Constants {
        let e2 = e2();
        let qp = q(1.0);
        let phi0 = lat0.to_radians();
        let b0 = (q(phi0.sin()) / qp).asin();
        let rq = A * (qp / 2.0).sqrt();
        let d = A * (phi0.cos() / (1.0 - e2 * phi0.sin().powi(2)).sqrt()) / (rq * b0.cos());
        Constants {
            rq,
            d,
            sin_b0: b0.sin(),
            cos_b0: b0.cos(),
            qp,
        }
    }

    pub(super) fn forward(lat0: f64, dlon: f64, lat: f64) -> (f64, f64) {
        let c = constants(lat0);
        let beta = (q(lat.to_radians().sin()) / c.qp).asin();
        let (sb, cb) = beta.sin_cos();
        let (sl, cl) = dlon.to_radians().sin_cos();
        let b = c.rq * (2.0 / (1.0 + c.sin_b0 * sb + c.cos_b0 * cb * cl)).sqrt();
        (
            b * c.d * cb * sl,
            (b / c.d) * (c.cos_b0 * sb - c.sin_b0 * cb * cl),
        )
    }

    pub(super) fn inverse(lat0: f64, x: f64, y: f64) -> (f64, f64) {
        let c = constants(lat0);
        let rho = ((x / c.d).powi(2) + (c.d * y).powi(2)).sqrt();
        if rho == 0.0 {
            return (0.0, lat0);
        }
        let ce = 2.0 * (rho / (2.0 * c.rq)).asin();
        let (sc, cc) = ce.sin_cos();
        let beta = (cc * c.sin_b0 + c.d * y * sc * c.cos_b0 / rho).asin();
        let lambda = (x * sc).atan2(c.d * rho * c.cos_b0 * cc - c.d * c.d * y * c.sin_b0 * sc);
        let e2 = e2();
        let (e4, e6) = (e2 * e2, e2 * e2 * e2);
        let phi = beta
            + (e2 / 3.0 + 31.0 * e4 / 180.0 + 517.0 * e6 / 5040.0) * (2.0 * beta).sin()
            + (23.0 * e4 / 360.0 + 251.0 * e6 / 3780.0) * (4.0 * beta).sin()
            + (761.0 * e6 / 45360.0) * (6.0 * beta).sin();
        (lambda.to_degrees(), phi.to_degrees())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::point;

    fn epsg(code: u32) -> Crs {
        Crs::Other(format!("{EPSG}{code}"))
    }

    /// #1033: only Lambert 72 goes through the BD72 grid, and a stamp of other data stays
    /// current whatever the grid, as one of an earlier grid does for data without Lambert 72.
    #[test]
    fn stamps_name_the_grid_only_for_bd72_data() {
        assert!(uses_bd72_grid(&epsg(31370)));
        assert!(uses_bd72_grid(&Crs::Other(format!("{EPSG}031370"))));
        for other in [3812, 32631, 2193, 4326] {
            assert!(!uses_bd72_grid(&epsg(other)), "{other}");
        }
        assert!(!uses_bd72_grid(&Crs::Crs84));
        let version = u64::from(TRANSFORM_VERSION);
        let marker = transform_stamp_for(false);
        assert_eq!(marker, version | 0xffff_ffff << 32);
        assert_eq!(transform_stamp_for(true), transform_stamp());
        assert_eq!(
            describe_transform_stamp(marker),
            "version 2, no BD72 geometry"
        );
        let never = |_| -> bool { unreachable!("asked what it holds") };
        assert!(stamp_is_current(marker, never));
        assert!(stamp_is_current(transform_stamp(), never));
        let other_grid = version | 0x1234 << 32;
        assert!(stamp_is_current(other_grid, |_| false));
        assert!(!stamp_is_current(other_grid, |a| a == Affected::Bd72Grid));
        assert!(!stamp_is_current(version + 1, never));
        assert!(!stamp_is_current((version + 1) | 0xffff_ffff << 32, never));
        assert!(!stamp_is_current(0, never));
        // Version 1 converted EPSG:4087 otherwise (#2053), and nothing else.
        let grid = transform_stamp() >> 32 << 32;
        for before in [1 | 0xffff_ffff << 32, 1 | grid, 1 | 0x1234 << 32] {
            assert!(stamp_is_current(before, |_| false));
            assert!(!stamp_is_current(before, |a| a == Affected::Version1));
        }
        assert!(stamp_is_current(1 | grid, |a| a == Affected::Bd72Grid));
        assert!(!stamp_is_current(1 | 0x1234 << 32, |a| a == Affected::Bd72Grid));
        for (code, affected) in [(4087, true), (32662, true), (4088, false), (3395, false)] {
            assert_eq!(Affected::Version1.includes(&epsg(code)), affected, "{code}");
            assert_eq!(Affected::Version1.includes_code(code), affected, "{code}");
        }
        assert!(!Affected::Version1.includes(&Crs::Crs84));
    }

    fn close(a: Coord<f64>, b: Coord<f64>, tol: f64) -> bool {
        (a.x - b.x).abs() <= tol && (a.y - b.y).abs() <= tol
    }

    fn pt(g: Geometry<f64>) -> Coord<f64> {
        let Geometry::Point(p) = g else { panic!() };
        p.0
    }

    #[test]
    fn bd72_lambert_goes_through_the_grid() {
        // A grid of one shift over Belgium: Lambert 72 is projected on BD72 without the
        // 7-parameter shift, then moved by the grid's offsets (#527).
        let grid = crate::grid::Grid::constant([2.0, 49.0, 7.0, 52.0], -3.6, 7.2);
        let (lcc, longlat) = bd72_projs().unwrap();
        let c = Coord {
            x: 150_000.0,
            y: 170_000.0,
        };
        let (lon, lat) = proj4(lcc, longlat, (c.x, c.y));
        let moved = bd72_inverse_with(c, &grid).unwrap();
        let expected = Coord {
            x: lon.to_degrees() + 0.002,
            y: lat.to_degrees() - 0.001,
        };
        assert!(close(moved, expected, 1e-9), "{moved:?}");
        let back = bd72_forward_with(moved, &grid).unwrap();
        assert!(close(back, c, 1e-5), "{back:?}");
        // Outside the grid, no answer: the 7-parameter shift is used instead.
        let far = Coord { x: 10.0, y: 60.0 };
        assert_eq!(bd72_forward_with(far, &grid), None);
        // Only Lambert 72 uses it.
        let lambert_2008 = crate::national::NATIONAL
            .iter()
            .position(|n| n.code == 3812)
            .unwrap();
        assert!(bd72_grid_for(lambert_2008).is_none());
    }

    /// With the grid built in (PROJ-data's `be_ign_bd72lb72_etrs89lb08.tif`, #1033), Lambert
    /// 72 gives PROJ 9.4's EPSG:31370 → EPSG:4258 (the grid, EPSG:8369) to the millimetre.
    /// 30,000 random points across Belgium agreed to 0.01 mm (#527).
    #[test]
    fn bd72_grid_matches_proj() {
        let grid = bundled_bd72_grid().unwrap();
        // Lambert 72 x, y; ETRS89 longitude, latitude; Lambert 2008 x, y.
        let reference: [[f64; 6]; 8] = [
            [
                293_751.812,
                233_602.095,
                6.434_260_285_2,
                51.394_127_417_0,
                793_742.809_51,
                733_619.266_85,
            ],
            [
                240_396.206,
                173_944.206,
                5.652_987_708_0,
                50.868_832_977_0,
                740_394.722_76,
                673_955.399_46,
            ],
            [
                208_499.654,
                52_978.100,
                5.181_070_715_9,
                49.785_463_964_4,
                708_512.678_16,
                552_986.402_84,
            ],
            [
                236_421.599,
                88_405.290,
                5.576_749_787_8,
                50.100_531_207_1,
                736_430.191_65,
                588_416.616_85,
            ],
            [
                232_473.557,
                17_642.499,
                5.506_411_352_4,
                49.464_973_423_2,
                732_490.740_77,
                517_653.988_06,
            ],
            [
                66_582.213,
                81_340.089,
                3.204_258_982_7,
                50.037_463_062_6,
                566_593.085_51,
                581_331.124_56,
            ],
            [
                152_648.692,
                245_961.301,
                4.406_923_709_3,
                51.523_181_636_6,
                652_639.483_67,
                745_961.522_70,
            ],
            [
                254_166.966,
                237_220.208,
                5.866_718_273_6,
                51.435_176_326_7,
                754_157.880_43,
                737_232.637_61,
            ],
        ];
        let lambert_2008 = projection(&epsg(3812)).unwrap();
        for r in reference {
            let l72 = Coord { x: r[0], y: r[1] };
            let ll = bd72_inverse_with(l72, &grid).unwrap();
            // A ten-millionth of a degree is about a centimetre.
            assert!(
                close(ll, Coord { x: r[2], y: r[3] }, 1e-8),
                "{ll:?} for {r:?}"
            );
            let l08 = forward(lambert_2008, ll);
            assert!(
                close(l08, Coord { x: r[4], y: r[5] }, 0.001),
                "{l08:?} for {r:?}"
            );
            let back = bd72_forward_with(inverse(lambert_2008, l08), &grid).unwrap();
            assert!(close(back, l72, 0.001), "{back:?} for {r:?}");
            // With no option, the conversions themselves, to 0.01 mm (the references' last
            // digit; 1e-10° is about 0.01 mm).
            let p = Geometry::Point(point!(x: r[0], y: r[1]));
            if std::env::var_os("TRIPLETRAIL_BD72_GRID").is_none() {
                let ll = pt(transform(&p, &epsg(31370), &Crs::Crs84).unwrap());
                assert!(
                    close(ll, Coord { x: r[2], y: r[3] }, 1.5e-10),
                    "{ll:?} for {r:?}"
                );
                let l08 = pt(transform(&p, &epsg(31370), &epsg(3812)).unwrap());
                assert!(
                    close(l08, Coord { x: r[4], y: r[5] }, 0.000_02),
                    "{l08:?} for {r:?}"
                );
                let back = Geometry::Point(point!(x: r[4], y: r[5]));
                let l72 = pt(transform(&back, &epsg(3812), &epsg(31370)).unwrap());
                assert!(
                    close(l72, Coord { x: r[0], y: r[1] }, 0.000_02),
                    "{l72:?} for {r:?}"
                );
            }
        }
    }

    #[test]
    fn laea_matches_epsg_guidance_example() {
        // IOGP Guidance Note 7-2, EPSG:3035 example: 50°N 5°E.
        let g = Geometry::Point(point!(x: 5.0, y: 50.0));
        let p = pt(transform(&g, &Crs::Crs84, &epsg(3035)).unwrap());
        assert!(
            close(
                p,
                Coord {
                    x: 3_962_799.45,
                    y: 2_999_718.85
                },
                0.05
            ),
            "{p:?}"
        );
    }

    #[test]
    fn utm_on_the_central_meridian_and_equator() {
        let g = Geometry::Point(point!(x: 15.0, y: 0.0));
        let p = pt(transform(&g, &Crs::Crs84, &epsg(32633)).unwrap());
        assert!(
            close(
                p,
                Coord {
                    x: 500_000.0,
                    y: 0.0
                },
                1e-6
            ),
            "{p:?}"
        );
    }

    #[test]
    fn matches_proj() {
        // Reference values from PROJ 9 (pyproj, EPSG:4326 -> target, always_xy).
        let cases = [
            (25832, (10.752245, 59.910840), (597991.4372, 6642778.3565)),
            (32633, (18.95, 69.65), (653210.0895, 7731796.8304)),
            (3006, (18.06, 59.33), (674079.2566, 6580798.3872)),
            (3857, (10.75, 59.91), (1196684.5260, 8379727.5819)),
            (3035, (5.0, 50.0), (3962799.4510, 2999718.8532)),
            (32735, (27.75, -29.955), (572369.4217, 6685964.4803)),
        ];
        for (code, (lon, lat), (x, y)) in cases {
            let g = Geometry::Point(point!(x: lon, y: lat));
            let p = pt(transform(&g, &Crs::Crs84, &epsg(code)).unwrap());
            assert!(close(p, Coord { x, y }, 0.01), "{code}: {p:?}");
        }
    }

    #[test]
    fn round_trips() {
        for code in [3857, 32632, 32633, 32735, 25833, 3006, 3035] {
            for (lon, lat) in [(10.75, 59.91), (5.32, 60.39), (18.95, 69.65), (2.35, 48.85)] {
                let crs = epsg(code);
                let (lon, lat) = if code == 32735 {
                    (lon + 17.0, -lat / 2.0)
                } else {
                    (lon, lat)
                };
                let g = Geometry::Point(point!(x: lon, y: lat));
                let there = transform(&g, &Crs::Crs84, &crs).unwrap();
                let back = pt(transform(&there, &crs, &Crs::Epsg4326).unwrap());
                assert!(
                    close(back, Coord { x: lon, y: lat }, 1e-8),
                    "{code}: {back:?}"
                );
            }
        }
    }

    /// `(EPSG code, lon, lat, x, y)` computed by PROJ 9.8 (pyproj) from the same definitions.
    const REFERENCE: &[(u32, f64, f64, f64, f64)] = &[
        (
            31370,
            4.45,
            50.504999999999995,
            // Through the BD72 grid built in (PROJ 9.4 with it, #1033).
            155_763.911_488,
            132_693.407_827,
        ),
        (
            3812,
            4.45,
            50.504999999999995,
            655767.9695613892,
            632694.7821491045,
        ),
        (
            2154,
            0.2600000000000007,
            46.355000000000004,
            489353.58775158133,
            6587552.204045072,
        ),
        (
            27572,
            1.6800000000000002,
            46.735,
            549826.6306522982,
            2192990.7121902495,
        ),
        (3942, 4.285, 42.19, 1806133.464641465, 1221898.9166579738),
        (3943, 2.93, 43.17, 1694308.3555044443, 2218886.832639388),
        (3944, 2.96, 43.96, 1696789.8710242882, 3195556.6834046254),
        (3945, 3.125, 45.0, 1709855.0089266587, 4200007.601723443),
        (3946, 2.475, 46.0, 1659335.5353398635, 5200134.0201074025),
        (
            3947,
            1.4300000000000002,
            47.0,
            1580610.273100607,
            6201196.378340442,
        ),
        (
            3948,
            1.6800000000000002,
            48.0,
            1601507.7594183618,
            7200843.179309284,
        ),
        (
            3949,
            1.6800000000000002,
            49.0,
            1603426.3502429728,
            8200839.6210153755,
        ),
        (
            3950,
            3.0250000000000004,
            50.07,
            1701789.6383209554,
            9207785.717349734,
        ),
        (28992, 5.21, 52.225, 142892.19257513565, 470783.86722838413),
        (
            2169,
            6.130000000000001,
            49.815,
            77255.99396064326,
            97842.85114717588,
        ),
        (
            31466,
            6.6850000000000005,
            51.46,
            2547649.711944682,
            5703045.701209401,
        ),
        (
            31467,
            9.004999999999999,
            51.18000000000001,
            3500423.0305487677,
            5671670.909857799,
        ),
        (
            31468,
            12.004999999999999,
            50.99,
            4500456.149219688,
            5650531.594951074,
        ),
        (31469, 13.67, 48.745, 5402325.267489697, 5401677.636285636),
        (
            4647,
            9.004999999999999,
            51.370000000000005,
            32500348.05019652,
            5690971.606736347,
        ),
        (
            5650,
            13.305,
            51.245000000000005,
            33381693.719118673,
            5678435.226906829,
        ),
        (2056, 8.225, 46.81, 2660019.1118579195, 1184616.1678398626),
        (21781, 8.225, 46.81, 660019.1118579194, 184616.16783986264),
        (
            31287,
            13.350000000000001,
            47.71,
            401306.8256351997,
            423398.18346883514,
        ),
        (
            31254,
            10.684999999999999,
            47.19,
            26674.954644998856,
            227959.91257501766,
        ),
        (31255, 13.335, 47.595, 181.4285105365985, 272918.6186108487),
        (
            31256,
            16.0,
            47.790000000000006,
            -24888.57232670043,
            294643.41142402776,
        ),
        (
            31257,
            10.684999999999999,
            47.19,
            176674.95464499886,
            227959.91257501766,
        ),
        (31258, 13.335, 47.595, 450181.4285105366, 272918.6186108487),
        (
            31259,
            16.0,
            47.790000000000006,
            725111.4276732996,
            294643.41142402776,
        ),
        (
            3416,
            13.350000000000001,
            47.71,
            401250.2908077099,
            423340.5570879366,
        ),
        (
            27700,
            -3.5,
            55.379999999999995,
            305055.40550976736,
            610582.4481918588,
        ),
        (2157, -7.95, 53.41, 603324.3765559805, 739986.4340746693),
        (29903, -7.95, 53.41, 203374.16321622807, 239960.74007143913),
        (3007, 12.02, 58.435, 151168.28067387955, 6479733.786659077),
        (
            3008,
            13.454999999999998,
            58.78,
            147397.13250546544,
            6518163.451093328,
        ),
        (
            3009,
            14.844999999999999,
            58.785,
            141035.86069809148,
            6518729.903527869,
        ),
        (3010, 16.52, 59.205, 151142.66582960103, 6565505.620848638),
        (3011, 18.345, 59.68, 169436.55093583668, 6618472.273037763),
        (3012, 13.74, 62.97, 124130.54365610614, 6985143.2851961935),
        (3013, 15.335, 62.785, 128816.37905029746, 6964488.905308066),
        (3014, 16.675, 64.655, 122525.00974195829, 7172999.661263187),
        (3015, 18.7, 61.515, 147338.53632143553, 6822882.759007674),
        (
            3016,
            19.68,
            66.25999999999999,
            124383.34672026377,
            7351948.247889037,
        ),
        (3017, 21.27, 65.72, 127967.2137075571, 7291701.798851329),
        (3018, 23.01, 66.815, 139451.7546358816, 7413742.860812734),
        (3067, 25.335, 64.465, 419924.39978573413, 7149882.0006198855),
        (2180, 19.145, 52.465, 509847.90053546167, 511024.242654006),
        (2176, 15.32, 52.805, 5521578.889627086, 5852517.238459874),
        (2177, 18.0, 52.66, 6500000.0, 5836334.701093706),
        (2178, 21.0, 51.82, 7500000.0, 5742873.498941285),
        (2179, 23.325, 51.705, 8453342.081782231, 5730294.963535688),
        (
            5514,
            17.325,
            49.394999999999996,
            -544006.6689109321,
            -1144002.81178548,
        ),
        (3763, -7.875, 39.555, 22183.2869197783, -12542.933773017621),
        (3003, 8.965, 41.785, 1497117.608433237, 4625918.3801927455),
        (3004, 15.495, 40.93, 2561682.5927382475, 4531111.834827556),
        (23700, 19.505, 47.16, 684692.7847029, 201865.84220322352),
        (
            3794,
            14.995000000000001,
            46.150000000000006,
            499613.7700829212,
            112247.58014518023,
        ),
        (3765, 16.43, 44.44, 494427.7816159777, 4922223.758357072),
        (
            3844,
            25.835,
            45.855000000000004,
            564954.2243085932,
            484257.9440907544,
        ),
        (
            3301,
            24.285,
            58.760000000000005,
            516493.16075571533,
            6513417.968162374,
        ),
        (3059, 23.65, 56.88, 478669.909704032, 304082.77423819713),
        (3346, 22.92, 55.17, 431194.03974992706, 6115464.679789118),
        (
            2100,
            23.935000000000002,
            38.315,
            494168.08116862935,
            4240480.130834421,
        ),
        (
            3034,
            4.625,
            54.665000000000006,
            3664622.8977630353,
            3098904.2726719077,
        ),
    ];

    /// Every national CRS converts as PROJ does (to a millimetre), and back.
    #[test]
    fn national_crss_match_proj() {
        assert_eq!(REFERENCE.len(), crate::national::NATIONAL.len());
        for &(code, lon, lat, x, y) in REFERENCE {
            let crs = epsg(code);
            assert!(is_supported(&crs), "{code} not readable");
            let g = Geometry::Point(point!(x: lon, y: lat));
            let there = transform(&g, &Crs::Crs84, &crs).unwrap();
            let p = pt(there.clone());
            assert!(close(p, Coord { x, y }, 0.001), "{code}: {p:?} vs {x} {y}");
            let back = pt(transform(&there, &crs, &Crs::Crs84).unwrap());
            // Iterated inverses (Swiss oblique Mercator) are good to a centimetre.
            assert!(
                close(back, Coord { x: lon, y: lat }, 1e-7),
                "{code}: back {back:?}"
            );
        }
    }

    /// Belgian Lambert 72 and 2008 of the same place, and between each other: the BD72
    /// grid (EPSG:8369; the 7-parameter shift EPSG:15929 without it) moves it by about 100 m.
    #[test]
    fn belgian_lambert() {
        // Brussels, Grand-Place.
        let g = Geometry::Point(point!(x: 4.352367, y: 50.846717));
        let l72 = transform(&g, &Crs::Crs84, &epsg(31370)).unwrap();
        let l08 = transform(&g, &Crs::Crs84, &epsg(3812)).unwrap();
        // PROJ with the EPSG registry's best transformations: for Lambert 72 the BD72 grid,
        // built in (PROJ 9.4 with it; 148,846.056, 170,701.569 without, #1033).
        let p = pt(l72.clone());
        let expected = Coord {
            x: 148_846.027,
            y: 170_701.447,
        };
        assert!(close(p, expected, 0.01), "{p:?}");
        let q = pt(l08.clone());
        let expected = Coord {
            x: 648_845.669,
            y: 670_701.837,
        };
        assert!(close(q, expected, 0.01), "{q:?}");
        let via = pt(transform(&l72, &epsg(31370), &epsg(3812)).unwrap());
        assert!(close(via, q, 0.001), "{via:?}");
    }

    /// Projected CRSs of the EPSG registry outside the national table, against PROJ 9.8
    /// (pyproj, `always_xy`): New Zealand TM, New York Long Island in US feet, and polar
    /// stereographic; each back to longitude/latitude.
    #[test]
    fn registry_crss_match_proj() {
        for (code, lon, lat, x, y) in [
            (2193, 174.7762, -41.2865, 1_748_735.553, 5_427_916.479),
            (2263, -73.9857, 40.7484, 988_212.237, 211_939.279),
            (3413, -45.0, 75.0, 0.0, -1_633_879.497),
        ] {
            let g = Geometry::Point(point!(x: lon, y: lat));
            let there = transform(&g, &Crs::Crs84, &epsg(code)).unwrap();
            let p = pt(there.clone());
            assert!(close(p, Coord { x, y }, 0.01), "{code}: {p:?}");
            let back = pt(transform(&there, &epsg(code), &Crs::Crs84).unwrap());
            assert!(
                close(back, Coord { x: lon, y: lat }, 1e-7),
                "{code}: {back:?}"
            );
        }
    }

    /// The projections of the whole world against PROJ 9.8 (pyproj, `always_xy`), to a
    /// millimetre and back: Mercator on the ellipsoid, and equidistant cylindrical on the
    /// ellipsoid (EPSG method 1028, #2053) and on a sphere.
    #[test]
    fn world_cylindrical_crss_match_proj() {
        let points = [(4.7005, 50.8814), (-60.5, -33.25), (170.0, 75.0)];
        for (codes, expected) in [
            (
                &[4087, 32662, 32663][..],
                [
                    (523_257.266, 5_638_891.811),
                    (-6_734_829.193, -3_680_474.714),
                    (18_924_313.434, 8_326_937.587),
                ],
            ),
            (
                &[4088, 3786],
                [
                    (522_672.327, 5_657_759.756),
                    (-6_727_300.453, -3_697_235.373),
                    (18_903_158.299, 8_339_628.661),
                ],
            ),
            (
                &[3395],
                [
                    (523_257.266, 6_567_170.273),
                    (-6_734_829.193, -3_905_107.921),
                    (18_924_313.434, 12_890_914.137),
                ],
            ),
            (
                &[3832],
                [
                    (-16_174_666.352, 6_567_170.273),
                    (16_642_263.873, -3_905_107.921),
                    (2_226_389.815, 12_890_914.137),
                ],
            ),
        ] {
            for &code in codes {
                for ((lon, lat), (x, y)) in points.into_iter().zip(expected) {
                    let g = Geometry::Point(point!(x: lon, y: lat));
                    let there = transform(&g, &Crs::Crs84, &epsg(code)).unwrap();
                    let p = pt(there.clone());
                    assert!(close(p, Coord { x, y }, 1.1e-3), "{code}: {p:?}");
                    let back = pt(transform(&there, &epsg(code), &Crs::Crs84).unwrap());
                    let there = Coord { x: lon, y: lat };
                    assert!(close(back, there, 1e-8), "{code}: {back:?}");
                }
            }
        }
        // The poles, and nothing past them.
        let pole = Geometry::Point(point!(x: 0.0, y: 90.0));
        let there = transform(&pole, &Crs::Crs84, &epsg(4087)).unwrap();
        assert!((pt(there.clone()).y - 10_001_965.729).abs() < 1e-3);
        let back = pt(transform(&there, &epsg(4087), &Crs::Crs84).unwrap());
        assert!((back.y - 90.0).abs() < 1e-8, "{back:?}");
        let past = Geometry::Point(point!(x: 0.0, y: 10_002_000.0));
        assert_eq!(transform(&past, &epsg(4087), &Crs::Crs84), None);
    }

    /// NAD27 through its mean 3-parameter shift (good to about 10 m in the contiguous US);
    /// a CRS on the antimeridian back to a longitude from -180 to 180; codes whose axes point
    /// south and west, or that `proj4rs` gets wrong, left out (#755).
    #[test]
    fn registry_edge_cases() {
        let g = Geometry::Point(point!(x: -75.0, y: 40.0));
        let p = pt(transform(&g, &Crs::Crs84, &epsg(26718)).unwrap());
        assert!(
            close(
                p,
                Coord {
                    x: 499_966.330,
                    y: 4_427_545.846
                },
                15.0
            ),
            "{p:?}"
        );
        for lon in [179.5, -179.5] {
            let g = Geometry::Point(point!(x: lon, y: 60.0));
            let there = transform(&g, &Crs::Crs84, &epsg(2636)).unwrap();
            let back = pt(transform(&there, &epsg(2636), &Crs::Crs84).unwrap());
            assert!(close(back, Coord { x: lon, y: 60.0 }, 1e-7), "{back:?}");
        }
        let g = Geometry::Point(point!(x: 179.5, y: 60.0));
        let p = pt(transform(&g, &Crs::Crs84, &epsg(2636)).unwrap());
        assert!(
            close(
                p,
                Coord {
                    x: 471_946.853,
                    y: 6_654_300.955
                },
                1.0
            ),
            "{p:?}"
        );
        for code in [5513, 2065, 8044, 8045, 3167, 3303] {
            assert!(!is_supported(&epsg(code)), "{code}");
        }
        // EPSG:5514, Krovak East North, stays.
        assert!(is_supported(&epsg(5514)));
    }

    /// The SRS catalogue knows a registry code exactly when the transforms convert it.
    #[test]
    fn catalogue_and_transforms_agree() {
        let wrong: Vec<u32> = (1024..=32767u32)
            .filter(|&code| {
                let crs = crs_from_iri(&format!("{EPSG}{code}"));
                crate::srs::lookup(&format!("EPSG:{code}")).is_some() != is_supported(&crs)
            })
            .collect();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    #[test]
    fn unsupported_crs_is_none() {
        let g = Geometry::Point(point!(x: 1.0, y: 2.0));
        assert!(transform(&g, &Crs::Crs84, &epsg(9_999_999)).is_none());
        // Longitude/latitude of another datum: its axis order is not in the registry's
        // definition.
        assert!(transform(&g, &Crs::Crs84, &epsg(4269)).is_none());
    }

    /// The hash of what the transformations to CRS84 read (#522): the national CRSs, the
    /// registry's definitions and the shifts added to them. A change fails here until
    /// [`TRANSFORM_VERSION`] is bumped and the pair below updated (frame boxes saved by a
    /// store are then recomputed).
    #[test]
    fn the_transform_version_is_pinned() {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes.iter().chain([0xff].iter()) {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        for n in crate::national::NATIONAL {
            eat(&n.code.to_le_bytes());
            eat(n.proj4.as_bytes());
        }
        for code in 1..=u32::from(u16::MAX) {
            if let Some(def) = crs_definitions::from_code(code as u16) {
                eat(&code.to_le_bytes());
                eat(def.proj4.as_bytes());
            }
        }
        eat(NAD27.as_bytes());
        for code in REGISTRY_SKIP {
            eat(&code.to_le_bytes());
        }
        for code in EQUIDISTANT_CYLINDRICAL {
            eat(&code.to_le_bytes());
        }
        // The versions of the crates that transform (#523): an update fails here too, so
        // that a change of their code, which the definitions above do not show, bumps the
        // version once checked.
        let lock = include_str!("../../../Cargo.lock");
        for name in ["proj4rs", "crs-definitions"] {
            let at = lock
                .find(&format!("name = \"{name}\"\nversion = "))
                .unwrap_or_else(|| panic!("{name} in Cargo.lock"));
            let version = lock[at..].lines().nth(1).unwrap();
            eat(version.as_bytes());
        }
        eat(&FRAME_EDGE.to_le_bytes());
        eat(&FRAME_PAD.to_le_bytes());
        eat(&POLAR.to_le_bytes());
        eat(&FRAME_POLE_PAD.to_le_bytes());
        assert_eq!(
            (TRANSFORM_VERSION, format!("{h:016x}")),
            (2, "003b7cf76b9b94c6".to_owned()),
            "the transformations changed: bump TRANSFORM_VERSION and pin the new hash"
        );
    }

    /// #522: a projected geometry's box in the lon/lat frame holds its transformed vertices
    /// and the points of its edges in between; none for a geographic CRS, a vertex that does
    /// not transform or a box wider than 180 degrees.
    #[test]
    fn frame_boxes() {
        use geo::{line_string, polygon};
        let epsg = |code: u32| Crs::Other(format!("{EPSG}{code}"));
        // A Lambert 72 square around Brussels.
        let square: Geometry<f64> = polygon![
            (x: 140_000.0, y: 160_000.0), (x: 160_000.0, y: 160_000.0),
            (x: 160_000.0, y: 180_000.0), (x: 140_000.0, y: 180_000.0),
        ]
        .into();
        let b = frame_box(&square, &epsg(31370)).unwrap();
        let moved = transform(&square, &epsg(31370), &Crs::Crs84).unwrap();
        let r = geo::BoundingRect::bounding_rect(&moved).unwrap();
        assert!(b[0] < r.min().x && b[1] < r.min().y && b[2] > r.max().x && b[3] > r.max().y);
        assert!(
            b[0] > r.min().x - 0.01 && b[3] < r.max().y + 0.01,
            "{b:?} {r:?}"
        );
        // A UTM 31N line along a parallel bulges north between its ends: the densified edge
        // holds the bulge.
        let line: Geometry<f64> =
            line_string![(x: 200_000.0, y: 5_600_000.0), (x: 800_000.0, y: 5_600_000.0)].into();
        let b = frame_box(&line, &epsg(32631)).unwrap();
        let ends = transform(&line, &epsg(32631), &Crs::Crs84).unwrap();
        let r = geo::BoundingRect::bounding_rect(&ends).unwrap();
        let middle = transform(
            &geo::Point::new(500_000.0, 5_600_000.0).into(),
            &epsg(32631),
            &Crs::Crs84,
        )
        .unwrap();
        let Geometry::Point(m) = middle else { panic!() };
        assert!(m.y() > r.max().y + 0.01, "the middle is north of the ends");
        assert!(b[3] >= m.y(), "{b:?} {m:?}");
        // Near a pole, against the edge sampled every centimetre: a kilometre 10 km from
        // the south pole (polar stereographic), and 5 km from the north pole (UPS North).
        for (code, a, z) in [
            (3031, (10_000.0, -500.0), (10_000.0, 500.0)),
            (
                32661,
                (2_005_000.0, 1_999_500.0),
                (2_005_000.0, 2_000_500.0),
            ),
            (3995, (20_000.0, -400.0), (20_000.0, 400.0)),
        ] {
            let edge: Geometry<f64> = geo::Line::new(a, z).into();
            let b = frame_box(&edge, &epsg(code)).unwrap();
            let fine: Geometry<f64> = geo::MultiPoint::from(
                (0..=100_000)
                    .map(|i| {
                        let t = f64::from(i) / 100_000.0;
                        (a.0 + (z.0 - a.0) * t, a.1 + (z.1 - a.1) * t)
                    })
                    .collect::<Vec<_>>(),
            )
            .into();
            let moved = transform(&fine, &epsg(code), &Crs::Crs84).unwrap();
            let r = geo::BoundingRect::bounding_rect(&moved).unwrap();
            assert!(
                b[0] <= r.min().x && b[1] <= r.min().y && b[2] >= r.max().x && b[3] >= r.max().y,
                "EPSG:{code}: {b:?} {r:?}"
            );
        }
        // Geographic: none.
        assert_eq!(frame_box(&square, &Crs::Crs84), None);
        assert_eq!(frame_box(&square, &Crs::Epsg4326), None);
        // A vertex that does not transform.
        let far: Geometry<f64> = geo::Point::new(1e8, 1e8).into();
        assert_eq!(frame_box(&far, &epsg(3035)), None);
        // One whose longitude leaves the globe (Web Mercator far east of the antimeridian).
        assert_eq!(frame_box(&far, &epsg(3857)), None);
        // Web Mercator across the whole world: wider than 180 degrees.
        let world: Geometry<f64> =
            line_string![(x: -19_000_000.0, y: 0.0), (x: 19_000_000.0, y: 0.0)].into();
        assert_eq!(frame_box(&world, &epsg(3857)), None);
        // An empty geometry, and a CRS without a transform.
        let empty: Geometry<f64> = geo::MultiPoint::<f64>(vec![]).into();
        assert_eq!(frame_box(&empty, &epsg(31370)), None);
        assert_eq!(
            frame_box(&square, &Crs::Other("http://example.com/crs".into())),
            None
        );
    }
}
