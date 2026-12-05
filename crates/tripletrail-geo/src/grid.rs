//! Horizontal datum-shift grids (#527), read without PROJ: NTv2 (`.gsb`) and PROJ's GeoTIFF
//! form of it (`.tif`, as PROJ-data publishes the grids). A grid gives, at each node, the
//! latitude and longitude offsets from its source datum to its target datum; between nodes
//! they are interpolated bilinearly, as PROJ does.
//!
//! Only the Belgian BD72 → ETRS89 grid (EPSG:8369, `bd72lb72_etrs89lb08.gsb`, or PROJ's
//! `be_ign_bd72lb72_etrs89lb08.tif`) is used, for Belgian Lambert 72 (EPSG:31370): PROJ-data's
//! GeoTIFF is built in (CC BY 4.0, with attribution in NOTICE, #1033), and a user's file can
//! stand in for it.

use std::io::Read;
use std::path::Path;

/// A datum-shift grid: one or more subgrids, the finest that holds a point giving its shift.
#[derive(Debug, Clone)]
pub struct Grid {
    subgrids: Vec<Subgrid>,
}

impl Grid {
    /// A hash of the grid's nodes (FNV-1a, never 0), for the transform stamp of the boxes a
    /// store derives with it.
    pub fn fingerprint(&self) -> u32 {
        let mut h: u32 = 0x811c_9dc5;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
            }
        };
        for g in &self.subgrids {
            for v in [g.west, g.south, g.dlon, g.dlat] {
                eat(&v.to_le_bytes());
            }
            for &(a, b) in &g.shifts {
                eat(&a.to_le_bytes());
                eat(&b.to_le_bytes());
            }
        }
        h.max(1)
    }
}

/// One rectangular subgrid. Nodes are stored row by row from the south, each row from the
/// west; offsets in arc-seconds, the longitude offset positive east.
#[derive(Debug, Clone)]
struct Subgrid {
    /// The south-west node, in degrees.
    west: f64,
    south: f64,
    /// The node spacing, in degrees.
    dlon: f64,
    dlat: f64,
    cols: usize,
    rows: usize,
    /// (latitude offset, longitude offset) per node.
    shifts: Vec<(f32, f32)>,
}

impl Subgrid {
    fn east(&self) -> f64 {
        self.west + self.dlon * (self.cols - 1) as f64
    }

    fn north(&self) -> f64 {
        self.south + self.dlat * (self.rows - 1) as f64
    }

    fn holds(&self, lon: f64, lat: f64) -> bool {
        // A node spacing's millionth of slack, for a point on the edge after rounding.
        let (ex, ey) = (self.dlon * 1e-6, self.dlat * 1e-6);
        lon >= self.west - ex
            && lon <= self.east() + ex
            && lat >= self.south - ey
            && lat <= self.north() + ey
    }

    /// The offsets at `(lon, lat)`, in degrees (longitude positive east), interpolated
    /// bilinearly between the four nodes around it.
    fn shift(&self, lon: f64, lat: f64) -> (f64, f64) {
        let x = ((lon - self.west) / self.dlon).clamp(0.0, (self.cols - 1) as f64);
        let y = ((lat - self.south) / self.dlat).clamp(0.0, (self.rows - 1) as f64);
        let (i, j) = (
            (x.floor() as usize).min(self.cols.saturating_sub(2)),
            (y.floor() as usize).min(self.rows.saturating_sub(2)),
        );
        let (fx, fy) = (x - i as f64, y - j as f64);
        let at = |i: usize, j: usize| {
            let (a, b) = self.shifts[j * self.cols + i];
            (f64::from(a), f64::from(b))
        };
        let (i1, j1) = ((i + 1).min(self.cols - 1), (j + 1).min(self.rows - 1));
        let (a, b, c, d) = (at(i, j), at(i1, j), at(i, j1), at(i1, j1));
        let mix = |a: f64, b: f64, c: f64, d: f64| {
            (a * (1.0 - fx) + b * fx) * (1.0 - fy) + (c * (1.0 - fx) + d * fx) * fy
        };
        (
            mix(a.0, b.0, c.0, d.0) / 3600.0,
            mix(a.1, b.1, c.1, d.1) / 3600.0,
        )
    }
}

impl Grid {
    /// Reads an NTv2 (`.gsb`) or GeoTIFF (`.tif`) grid file.
    pub fn read(path: &Path) -> Result<Grid, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Grid::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Parses an NTv2 or GeoTIFF grid, told apart by their first bytes.
    pub fn parse(bytes: &[u8]) -> Result<Grid, String> {
        let grid = if bytes.starts_with(b"NUM_OREC") {
            ntv2(bytes)?
        } else if bytes.starts_with(b"II") || bytes.starts_with(b"MM") {
            geotiff(bytes)?
        } else {
            return Err("not an NTv2 (.gsb) or GeoTIFF (.tif) grid".into());
        };
        if grid.subgrids.is_empty() {
            return Err("the grid has no horizontal offsets".into());
        }
        Ok(grid)
    }

