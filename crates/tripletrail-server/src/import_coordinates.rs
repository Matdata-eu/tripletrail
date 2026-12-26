//! The columns of an uploaded CSV file that hold coordinates (#1761), as the Facade-X options
//! that make a geometry of them. Found by their names, as the Records import does, and by what
//! is in them: names alone would make geometries of a column `x` that holds something else.

use serde_json::json;

/// The rows looked at.
const ROWS: usize = 200;
/// The bytes they are looked for in.
const BYTES: usize = 1 << 18;

const LAT: [&str; 4] = ["lat", "latitude", "breedte", "breite"];
const LON: [&str; 6] = ["lon", "lng", "long", "longitude", "lengte", "lange"];
const X: [&str; 5] = ["x", "easting", "east", "xcoord", "xcoordinate"];
const Y: [&str; 5] = ["y", "northing", "north", "ycoord", "ycoordinate"];
const WKT: [&str; 7] = [
    "wkt",
    "geometry",
    "geom",
    "geometrie",
    "shape",
    "thegeom",
    "wktgeometry",
];
const SHAPES: [&str; 7] = [
    "POINT",
    "LINESTRING",
    "POLYGON",
    "MULTIPOINT",
    "MULTILINESTRING",
    "MULTIPOLYGON",
    "GEOMETRYCOLLECTION",
];

pub(crate) struct Coordinates {
    /// The Facade-X options that read them: `geo.x=…,geo.y=…` or `geo.wkt=…`.
    pub options: String,
    /// The columns' names.
    pub columns: Vec<String>,
    /// They are no longitudes and latitudes: the geometries need `geo.crs`.
    pub needs_crs: bool,
}

impl Coordinates {
    pub(crate) fn json(&self) -> serde_json::Value {
        json!({
            "options": self.options,
            "columns": self.columns,
            "needsCrs": self.needs_crs,
        })
    }
}

/// The names of a CSV file's columns, from its first row, and its first rows.
fn first_rows(bytes: &[u8], delimiter: u8) -> Option<(Vec<String>, Vec<csv::ByteRecord>)> {
    let cut = bytes.len() > BYTES;
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(&bytes[..bytes.len().min(BYTES)]);
    let headers: Vec<String> = reader
        .byte_headers()
        .ok()?
        .iter()
        .map(|h| {
            let h = String::from_utf8_lossy(h).into_owned();
            h.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(h)
        })
        .collect();
    let mut rows: Vec<csv::ByteRecord> = reader
        .byte_records()
        .take(ROWS + 1)
        .map_while(Result::ok)
        .collect();
    // The last one may be a part of a row.
    if cut || rows.len() > ROWS {
        rows.pop();
    }
    Some((headers, rows))
}

/// The columns of a CSV file whose numbers have a decimal comma (#2014), and the first of those.
pub(crate) fn decimal_commas(bytes: &[u8], delimiter: u8) -> Option<(Vec<String>, String)> {
    let (headers, rows) = first_rows(bytes, delimiter)?;
    let mut first = None;
    let names: Vec<String> = headers
        .into_iter()
        .enumerate()
        .filter_map(|(c, name)| {
            let cells = rows
                .iter()
                .map(|r| std::str::from_utf8(r.get(c).unwrap_or_default()).unwrap_or("?"));
            let example = crate::decimal_comma::example(delimiter, cells)?;
            first.get_or_insert_with(|| example.to_owned());
            Some(name)
        })
        .collect();
    Some((names, first?))
}

/// What to say of those columns when they are not read as numbers.
pub(crate) fn stay_text((names, example): &(Vec<String>, String)) -> String {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    format!(
        "Numbers with a decimal comma in {}: they stay text, so they cannot be compared or added \
         up. Choose the comma as the decimal sign to read {example} as {}.",
        crate::decimal_comma::listed(&names),
        crate::decimal_comma::pointed(example).unwrap_or_default(),
    )
}