    /// A grid over `area` (west, south, east, north, in degrees) of the same offsets
    /// everywhere, in arc-seconds.
    #[cfg(test)]
    pub(crate) fn constant(area: [f64; 4], dlat: f32, dlon: f32) -> Grid {
        Grid {
            subgrids: vec![Subgrid {
                west: area[0],
                south: area[1],
                dlon: area[2] - area[0],
                dlat: area[3] - area[1],
                cols: 2,
                rows: 2,
                shifts: vec![(dlat, dlon); 4],
            }],
        }
    }

    /// West, south, east and north of the area the grid covers, in degrees.
    pub fn area(&self) -> [f64; 4] {
        self.subgrids.iter().fold(
            [f64::INFINITY, f64::INFINITY, -f64::INFINITY, -f64::INFINITY],
            |[w, s, e, n], g| {
                [
                    w.min(g.west),
                    s.min(g.south),
                    e.max(g.east()),
                    n.max(g.north()),
                ]
            },
        )
    }

    /// The offsets at `(lon, lat)` of the source datum, in degrees, from the finest subgrid
    /// that holds it; `None` outside the grid.
    fn shift(&self, lon: f64, lat: f64) -> Option<(f64, f64)> {
        self.subgrids
            .iter()
            .filter(|g| g.holds(lon, lat))
            .min_by(|a, b| (a.dlon * a.dlat).total_cmp(&(b.dlon * b.dlat)))
            .map(|g| g.shift(lon, lat))
    }

    /// `(lon, lat)` in degrees of the source datum, in the target datum; `None` outside the
    /// grid.
    pub fn forward(&self, lon: f64, lat: f64) -> Option<(f64, f64)> {
        let (dlat, dlon) = self.shift(lon, lat)?;
        Some((lon + dlon, lat + dlat))
    }

    /// `(lon, lat)` in degrees of the target datum, in the source datum: the point whose
    /// [`Grid::forward`] it is, found by fixed-point iteration as PROJ does; `None` outside
    /// the grid.
    pub fn inverse(&self, lon: f64, lat: f64) -> Option<(f64, f64)> {
        let (dlat, dlon) = self.shift(lon, lat)?;
        let (mut x, mut y) = (lon - dlon, lat - dlat);
        for _ in 0..10 {
            let (dlat, dlon) = self.shift(x, y).or_else(|| {
                // Just outside after a step: the edge's offsets.
                self.shift(lon, lat)
            })?;
            let (nx, ny) = (lon - dlon, lat - dlat);
            let done = (nx - x).abs() < 1e-12 && (ny - y).abs() < 1e-12;
            (x, y) = (nx, ny);
            if done {
                break;
            }
        }
        Some((x, y))
    }
}

/// A little- or big-endian reader of a byte slice, failing on a short read.
#[derive(Clone, Copy)]
struct Bytes<'a> {
    data: &'a [u8],
    big: bool,
}

impl<'a> Bytes<'a> {
    fn slice(&self, at: usize, len: usize) -> Result<&'a [u8], String> {
        at.checked_add(len)
            .and_then(|end| self.data.get(at..end))
            .ok_or_else(|| "the file is cut short".to_owned())
    }

    fn array<const N: usize>(&self, at: usize) -> Result<[u8; N], String> {
        let mut out = [0; N];
        out.copy_from_slice(self.slice(at, N)?);
        if self.big {
            out.reverse();
        }
        Ok(out)
    }

    fn u16(&self, at: usize) -> Result<u16, String> {
        self.array(at).map(u16::from_le_bytes)
    }

    fn u32(&self, at: usize) -> Result<u32, String> {
        self.array(at).map(u32::from_le_bytes)
    }

    fn f32(&self, at: usize) -> Result<f32, String> {
        self.array(at).map(f32::from_le_bytes)
    }

    fn f64(&self, at: usize) -> Result<f64, String> {
        self.array(at).map(f64::from_le_bytes)
    }
}

/// An NTv2 file: an overview header of 16-byte records (an 8-byte name and its value), then
/// per subfile a header and its nodes, 4 `f32` each (latitude and longitude offsets, their
/// accuracies), row by row from the south, each row from the east; longitudes positive west.
fn ntv2(data: &[u8]) -> Result<Grid, String> {
    let little = Bytes { data, big: false };
    let big = Bytes { data, big: true };
    let b = if little.u32(8)? == 11 {
        little
    } else if big.u32(8)? == 11 {
        big
    } else {
        return Err("not an NTv2 file: NUM_OREC is not 11".into());
    };
    let records = b.u32(8)? as usize;
    let field = |at: usize, name: &[u8]| -> Result<usize, String> {
        let got = b.slice(at, 8)?;
        if got.trim_ascii_end() == name {
            Ok(at + 8)
        } else {
            Err(format!(
                "an NTv2 record {} where {} was expected",
                String::from_utf8_lossy(got).trim_end(),
                String::from_utf8_lossy(name)
            ))
        }
    };
    let files = b.u32(field(32, b"NUM_FILE")?)? as usize;
    let unit = match b.slice(field(48, b"GS_TYPE")?, 8)?.trim_ascii_end() {
        b"SECONDS" => 1.0,
        b"MINUTES" => 60.0,
        b"DEGREES" => 3600.0,
        other => {
            return Err(format!(
                "an NTv2 unit {} TripleTrail does not know",
                String::from_utf8_lossy(other)
            ));
        }
    };
    let mut at = records * 16;
    let mut subgrids = Vec::with_capacity(files.min(64));
    for _ in 0..files {
        // In arc-seconds; longitudes positive west.
        let s_lat = b.f64(field(at + 4 * 16, b"S_LAT")?)? * unit;
        let n_lat = b.f64(field(at + 5 * 16, b"N_LAT")?)? * unit;
        let e_long = b.f64(field(at + 6 * 16, b"E_LONG")?)? * unit;
        let w_long = b.f64(field(at + 7 * 16, b"W_LONG")?)? * unit;
        let lat_inc = b.f64(field(at + 8 * 16, b"LAT_INC")?)? * unit;
        let long_inc = b.f64(field(at + 9 * 16, b"LONG_INC")?)? * unit;
        let count = b.u32(field(at + 10 * 16, b"GS_COUNT")?)? as usize;
        if !(lat_inc > 0.0 && long_inc > 0.0 && n_lat >= s_lat && w_long >= e_long) {
            return Err("an NTv2 subfile with an empty or reversed extent".into());
        }
        let rows = ((n_lat - s_lat) / lat_inc).round() as usize + 1;
        let cols = ((w_long - e_long) / long_inc).round() as usize + 1;
        if rows.checked_mul(cols) != Some(count) || rows < 2 || cols < 2 {
            return Err(format!(
                "an NTv2 subfile of {rows} × {cols} nodes that says it has {count}"
            ));
        }
        at += 11 * 16;
        b.slice(at, count * 16)?;
        let mut shifts = vec![(0.0, 0.0); count];
        for row in 0..rows {
            for col in 0..cols {
                let node = at + (row * cols + col) * 16;
                let (dlat, dlon) = (b.f32(node)? * unit as f32, b.f32(node + 4)? * unit as f32);
                // `col` counts from the east; the longitude offset is positive west.
                shifts[row * cols + (cols - 1 - col)] = (dlat, -dlon);
            }
        }
        at += count * 16;
        subgrids.push(Subgrid {
            west: -w_long / 3600.0,
            south: s_lat / 3600.0,
            dlon: long_inc / 3600.0,
            dlat: lat_inc / 3600.0,
            cols,
            rows,
            shifts,
        });
    }
    Ok(Grid { subgrids })
}

/// A GeoTIFF grid as PROJ-data publishes it (PROJ's "GTG" profile): one image per subgrid,
/// `f32` samples (latitude offset, longitude offset, …) in arc-seconds, in strips or tiles,
/// uncompressed or Deflate, with or without the floating-point predictor.
fn geotiff(data: &[u8]) -> Result<Grid, String> {
    let b = Bytes {
        data,
        big: data.starts_with(b"MM"),
    };
    match b.u16(2)? {
        42 => {}
        43 => return Err("a BigTIFF grid, which TripleTrail does not read".into()),
        _ => return Err("not a TIFF file".into()),
    }
    let mut subgrids = Vec::new();
    let mut ifd = b.u32(4)? as usize;
    let mut seen = 0;
    while ifd != 0 {
        seen += 1;
        if seen > 1000 {
            return Err("a TIFF file whose images loop".into());
        }
        let entries = b.u16(ifd)? as usize;
        let tags = Tags {
            b,
            at: ifd + 2,
            entries,
        };
        if let Some(g) = tiff_subgrid(&tags)? {
            subgrids.push(g);
        }
        ifd = b.u32(ifd + 2 + entries * 12)? as usize;
    }
    Ok(Grid { subgrids })
}

/// The tags of one TIFF image (IFD).
struct Tags<'a> {
    b: Bytes<'a>,
    at: usize,
    entries: usize,
}