/// The coordinates in a CSV file whose first row names its columns, separated by `delimiter`.
pub(crate) fn find(bytes: &[u8], delimiter: u8) -> Option<Coordinates> {
    let (headers, rows) = first_rows(bytes, delimiter)?;
    let column = |names: &[&str]| {
        headers.iter().position(|h| {
            let name: String = h
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            names.contains(&name.as_str())
        })
    };
    // The values of a column, `None` for an empty one.
    let values = |c: usize| {
        rows.iter().map(move |r| {
            let v = std::str::from_utf8(r.get(c).unwrap_or_default()).unwrap_or("?");
            Some(v.trim()).filter(|v| !v.is_empty())
        })
    };
    // Whether the coordinates in two columns are degrees; `None` when they are no numbers.
    let degrees = |x: usize, y: usize| -> Option<bool> {
        let mut all = None;
        for pair in values(x).zip(values(y)) {
            let (Some(x), Some(y)) = pair else { continue };
            all = Some(all.unwrap_or(true) & in_degrees(number(x)?, number(y)?));
        }
        all
    };
    let made = |key: &[(&str, usize)], needs_crs: bool| Coordinates {
        options: key
            .iter()
            .map(|(key, c)| format!("{key}={}", option(&headers, *c)))
            .collect::<Vec<_>>()
            .join(","),
        columns: key.iter().map(|(_, c)| headers[*c].clone()).collect(),
        needs_crs,
    };
    if let (Some(lat), Some(lon)) = (column(&LAT), column(&LON))
        && degrees(lon, lat) == Some(true)
    {
        return Some(made(&[("geo.x", lon), ("geo.y", lat)], false));
    }
    if let Some(c) = column(&WKT)
        && values(c).any(|v| v.is_some())
        && values(c).flatten().all(is_wkt)
    {
        let outside = values(c).flatten().any(|v| {
            !v.starts_with('<') && first_position(v).is_some_and(|(x, y)| !in_degrees(x, y))
        });
        return Some(made(&[("geo.wkt", c)], outside));
    }
    if let (Some(x), Some(y)) = (column(&X), column(&Y))
        && let Some(degrees) = degrees(x, y)
    {
        return Some(made(&[("geo.x", x), ("geo.y", y)], !degrees));
    }
    None
}

fn in_degrees(x: f64, y: f64) -> bool {
    x.abs() <= 180.0 && y.abs() <= 90.0
}

/// A number as `geo.x` takes it: digits, no `inf` and no decimal comma.
fn number(v: &str) -> Option<f64> {
    v.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        .then(|| v.parse().ok())
        .flatten()
        .filter(|n: &f64| n.is_finite())
}

fn is_wkt(v: &str) -> bool {
    // A geo:wktLiteral may start with its CRS.
    let v = match v.strip_prefix('<') {
        Some(rest) => rest.split_once('>').map_or("", |(_, wkt)| wkt.trim_start()),
        None => v,
    };
    let word: String = v
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    SHAPES.contains(&word.as_str()) && word.len() < v.len()
}

/// The first two numbers of a WKT.
fn first_position(wkt: &str) -> Option<(f64, f64)> {
    let mut numbers = wkt[wkt.find('(')?..]
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
        .filter(|s| !s.is_empty())
        .map(str::parse::<f64>);
    Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
}

/// A column as an option of the SERVICE IRI names it: by its name where that is plain and its
/// own, else by its number.
fn option(headers: &[String], c: usize) -> String {
    let name = &headers[c];
    let plain = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        && name.parse::<usize>().is_err()
        && headers.iter().filter(|h| *h == name).count() == 1;
    // The first header may have a byte order mark, which the reader drops too.
    if plain && !name.is_empty() {
        name.clone()
    } else {
        (c + 1).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(csv: &str) -> Option<(String, bool)> {
        find(csv.as_bytes(), b',').map(|c| (c.options, c.needs_crs))
    }

    #[test]
    fn coordinates_are_found_by_name_and_value() {
        let some = |o: &str, crs: bool| Some((o.to_owned(), crs));
        assert_eq!(
            found("id,Lat,Lon\n1,50.8,4.3\n2,,\n"),
            some("geo.x=Lon,geo.y=Lat", false)
        );
        assert_eq!(found("x,y\n4.3,50.8\n"), some("geo.x=x,geo.y=y", false));
        assert_eq!(
            found("X coord,Y coord\n150000,170000\n"),
            some("geo.x=1,geo.y=2", true)
        );
        assert_eq!(
            found("id,the_geom\n1,\"LINESTRING (4 50, 5 51)\"\n"),
            some("geo.wkt=the_geom", false)
        );
        assert_eq!(
            found("wkt\nPOINT(150000 170000)\n"),
            some("geo.wkt=wkt", true)
        );
        assert_eq!(
            found("wkt\n<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\n"),
            some("geo.wkt=wkt", false)
        );
        // The WKT of a file with an X too.
        assert_eq!(
            found("x,y,geom\n1,2,POINT Z(1 2 3)\n"),
            some("geo.wkt=geom", false)
        );
        for none in [
            "x,y\n",
            "x,y\nred,blue\n",
            "x,y\n4,50\nnan,50\n",
            "x,y\n\"4,3\",\"50,8\"\n",
            "lat,lon\n508000,43000\n",
            "shape,geometry\nround,flat\n",
            "x,z\n1,2\n",
        ] {
            assert_eq!(found(none), None, "{none}");
        }
        // A name that is a number, twice there, or empty.
        assert_eq!(found("x,x,y\n1,2,3\n"), some("geo.x=1,geo.y=y", false));
        assert_eq!(found("\u{feff}x,y\n1,2\n"), some("geo.x=x,geo.y=y", false));
    }
}