impl Tags<'_> {
    /// The values of tag `code` as numbers (integers or floats), if it is there.
    fn numbers(&self, code: u16) -> Result<Option<Vec<f64>>, String> {
        let b = self.b;
        for e in 0..self.entries {
            let entry = self.at + e * 12;
            if b.u16(entry)? != code {
                continue;
            }
            let kind = b.u16(entry + 2)?;
            let count = b.u32(entry + 4)? as usize;
            let size = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => return Err(format!("a TIFF tag of unknown type {kind}")),
            };
            let len = size * count;
            let start = if len <= 4 {
                entry + 8
            } else {
                b.u32(entry + 8)? as usize
            };
            b.slice(start, len)?;
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let at = start + i * size;
                out.push(match kind {
                    1 | 2 | 7 => f64::from(b.data[at]),
                    6 => f64::from(b.data[at] as i8),
                    3 => f64::from(b.u16(at)?),
                    8 => f64::from(b.u16(at)? as i16),
                    4 => f64::from(b.u32(at)?),
                    9 => f64::from(b.u32(at)? as i32),
                    11 => f64::from(b.f32(at)?),
                    12 => b.f64(at)?,
                    5 => f64::from(b.u32(at)?) / f64::from(b.u32(at + 4)?),
                    _ => f64::from(b.u32(at)? as i32) / f64::from(b.u32(at + 4)? as i32),
                });
            }
            return Ok(Some(out));
        }
        Ok(None)
    }

    fn number(&self, code: u16) -> Result<Option<f64>, String> {
        Ok(self.numbers(code)?.and_then(|v| v.first().copied()))
    }

    fn required(&self, code: u16, name: &str) -> Result<Vec<f64>, String> {
        self.numbers(code)?
            .ok_or_else(|| format!("a TIFF grid without its {name}"))
    }

    /// Tag `code` as text (ASCII), if it is there.
    fn text(&self, code: u16) -> Result<Option<String>, String> {
        let b = self.b;
        for e in 0..self.entries {
            let entry = self.at + e * 12;
            if b.u16(entry)? != code {
                continue;
            }
            let count = b.u32(entry + 4)? as usize;
            let start = if count <= 4 {
                entry + 8
            } else {
                b.u32(entry + 8)? as usize
            };
            let raw = b.slice(start, count)?;
            let raw = raw.split(|&c| c == 0).next().unwrap_or_default();
            return Ok(Some(String::from_utf8_lossy(raw).into_owned()));
        }
        Ok(None)
    }
}

/// One `<Item …>value</Item>` of GDAL's metadata: its attributes and value.
fn gdal_items(xml: &str) -> Vec<(Vec<(String, String)>, String)> {
    let mut out = Vec::new();
    for part in xml.split("<Item").skip(1) {
        let Some((head, rest)) = part.split_once('>') else {
            continue;
        };
        let value = rest
            .split("</Item>")
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let mut attrs = Vec::new();
        let mut head = head;
        while let Some((name, rest)) = head.split_once("=\"") {
            let Some((value, rest)) = rest.split_once('"') else {
                break;
            };
            attrs.push((name.trim().to_owned(), value.to_owned()));
            head = rest;
        }
        out.push((attrs, value));
    }
    out
}

#[allow(
    clippy::too_many_lines,
    reason = "one TIFF image read in order: tags, samples, then the nodes"
)]
fn tiff_subgrid(t: &Tags) -> Result<Option<Subgrid>, String> {
    // GDAL's metadata: which sample holds which offset, in which unit and sign.
    let items = gdal_items(&t.text(42112)?.unwrap_or_default());
    let attr = |attrs: &[(String, String)], name: &str| {
        attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    let item = |name: &str, sample: Option<usize>| {
        items.iter().find_map(|(attrs, value)| {
            let s = attr(attrs, "sample").and_then(|s| s.parse::<usize>().ok());
            (attr(attrs, "name").as_deref() == Some(name) && s == sample).then(|| value.clone())
        })
    };
    if let Some(kind) = item("TYPE", None)
        && kind != "HORIZONTAL_OFFSET"
    {
        return Ok(None);
    }
    let described = |what: &str| {
        items.iter().find_map(|(attrs, value)| {
            (attr(attrs, "role").as_deref() == Some("description") && value == what)
                .then(|| attr(attrs, "sample").and_then(|s| s.parse::<usize>().ok()))
                .flatten()
        })
    };
    let lat_sample = described("latitude_offset").unwrap_or(0);
    let lon_sample = described("longitude_offset").unwrap_or(1);
    for s in [lat_sample, lon_sample] {
        if let Some(unit) = item("UNITTYPE", Some(s))
            && unit != "arc-second"
        {
            return Err(format!("a grid offset in {unit}, not arc-seconds"));
        }
    }
    let east = match item("positive_value", Some(lon_sample)).as_deref() {
        None | Some("east") => true,
        Some("west") => false,
        Some(other) => return Err(format!("a longitude offset positive {other}")),
    };
    // The source and target datums, where the file names them.
    let keys = t.numbers(34735)?.unwrap_or_default();
    let key = |id: f64| {
        keys.chunks_exact(4)
            .skip(1)
            .find(|k| k[0] == id && k[1] == 0.0)
            .map(|k| k[3])
    };
    if let Some(source) = key(2048.0)
        && source != 4313.0
    {
        return Err(format!(
            "a grid from EPSG:{source}, not from BD72 (EPSG:4313)"
        ));
    }
    if let Some(target) = item("target_crs_epsg_code", None)
        && target != "4258"
    {
        return Err(format!(
            "a grid to EPSG:{target}, not to ETRS89 (EPSG:4258)"
        ));
    }

    let cols = t.number(256)?.ok_or("a TIFF grid without its width")? as usize;
    let rows = t.number(257)?.ok_or("a TIFF grid without its height")? as usize;
    let samples = t.number(277)?.unwrap_or(1.0) as usize;
    if cols < 2 || rows < 2 || samples <= lat_sample.max(lon_sample) {
        return Err("a TIFF grid too small, or without both offsets".into());
    }
    if t.numbers(258)?
        .unwrap_or_default()
        .iter()
        .any(|&bits| bits != 32.0)
        || t.numbers(339)?
            .unwrap_or_default()
            .iter()
            .any(|&f| f != 3.0)
    {
        return Err("a TIFF grid whose samples are not 32-bit floats".into());
    }
    let planar = t.number(284)?.unwrap_or(1.0) == 2.0;
    let deflate = match t.number(259)?.unwrap_or(1.0) as u32 {
        1 => false,
        8 | 32946 => true,
        other => return Err(format!("a TIFF grid compressed with method {other}")),
    };
    let float_predictor = match t.number(317)?.unwrap_or(1.0) as u32 {
        1 => false,
        3 => true,
        other => return Err(format!("a TIFF grid with predictor {other}")),
    };
    let scale = t.required(33550, "pixel scale")?;
    let tie = t.required(33922, "tie point")?;
    if scale.len() < 2 || tie.len() < 6 || scale[0] <= 0.0 || scale[1] <= 0.0 {
        return Err("a TIFF grid with a bad pixel scale or tie point".into());
    }
    // Pixel is a point (GTRasterTypeGeoKey 2) or an area, whose centre is the node.
    let half = if key(1025.0) == Some(2.0) { 0.0 } else { 0.5 };
    let west = tie[3] + (half - tie[0]) * scale[0];
    let north = tie[4] - (half - tie[1]) * scale[1];

    // The blocks: tiles, or strips as full-width tiles.
    let (block_w, block_h, offsets, counts) = match t.numbers(322)? {
        Some(w) => (
            w.first().copied().unwrap_or(0.0) as usize,
            t.number(323)?.unwrap_or(0.0) as usize,
            t.required(324, "tile offsets")?,
            t.required(325, "tile sizes")?,
        ),
        None => (
            cols,
            t.number(278)?.map_or(rows, |r| (r as usize).min(rows)),
            t.required(273, "strip offsets")?,
            t.required(279, "strip sizes")?,
        ),
    };
    if block_w == 0 || block_h == 0 {
        return Err("a TIFF grid with empty tiles".into());
    }
    let across = cols.div_ceil(block_w);
    let down = rows.div_ceil(block_h);
    let planes = if planar { samples } else { 1 };
    if offsets.len() < across * down * planes || counts.len() < offsets.len() {
        return Err("a TIFF grid missing some of its tiles".into());
    }
    // Per-pixel samples within a block, and bytes per block row.
    let per_pixel = if planar { 1 } else { samples };
    let row_bytes = block_w * per_pixel * 4;
    let mut lat = vec![0f32; rows * cols];
    let mut lon = vec![0f32; rows * cols];
    for plane in 0..planes {
        for by in 0..down {
            for bx in 0..across {
                let n = plane * across * down + by * across + bx;
                let raw = t.b.slice(offsets[n] as usize, counts[n] as usize)?;
                let mut block = if deflate {
                    let mut out = Vec::with_capacity(row_bytes * block_h);
                    flate2::read::ZlibDecoder::new(raw)
                        .take((row_bytes * block_h) as u64)
                        .read_to_end(&mut out)
                        .map_err(|e| format!("a TIFF grid tile that does not inflate: {e}"))?;
                    out
                } else {
                    raw.to_vec()
                };
                // A strip at the bottom can be shorter than the others.
                let block_rows = block.len() / row_bytes;
                if block_rows == 0 {
                    return Err("a TIFF grid tile cut short".into());
                }
                let value = |row: &[u8], i: usize| -> f32 {
                    if float_predictor {
                        // The row's bytes, most significant of each sample first.
                        let wc = row.len() / 4;
                        f32::from_be_bytes([row[i], row[wc + i], row[2 * wc + i], row[3 * wc + i]])
                    } else {
                        let b = [row[4 * i], row[4 * i + 1], row[4 * i + 2], row[4 * i + 3]];
                        if t.b.big {
                            f32::from_be_bytes(b)
                        } else {
                            f32::from_le_bytes(b)
                        }
                    }
                };
                for r in 0..block_rows.min(block_h) {
                    let row = &mut block[r * row_bytes..(r + 1) * row_bytes];
                    if float_predictor {
                        // Undo the byte-wise horizontal differencing.
                        for k in per_pixel..row.len() {
                            row[k] = row[k].wrapping_add(row[k - per_pixel]);
                        }
                    }
                    let y = by * block_h + r;
                    if y >= rows {
                        break;
                    }
                    for c in 0..block_w {
                        let x = bx * block_w + c;
                        if x >= cols {
                            break;
                        }
                        // Rows from the south.
                        let node = (rows - 1 - y) * cols + x;
                        let sample = |s: usize| {
                            if planar {
                                (plane == s).then(|| value(row, c))
                            } else {
                                Some(value(row, c * samples + s))
                            }
                        };
                        if let Some(v) = sample(lat_sample) {
                            lat[node] = v;
                        }
                        if let Some(v) = sample(lon_sample) {
                            lon[node] = if east { v } else { -v };
                        }
                    }
                }
            }
        }
    }
    Ok(Some(Subgrid {
        west,
        south: north - scale[1] * (rows - 1) as f64,
        dlon: scale[0],
        dlat: scale[1],
        cols,
        rows,
        shifts: lat.into_iter().zip(lon).collect(),
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use std::io::Write;

    /// The offsets (arc-seconds, longitude positive east) of a test grid at node (col from
    /// the west, row from the south): different at every node, so that a node read from the
    /// wrong place shows.
    fn offsets(col: usize, row: usize) -> (f32, f32) {
        (
            -2.0 + 0.01 * col as f32 + 0.1 * row as f32,
            4.5 - 0.02 * col as f32 + 0.05 * row as f32,
        )
    }

    const COLS: usize = 20;
    const ROWS: usize = 11;
    const WEST: f64 = 2.5;
    const SOUTH: f64 = 49.5;
    const STEP: f64 = 0.25;

    /// The test grid as NTv2, little- or big-endian.
    fn ntv2_file(big: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let name = |out: &mut Vec<u8>, n: &str| out.extend(format!("{n:<8}").as_bytes());
        let int = |out: &mut Vec<u8>, n: &str, v: u32| {
            name(out, n);
            out.extend(if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            });
            out.extend([0; 4]);
        };
        let text = |out: &mut Vec<u8>, n: &str, v: &str| {
            name(out, n);
            out.extend(format!("{v:<8}").as_bytes());
        };
        let float = |out: &mut Vec<u8>, n: &str, v: f64| {
            name(out, n);
            out.extend(if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            });
        };
        int(&mut out, "NUM_OREC", 11);
        int(&mut out, "NUM_SREC", 11);
        int(&mut out, "NUM_FILE", 1);
        text(&mut out, "GS_TYPE", "SECONDS");
        for n in ["VERSION", "SYSTEM_F", "SYSTEM_T"] {
            text(&mut out, n, "x");
        }
        for n in ["MAJOR_F", "MINOR_F", "MAJOR_T", "MINOR_T"] {
            float(&mut out, n, 6e6);
        }
        for n in ["SUB_NAME", "PARENT", "CREATED", "UPDATED"] {
            text(&mut out, n, "x");
        }
        let east = WEST + STEP * (COLS - 1) as f64;
        let north = SOUTH + STEP * (ROWS - 1) as f64;
        float(&mut out, "S_LAT", SOUTH * 3600.0);
        float(&mut out, "N_LAT", north * 3600.0);
        // Positive west.
        float(&mut out, "E_LONG", -east * 3600.0);
        float(&mut out, "W_LONG", -WEST * 3600.0);
        float(&mut out, "LAT_INC", STEP * 3600.0);
        float(&mut out, "LONG_INC", STEP * 3600.0);
        int(&mut out, "GS_COUNT", (COLS * ROWS) as u32);
        for row in 0..ROWS {
            // From the east.
            for col in (0..COLS).rev() {
                let (lat, lon) = offsets(col, row);
                for v in [lat, -lon, 0.01, 0.01] {
                    out.extend(if big {
                        v.to_be_bytes()
                    } else {
                        v.to_le_bytes()
                    });
                }
            }
        }
        name(&mut out, "END");
        out.extend([0; 8]);
        out
    }

    /// The test grid as a little-endian GeoTIFF, as PROJ-data writes them: `planar` samples
    /// (one plane per sample) or not, in `tile`-square tiles or one strip, Deflate with the
    /// floating-point predictor or uncompressed, the longitude offset positive `east` or not.
    fn tiff_file(planar: bool, tile: Option<usize>, deflate: bool, east: bool) -> Vec<u8> {
        let samples = 3;
        let sample = |col: usize, y: usize, s: usize| -> f32 {
            let (lat, lon) = offsets(col, ROWS - 1 - y);
            [lat, if east { lon } else { -lon }, 7.0][s]
        };
        let (bw, bh) = tile.map_or((COLS, ROWS), |t| (t, t));
        let (across, down) = (COLS.div_ceil(bw), ROWS.div_ceil(bh));
        let planes = if planar { samples } else { 1 };
        let per_pixel = if planar { 1 } else { samples };
        let mut blocks = Vec::new();
        for plane in 0..planes {
            for by in 0..down {
                for bx in 0..across {
                    let mut block = Vec::new();
                    for r in 0..bh {
                        let values: Vec<f32> = (0..bw * per_pixel)
                            .map(|k| {
                                let (c, s) = (k / per_pixel, k % per_pixel);
                                let (x, y) = (bx * bw + c, by * bh + r);
                                let s = if planar { plane } else { s };
                                if x < COLS && y < ROWS {
                                    sample(x, y, s)
                                } else {
                                    0.0
                                }
                            })
                            .collect();
                        if deflate {
                            // Most significant bytes first, then byte-wise differences.
                            let wc = values.len();
                            let mut row = vec![0u8; wc * 4];
                            for (i, v) in values.iter().enumerate() {
                                for (b, byte) in v.to_be_bytes().into_iter().enumerate() {
                                    row[b * wc + i] = byte;
                                }
                            }
                            for k in (per_pixel..row.len()).rev() {
                                row[k] = row[k].wrapping_sub(row[k - per_pixel]);
                            }
                            block.extend(row);
                        } else {
                            block.extend(values.iter().flat_map(|v| v.to_le_bytes()));
                        }
                    }
                    if deflate {
                        let mut z = flate2::write::ZlibEncoder::new(
                            Vec::new(),
                            flate2::Compression::default(),
                        );
                        z.write_all(&block).unwrap();
                        block = z.finish().unwrap();
                    }
                    blocks.push(block);
                }
            }
        }
        let metadata = format!(
            "<GDALMetadata><Item name=\"TYPE\">HORIZONTAL_OFFSET</Item>\
             <Item name=\"target_crs_epsg_code\">4258</Item>\
             <Item name=\"UNITTYPE\" sample=\"0\" role=\"unittype\">arc-second</Item>\
             <Item name=\"DESCRIPTION\" sample=\"0\" role=\"description\">latitude_offset</Item>\
             <Item name=\"positive_value\" sample=\"1\">{}</Item>\
             <Item name=\"UNITTYPE\" sample=\"1\" role=\"unittype\">arc-second</Item>\
             <Item name=\"DESCRIPTION\" sample=\"1\" role=\"description\">longitude_offset</Item>\
             </GDALMetadata>\0",
            if east { "east" } else { "west" }
        );
        // Tags: (code, type, values as bytes, count).
        let mut tags: Vec<(u16, u16, Vec<u8>, u32)> = Vec::new();
        let shorts = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let longs = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let doubles = |v: &[f64]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        tags.push((256, 3, shorts(&[COLS as u16]), 1));
        tags.push((257, 3, shorts(&[ROWS as u16]), 1));
        tags.push((258, 3, shorts(&[32; 3]), 3));
        tags.push((259, 3, shorts(&[if deflate { 8 } else { 1 }]), 1));
        tags.push((262, 3, shorts(&[1]), 1));
        tags.push((277, 3, shorts(&[samples as u16]), 1));
        tags.push((284, 3, shorts(&[if planar { 2 } else { 1 }]), 1));
        tags.push((317, 3, shorts(&[if deflate { 3 } else { 1 }]), 1));
        tags.push((339, 3, shorts(&[3; 3]), 3));
        tags.push((33550, 12, doubles(&[STEP, STEP, 0.0]), 3));
        let north = SOUTH + STEP * (ROWS - 1) as f64;
        tags.push((33922, 12, doubles(&[0.0, 0.0, 0.0, WEST, north, 0.0]), 6));
        // Pixel is point; geographic BD72.
        tags.push((
            34735,
            3,
            shorts(&[1, 1, 0, 3, 1024, 0, 1, 2, 1025, 0, 1, 2, 2048, 0, 1, 4313]),
            16,
        ));
        tags.push((
            42112,
            2,
            metadata.as_bytes().to_vec(),
            metadata.len() as u32,
        ));
        // Offsets are filled in below, once the layout is known.
        let n = blocks.len() as u32;
        let (offset_tag, count_tag) = if tile.is_some() {
            tags.push((322, 3, shorts(&[bw as u16]), 1));
            tags.push((323, 3, shorts(&[bh as u16]), 1));
            (324, 325)
        } else {
            tags.push((278, 3, shorts(&[bh as u16]), 1));
            (273, 279)
        };
        tags.push((offset_tag, 4, vec![0; 4 * n as usize], n));
        tags.push((
            count_tag,
            4,
            longs(&blocks.iter().map(|b| b.len() as u32).collect::<Vec<_>>()),
            n,
        ));
        tags.sort_by_key(|t| t.0);
        // Layout: header, IFD, out-of-line values, blocks.
        let ifd_len = 2 + 12 * tags.len() + 4;
        let mut extra_at = 8 + ifd_len;
        let mut value_at = Vec::new();
        for t in &tags {
            if t.2.len() > 4 {
                value_at.push(Some(extra_at));
                extra_at += t.2.len() + t.2.len() % 2;
            } else {
                value_at.push(None);
            }
        }
        let mut block_at = Vec::new();
        let mut at = extra_at;
        for b in &blocks {
            block_at.push(at as u32);
            at += b.len();
        }
        for t in &mut tags {
            if t.0 == offset_tag {
                t.2 = longs(&block_at);
            }
        }
        let mut out = b"II".to_vec();
        out.extend(42u16.to_le_bytes());
        out.extend(8u32.to_le_bytes());
        out.extend((tags.len() as u16).to_le_bytes());
        for (t, at) in tags.iter().zip(&value_at) {
            out.extend(t.0.to_le_bytes());
            out.extend(t.1.to_le_bytes());
            out.extend(t.3.to_le_bytes());
            match at {
                Some(at) => out.extend((*at as u32).to_le_bytes()),
                None => {
                    let mut v = t.2.clone();
                    v.resize(4, 0);
                    out.extend(v);
                }
            }
        }
        out.extend(0u32.to_le_bytes());
        for t in &tags {
            if t.2.len() > 4 {
                out.extend(&t.2);
                if t.2.len() % 2 == 1 {
                    out.push(0);
                }
            }
        }
        for b in &blocks {
            out.extend(b);
        }
        out
    }

    /// Every node of `grid` has the test offsets, and between nodes they are interpolated.
    fn check(grid: &Grid) {
        assert_eq!(
            grid.area(),
            [WEST, SOUTH, WEST + 19.0 * STEP, SOUTH + 10.0 * STEP]
        );
        for row in 0..ROWS {
            for col in 0..COLS {
                let (lon, lat) = (WEST + STEP * col as f64, SOUTH + STEP * row as f64);
                let (dlat, dlon) = offsets(col, row);
                let (x, y) = grid.forward(lon, lat).unwrap();
                assert!(
                    (x - lon - f64::from(dlon) / 3600.0).abs() < 1e-12,
                    "{col} {row}"
                );
                assert!(
                    (y - lat - f64::from(dlat) / 3600.0).abs() < 1e-12,
                    "{col} {row}"
                );
            }
        }
        // A quarter of the way across cell (3, 4) and three quarters up.
        let (lon, lat) = (WEST + STEP * 3.25, SOUTH + STEP * 4.75);
        let mix = |f: fn((f32, f32)) -> f32| {
            let v = |c, r| f64::from(f(offsets(c, r)));
            (v(3, 4) * 0.75 + v(4, 4) * 0.25) * 0.25 + (v(3, 5) * 0.75 + v(4, 5) * 0.25) * 0.75
        };
        let (x, y) = grid.forward(lon, lat).unwrap();
        assert!((x - lon - mix(|o| o.1) / 3600.0).abs() < 1e-12);
        assert!((y - lat - mix(|o| o.0) / 3600.0).abs() < 1e-12);
        // And back.
        let (u, v) = grid.inverse(x, y).unwrap();
        assert!((u - lon).abs() < 1e-11 && (v - lat).abs() < 1e-11);
        assert_eq!(grid.forward(WEST - 0.1, lat), None);
        assert_eq!(grid.forward(lon, SOUTH + 2.6), None);
    }

    #[test]
    fn ntv2_grids_are_read_in_either_byte_order() {
        check(&Grid::parse(&ntv2_file(false)).unwrap());
        check(&Grid::parse(&ntv2_file(true)).unwrap());
    }

    #[test]
    fn geotiff_grids_are_read_in_their_layouts() {
        for planar in [false, true] {
            for tile in [None, Some(8)] {
                for deflate in [false, true] {
                    for east in [true, false] {
                        let grid = Grid::parse(&tiff_file(planar, tile, deflate, east));
                        check(&grid.unwrap_or_else(|e| {
                            panic!("planar {planar}, tile {tile:?}, deflate {deflate}: {e}")
                        }));
                    }
                }
            }
        }
        let a = Grid::parse(&tiff_file(true, Some(8), true, true)).unwrap();
        let b = Grid::parse(&ntv2_file(false)).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
    }

    #[test]
    fn other_files_are_refused() {
        assert!(Grid::parse(b"hello").is_err());
        let ntv2 = ntv2_file(false);
        assert!(Grid::parse(&ntv2[..ntv2.len() / 2]).is_err());
        let tiff = tiff_file(false, None, true, true);
        assert!(Grid::parse(&tiff[..tiff.len() - 40]).is_err());
        // From another datum than BD72.
        let other = tiff_file(false, None, false, true);
        let at = other
            .windows(2)
            .position(|w| w == 4313u16.to_le_bytes())
            .unwrap();
        let mut other = other;
        other[at..at + 2].copy_from_slice(&4326u16.to_le_bytes());
        assert!(Grid::parse(&other).unwrap_err().contains("not from BD72"));
    }
}
