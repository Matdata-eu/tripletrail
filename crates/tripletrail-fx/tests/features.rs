//! Geodata files as features (TripleTrail's own formats): Shapefile, KML and GPX.

use oxigraph::model::{Dataset, Graph};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use std::path::Path;
use tripletrail_fx::{FxConfig, FxService, SampleSize};

/// The triples of the source the option triples name, as sorted N-Triples lines.
fn triples(base: &Path, options: &str) -> Vec<String> {
    try_triples(base, options).unwrap()
}

fn try_triples(base: &Path, options: &str) -> Result<Vec<String>, String> {
    let fx = FxService::new(
        FxConfig {
            fixed_limits: false,
            databases: None,
            base: base.to_path_buf(),
            allowed: None,
            remote: Default::default(),
        },
        SparqlEvaluator::new,
    );
    let empty = Box::leak(Box::new(Dataset::new()));
    let QueryResults::Graph(triples) = fx
        .register(SparqlEvaluator::new())
        .parse_query(&format!(
            "PREFIX fxe: <http://sparql.xyz/facade-x/engine/>
            CONSTRUCT {{ ?s ?p ?o }} WHERE {{ SERVICE <x-sparql-anything:> {{
                fxe:properties fxe:root \"http://ex.org/d\" ; fxe:blank-nodes false ; {options} .
                ?s ?p ?o }} }}"
        ))
        .unwrap()
        .on_queryable_dataset(&*empty)
        .execute()
        .map_err(|e| e.to_string())?
    else {
        panic!("not a CONSTRUCT")
    };
    let g: Graph = triples
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut lines: Vec<String> = g
        .iter()
        .map(|t| {
            t.to_string()
                .replace("http://ex.org/d", "d")
                .replace("http://sparql.xyz/facade-x/data/", "xyz:")
                .replace("http://www.opengis.net/ont/geosparql#", "geo:")
                .replace("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "rdf:")
                .replace("http://www.w3.org/2001/XMLSchema#", "xsd:")
        })
        .collect();
    lines.sort();
    Ok(lines)
}

fn content(text: &str, media_type: &str, extra: &str) -> Vec<String> {
    let text = oxigraph::model::Literal::new_simple_literal(text);
    triples(
        Path::new("."),
        &format!("fxe:content {text} ; fxe:media-type \"{media_type}\" {extra}"),
    )
}

#[test]
fn shapefiles_give_typed_attributes_and_geometries() {
    use shapefile::dbase::{FieldValue, Record, TableWriterBuilder};
    let dir = tripletrail_testdir::tempdir("fx-shp");
    let table = TableWriterBuilder::new()
        .add_character_field("name".try_into().unwrap(), 20)
        .add_numeric_field("km".try_into().unwrap(), 10, 3)
        .add_logical_field("open".try_into().unwrap());
    {
        let mut w = shapefile::Writer::from_path(dir.join("lines.shp"), table).unwrap();
        let line = shapefile::Polyline::with_parts(vec![
            vec![
                shapefile::Point::new(10.0, 59.5),
                shapefile::Point::new(10.5, 60.0),
            ],
            vec![
                shapefile::Point::new(11.0, 60.0),
                shapefile::Point::new(11.5, 60.5),
            ],
        ]);
        let mut r = Record::default();
        r.insert("name".into(), FieldValue::Character(Some("Oslo S".into())));
        r.insert("km".into(), FieldValue::Numeric(Some(1.25)));
        r.insert("open".into(), FieldValue::Logical(Some(true)));
        w.write_shape_and_record(&line, &r).unwrap();
        let line = shapefile::Polyline::new(vec![
            shapefile::Point::new(5.0, 60.0),
            shapefile::Point::new(5.5, 60.25),
        ]);
        let mut r = Record::default();
        r.insert("name".into(), FieldValue::Character(None));
        r.insert("km".into(), FieldValue::Numeric(None));
        r.insert("open".into(), FieldValue::Logical(Some(false)));
        w.write_shape_and_record(&line, &r).unwrap();
    }
    let got = triples(
        &dir,
        "fxe:location \"lines.shp\" ; fxe:geo.crs \"EPSG:4258\"",
    );
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        got,
        [
            "<d#feature1/geometry> <geo:asWKT> \"<http://www.opengis.net/def/crs/EPSG/0/4258> MULTILINESTRING((10 59.5, 10.5 60), (11 60, 11.5 60.5))\"^^<geo:wktLiteral>",
            "<d#feature1> <geo:hasGeometry> <d#feature1/geometry>",
            "<d#feature1> <xyz:km> \"1.25\"^^<xsd:double>",
            "<d#feature1> <xyz:name> \"Oslo S\"",
            "<d#feature1> <xyz:open> \"true\"^^<xsd:boolean>",
            "<d#feature2/geometry> <geo:asWKT> \"<http://www.opengis.net/def/crs/EPSG/0/4258> LINESTRING(5 60, 5.5 60.25)\"^^<geo:wktLiteral>",
            "<d#feature2> <geo:hasGeometry> <d#feature2/geometry>",
            "<d#feature2> <xyz:open> \"false\"^^<xsd:boolean>",
            "<d> <rdf:_1> <d#feature1>",
            "<d> <rdf:_2> <d#feature2>",
            "<d> <rdf:type> <http://sparql.xyz/facade-x/ns/Root>",
        ]
    );
}

/// A field of a hand-made `.dbf`: name, type, length and decimals.
type Field<'a> = (&'a str, u8, u8, u8);

/// Writes a point `.shp` and `.shx` and a `.dbf` of these records as `<dir>/<name>.*`.
/// `language` is the header's byte that names the encoding.
fn write_points(dir: &Path, name: &str, language: u8, fields: &[Field<'_>], records: &[&[&[u8]]]) {
    let path = dir.join(format!("{name}.shp"));
    let mut shapes = shapefile::ShapeWriter::from_path(&path).unwrap();
    for i in 0..records.len() {
        shapes
            .write_shape(&shapefile::Point::new(i as f64, 1.0))
            .unwrap();
    }
    drop(shapes);
    let first = 32 + 32 * fields.len() + 1;
    let size = 1 + fields.iter().map(|f| usize::from(f.2)).sum::<usize>();
    let mut dbf = vec![3, 126, 12, 24];
    dbf.extend(u32::try_from(records.len()).unwrap().to_le_bytes());
    dbf.extend(u16::try_from(first).unwrap().to_le_bytes());
    dbf.extend(u16::try_from(size).unwrap().to_le_bytes());
    dbf.resize(32, 0);
    dbf[29] = language;
    for (name, kind, length, decimals) in fields {
        let start = dbf.len();
        dbf.extend(name.as_bytes());
        dbf.resize(start + 32, 0);
        dbf[start + 11] = *kind;
        dbf[start + 16] = *length;
        dbf[start + 17] = *decimals;
    }
    dbf.push(0x0D);
    for record in records {
        // A record whose first value is `*` alone stands for a deleted one.
        dbf.push(if record[0] == b"*" { b'*' } else { b' ' });
        for (value, field) in record.iter().zip(fields) {
            let start = dbf.len();
            dbf.extend(*value);
            dbf.resize(start + usize::from(field.2), b' ');
        }
    }
    std::fs::write(path.with_extension("dbf"), dbf).unwrap();
}

/// The values of the key `name`, in the features' order.
fn names(dir: &Path, file: &str, extra: &str) -> Result<Vec<String>, String> {
    let lines = try_triples(dir, &format!("fxe:location \"{file}\" {extra}"))?;
    Ok(lines
        .iter()
        .filter_map(|l| l.split_once(" <xyz:name> "))
        .map(|(_, v)| v.trim_matches('"').to_owned())
        .collect())
}

#[test]
fn shapefile_text_is_decoded_with_its_own_encoding() {
    let dir = tripletrail_testdir::tempdir("fx-shp-charset");
    let fields: &[Field<'_>] = &[("name", b'C', 10, 0)];
    let latin: &[&[&[u8]]] = &[&[b"Li\xE8ge"], &[b"Gen\xE8ve \x80"]];
    let liege = ["Liège".to_owned(), "Genève €".to_owned()];

    // The .cpg file says it, in the ways programs write it, and before the language byte.
    write_points(&dir, "cpg", 0xC9, fields, latin);
    for cpg in [
        "ISO-8859-1",
        "1252\r\n",
        "ANSI 1252",
        "\u{feff}windows-1252",
    ] {
        std::fs::write(dir.join("cpg.cpg"), cpg).unwrap();
        assert_eq!(names(&dir, "cpg.shp", "").unwrap(), liege, "{cpg:?}");
    }
    // The language byte says it.
    write_points(&dir, "byte", 0x57, fields, latin);
    assert_eq!(names(&dir, "byte.shp", "").unwrap(), liege);
    write_points(&dir, "dos", 0x02, fields, &[&[b"Li\x8Age"]]);
    assert_eq!(names(&dir, "dos.shp", "").unwrap(), ["Liège"]);

    // Nothing says it: UTF-8, or the option; the option also comes before the .cpg file.
    write_points(&dir, "none", 0, fields, latin);
    let error = names(&dir, "none.shp", "").unwrap_err();
    assert!(
        error.contains("record 1, field name") && error.contains("charset"),
        "{error}"
    );
    assert_eq!(
        names(&dir, "none.shp", "; fxe:charset \"windows-1252\"").unwrap(),
        liege
    );
    std::fs::write(dir.join("none.cpg"), "UTF-8").unwrap();
    assert!(names(&dir, "none.shp", "").is_err());
    assert_eq!(
        names(&dir, "none.shp", "; fxe:charset \"latin1\"").unwrap(),
        liege
    );
    let error = names(&dir, "none.shp", "; fxe:charset \"klingon\"").unwrap_err();
    assert!(error.contains("klingon"), "{error}");

    // UTF-8, with a last character that the field's end cut in two.
    write_points(
        &dir,
        "utf8",
        0,
        fields,
        &[
            &["Liège".as_bytes()],
            &[b"Saint-Li\xC3\xA8"],
            &[b"123456789\xC3"],
        ],
    );
    assert!(names(&dir, "utf8.shp", "").is_err());
    std::fs::write(dir.join("utf8.cpg"), "UTF-8").unwrap();
    assert_eq!(
        names(&dir, "utf8.shp", "").unwrap(),
        ["Liège", "Saint-Liè", "123456789"]
    );

    // An encoding that isn't known is no trouble until there is text to decode.
    write_points(&dir, "odd", 0, fields, &[&[b"Gent"]]);
    std::fs::write(dir.join("odd.cpg"), "KLINGON").unwrap();
    assert_eq!(names(&dir, "odd.shp", "").unwrap(), ["Gent"]);
    write_points(&dir, "odd", 0, fields, latin);
    assert!(names(&dir, "odd.shp", "").unwrap_err().contains("KLINGON"));

    // Other formats read UTF-8 only.
    std::fs::write(dir.join("a.csv"), "name\nGent\n").unwrap();
    let error = names(&dir, "a.csv", "; fxe:charset \"latin1\"").unwrap_err();
    assert!(error.contains("only UTF-8"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn shapefile_values_keep_their_type_and_digits() {
    let dir = tripletrail_testdir::tempdir("fx-shp-values");
    let fields: &[Field<'_>] = &[
        ("id", b'N', 18, 0),
        ("km", b'N', 10, 3),
        ("f", b'F', 13, 6),
        ("day", b'D', 8, 0),
        ("i", b'I', 4, 0),
        ("at", b'T', 8, 0),
    ];
    let at = [2_451_604_i32.to_le_bytes(), 45_296_000_i32.to_le_bytes()].concat();
    write_points(
        &dir,
        "a",
        0,
        fields,
        &[
            &[
                b"123456789012345678",
                b"     1.250",
                b"1.100000e+000",
                b"20261224",
                &(-7_i32).to_le_bytes(),
                &at,
            ],
            &[b"*", b"", b"", b"", b"", b""],
            &[
                b"               -42",
                b"     3.000",
                b"",
                b"00000000",
                &[0; 4],
                &[0; 8],
            ],
            &[
                b"******************",
                b"**********",
                b"",
                b"",
                &[0; 4],
                &[0; 8],
            ],
        ],
    );
    let got = triples(&dir, "fxe:location \"a.shp\"");
    std::fs::remove_dir_all(&dir).unwrap();
    let got: Vec<&str> = got
        .iter()
        .filter(|l| l.contains("xyz:") || l.contains("asWKT"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        got,
        [
            "<d#feature1/geometry> <geo:asWKT> \"POINT(0 1)\"^^<geo:wktLiteral>",
            "<d#feature1> <xyz:at> \"2000-02-29T12:34:56\"^^<xsd:dateTime>",
            "<d#feature1> <xyz:day> \"2026-12-24\"^^<xsd:date>",
            "<d#feature1> <xyz:f> \"1.1\"^^<xsd:double>",
            "<d#feature1> <xyz:i> \"-7\"^^<xsd:int>",
            "<d#feature1> <xyz:id> \"123456789012345678\"^^<xsd:integer>",
            "<d#feature1> <xyz:km> \"1.25\"^^<xsd:double>",
            // The second record is deleted, and its shape with it.
            "<d#feature2/geometry> <geo:asWKT> \"POINT(2 1)\"^^<geo:wktLiteral>",
            "<d#feature2> <xyz:i> \"0\"^^<xsd:int>",
            "<d#feature2> <xyz:id> \"-42\"^^<xsd:integer>",
            "<d#feature2> <xyz:km> \"3.0\"^^<xsd:double>",
            "<d#feature3/geometry> <geo:asWKT> \"POINT(3 1)\"^^<geo:wktLiteral>",
            "<d#feature3> <xyz:i> \"0\"^^<xsd:int>",
        ]
    );
}

#[test]
fn shapefile_heights_are_kept() {
    use shapefile::{MultipointZ, NO_DATA, PointM, PointZ, PolygonRing, PolygonZ, PolylineZ};
    let dir = tripletrail_testdir::tempdir("fx-shp-z");
    let wkt = |write: &dyn Fn(shapefile::ShapeWriter<std::io::BufWriter<std::fs::File>>)| {
        // The attributes first: the shapes are written over the points.
        write_points(&dir, "z", 0, &[("id", b'N', 4, 0)], &[&[b"   1"]]);
        write(shapefile::ShapeWriter::from_path(dir.join("z.shp")).unwrap());
        let lines = triples(&dir, "fxe:location \"z.shp\"");
        let line = lines.iter().find(|l| l.contains("asWKT")).unwrap();
        line.split('"').nth(1).unwrap().to_owned()
    };
    let z = |x, y, z| PointZ::new(x, y, z, NO_DATA);
    assert_eq!(
        wkt(&|mut w| w.write_shape(&z(1.0, 2.0, 12.5)).unwrap()),
        "POINT Z(1 2 12.5)"
    );
    assert_eq!(
        wkt(&|mut w| w
            .write_shape(&PolylineZ::new(vec![
                z(172000.0, 173000.0, 12.5),
                z(172100.0, 173000.0, 13.0)
            ]))
            .unwrap()),
        "LINESTRING Z(172000 173000 12.5, 172100 173000 13)"
    );
    assert_eq!(
        wkt(&|mut w| w
            .write_shape(&PolygonZ::new(PolygonRing::Outer(vec![
                z(0.0, 0.0, 1.0),
                z(0.0, 1.0, 2.0),
                z(1.0, 0.0, 3.0),
                z(0.0, 0.0, 1.0)
            ])))
            .unwrap()),
        "POLYGON Z((0 0 1, 0 1 2, 1 0 3, 0 0 1))"
    );
    assert_eq!(
        wkt(&|mut w| w
            .write_shape(&MultipointZ::new(vec![z(0.0, 0.0, 1.0), z(1.0, 1.0, 2.0)]))
            .unwrap()),
        "MULTIPOINT Z((0 0 1), (1 1 2))"
    );
    // Measures are dropped.
    assert_eq!(
        wkt(&|mut w| w.write_shape(&PointM::new(1.0, 2.0, 7.0)).unwrap()),
        "POINT(1 2)"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn kml_placemarks() {
    let kml = r##"<?xml version="1.0" encoding="UTF-8"?>
<kml xmlns="http://www.opengis.net/kml/2.2"><Document><Folder>
  <Placemark><name>Station</name>
    <ExtendedData><Data name="code"><value>OSL</value></Data>
      <SchemaData schemaUrl="#s"><SimpleData name="tracks">19</SimpleData></SchemaData></ExtendedData>
    <Point><coordinates>10.75,59.91,0</coordinates></Point></Placemark>
  <Placemark><name>Yard</name><Polygon>
    <outerBoundaryIs><LinearRing><coordinates>0,0 4,0 4,4 0,0</coordinates></LinearRing></outerBoundaryIs>
    <innerBoundaryIs><LinearRing><coordinates>1,1 2,1 2,2 1,1</coordinates></LinearRing></innerBoundaryIs>
  </Polygon></Placemark>
  <Placemark><MultiGeometry><Point><coordinates>1,2</coordinates></Point>
    <LineString><coordinates>1,2 3,4</coordinates></LineString></MultiGeometry></Placemark>
</Folder></Document></kml>"##;
    let got = content(kml, "application/vnd.google-earth.kml+xml", "");
    let wkt: Vec<&String> = got.iter().filter(|l| l.contains("asWKT")).collect();
    assert_eq!(
        wkt,
        [
            "<d#feature1/geometry> <geo:asWKT> \"POINT(10.75 59.91)\"^^<geo:wktLiteral>",
            "<d#feature2/geometry> <geo:asWKT> \"POLYGON((0 0, 4 0, 4 4, 0 0), (1 1, 2 1, 2 2, 1 1))\"^^<geo:wktLiteral>",
            "<d#feature3/geometry> <geo:asWKT> \"GEOMETRYCOLLECTION(POINT(1 2), LINESTRING(1 2, 3 4))\"^^<geo:wktLiteral>",
        ]
    );
    for line in [
        "<d#feature1> <xyz:name> \"Station\"",
        "<d#feature1> <xyz:code> \"OSL\"",
        "<d#feature1> <xyz:tracks> \"19\"",
        "<d#feature2> <xyz:name> \"Yard\"",
    ] {
        assert!(got.iter().any(|l| l == line), "{line} not in {got:#?}");
    }
}

#[test]
fn gpx_waypoints_routes_and_tracks() {
    let gpx = r#"<gpx version="1.1" creator="t" xmlns="http://www.topografix.com/GPX/1/1">
  <wpt lat="59.91" lon="10.75"><ele>4</ele><name>Oslo S</name></wpt>
  <rte><name>R</name><rtept lat="1" lon="2"/><rtept lat="3" lon="4"/></rte>
  <trk><name>T</name>
    <trkseg><trkpt lat="0" lon="0"/><trkpt lat="0" lon="1"/></trkseg>
    <trkseg><trkpt lat="1" lon="1"/><trkpt lat="1" lon="2"/></trkseg></trk>
</gpx>"#;
    let got = content(gpx, "application/gpx+xml", "");
    let wkt: Vec<&String> = got.iter().filter(|l| l.contains("asWKT")).collect();
    assert_eq!(
        wkt,
        [
            "<d#feature1/geometry> <geo:asWKT> \"POINT(10.75 59.91)\"^^<geo:wktLiteral>",
            "<d#feature2/geometry> <geo:asWKT> \"LINESTRING(2 1, 4 3)\"^^<geo:wktLiteral>",
            "<d#feature3/geometry> <geo:asWKT> \"MULTILINESTRING((0 0, 1 0), (1 1, 2 1))\"^^<geo:wktLiteral>",
        ]
    );
    for line in [
        "<d#feature1> <xyz:ele> \"4\"",
        "<d#feature1> <xyz:name> \"Oslo S\"",
        "<d#feature2> <xyz:name> \"R\"",
        "<d#feature3> <xyz:name> \"T\"",
    ] {
        assert!(got.iter().any(|l| l == line), "{line} not in {got:#?}");
    }
}

#[test]
fn kml_nested_past_the_limit_is_an_error() {
    let kml = |n: usize| {
        let text = oxigraph::model::Literal::new_simple_literal(format!(
            "<kml><Document><Placemark><MultiGeometry>{}<Point><coordinates>1,2</coordinates></Point>{}</MultiGeometry></Placemark></Document></kml>",
            "<MultiGeometry>".repeat(n),
            "</MultiGeometry>".repeat(n)
        ));
        try_triples(
            Path::new("."),
            &format!(
                "fxe:content {text} ; fxe:media-type \"application/vnd.google-earth.kml+xml\""
            ),
        )
    };
    assert!(kml(100).unwrap().iter().any(|t| t.contains("POINT")));
    let e = kml(20_000).unwrap_err();
    assert!(e.contains("nest more than 512 deep"), "{e}");
}

#[cfg(unix)]
#[test]
fn shapefile_siblings_outside_the_allowed_directories_are_denied() {
    use shapefile::dbase::{FieldValue, Record, TableWriterBuilder};
    let root = tripletrail_testdir::tempdir("fx-shp-allow");
    let (inside, outside) = (root.join("inside"), root.join("outside"));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    {
        let table = TableWriterBuilder::new().add_character_field("name".try_into().unwrap(), 20);
        let mut w = shapefile::Writer::from_path(outside.join("secret.shp"), table).unwrap();
        let mut r = Record::default();
        r.insert("name".into(), FieldValue::Character(Some("secret".into())));
        w.write_shape_and_record(&shapefile::Point::new(5.0, 60.0), &r)
            .unwrap();
    }
    std::fs::copy(outside.join("secret.shp"), inside.join("a.shp")).unwrap();
    std::fs::copy(outside.join("secret.shx"), inside.join("a.shx")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.dbf"), inside.join("a.dbf")).unwrap();
    let fx = FxService::new(
        FxConfig {
            fixed_limits: false,
            databases: None,
            base: inside.clone(),
            allowed: Some(vec![inside.clone()]),
            remote: Default::default(),
        },
        SparqlEvaluator::new,
    );
    let result = fx
        .register(SparqlEvaluator::new())
        .parse_query(
            "PREFIX fxe: <http://sparql.xyz/facade-x/engine/>
            CONSTRUCT { ?s ?p ?o } WHERE { SERVICE <x-sparql-anything:> {
                fxe:properties fxe:location \"a.shp\" . ?s ?p ?o } }",
        )
        .unwrap()
        .on_queryable_dataset(&*Box::leak(Box::new(Dataset::new())))
        .execute();
    let text = match result {
        Ok(QueryResults::Graph(triples)) => triples
            .map(|t| t.map(|t| t.to_string()).map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join("\n"))
            .unwrap_or_else(|e| e),
        Ok(_) => unreachable!(),
        Err(e) => e.to_string(),
    };
    std::fs::remove_dir_all(&root).unwrap();
    assert!(!text.contains("secret"), "{text}");
    assert!(text.contains("outside the directories"), "{text}");
}

/// The WKT literals of `got`, one per feature that has a geometry.
fn wkts(got: &[String]) -> Vec<String> {
    got.iter()
        .filter(|l| l.contains("asWKT"))
        .map(|l| l.split('"').nth(1).unwrap().to_owned())
        .collect()
}

#[test]
fn gpx_empty_parts_are_dropped() {
    let gpx = r#"<gpx version="1.1" creator="t" xmlns="http://www.topografix.com/GPX/1/1">
  <trk><name>a</name><trkseg><trkpt lat="1" lon="2"/><trkpt lat="3" lon="4"/></trkseg><trkseg/></trk>
  <trk><name>b</name><trkseg><trkpt lat="1" lon="2"/></trkseg><trkseg/></trk>
  <trk><name>c</name></trk>
  <rte><name>d</name><rtept lat="1" lon="2"/></rte>
  <rte><name>e</name></rte>
</gpx>"#;
    let got = content(gpx, "application/gpx+xml", "");
    // An empty segment is dropped, a one-point line is that point, and a track or route
    // without points has no geometry (but is still a feature).
    assert_eq!(
        wkts(&got),
        ["LINESTRING(2 1, 4 3)", "POINT(2 1)", "POINT(2 1)"]
    );
    assert!(got.iter().any(|l| l == "<d#feature5> <xyz:name> \"e\""));
    assert!(!got.iter().any(|l| l.starts_with("<d#feature3/geometry>")));
}

#[test]
fn kml_empty_parts_are_dropped() {
    let placemark = |g: &str| format!("<Placemark>{g}</Placemark>");
    let kml = format!(
        "<kml><Document>{}</Document></kml>",
        [
            "<LineString><coordinates></coordinates></LineString>",
            "<LineString><coordinates>1,2</coordinates></LineString>",
            "<LinearRing><coordinates>1,2 3,4</coordinates></LinearRing>",
            "<Polygon><innerBoundaryIs><LinearRing><coordinates>0,0 1,0 1,1 0,0</coordinates></LinearRing></innerBoundaryIs></Polygon>",
            "<Polygon><outerBoundaryIs><LinearRing><coordinates>0,0 4,0 4,4 0,0</coordinates></LinearRing></outerBoundaryIs>\
             <innerBoundaryIs><LinearRing><coordinates>1,1 2,2</coordinates></LinearRing></innerBoundaryIs></Polygon>",
            "<MultiGeometry></MultiGeometry>",
            "<MultiGeometry><LineString><coordinates></coordinates></LineString><Point><coordinates>5,6</coordinates></Point></MultiGeometry>",
        ]
        .map(placemark)
        .concat()
    );
    let got = content(&kml, "application/vnd.google-earth.kml+xml", "");
    assert_eq!(
        wkts(&got),
        [
            "POINT(1 2)",
            "LINESTRING(1 2, 3 4)",
            "POLYGON((0 0, 4 0, 4 4, 0 0))",
            "POINT(5 6)",
        ]
    );
}

#[test]
fn coordinates_that_are_not_finite_are_errors() {
    let kml = oxigraph::model::Literal::new_simple_literal(
        "<kml><Placemark><Point><coordinates>nan,inf</coordinates></Point></Placemark></kml>",
    );
    let e = try_triples(
        Path::new("."),
        &format!("fxe:content {kml} ; fxe:media-type \"application/vnd.google-earth.kml+xml\""),
    )
    .unwrap_err();
    assert!(
        e.contains("KML: a coordinate is not a finite number"),
        "{e}"
    );
    let gpx =
        oxigraph::model::Literal::new_simple_literal(r#"<gpx><wpt lat="NaN" lon="1"/></gpx>"#);
    let e = try_triples(
        Path::new("."),
        &format!("fxe:content {gpx} ; fxe:media-type \"application/gpx+xml\""),
    )
    .unwrap_err();
    assert!(
        e.contains("GPX: a coordinate is not a finite number"),
        "{e}"
    );
}

#[test]
fn shapefile_empty_and_non_finite_shapes() {
    use shapefile::dbase::{FieldValue, Record, TableWriterBuilder};
    let dir = tripletrail_testdir::tempdir("fx-shp-empty");
    let table = || TableWriterBuilder::new().add_character_field("name".try_into().unwrap(), 20);
    let record = || {
        let mut r = Record::default();
        r.insert("name".into(), FieldValue::Character(Some("a".into())));
        r
    };
    {
        let mut w = shapefile::Writer::from_path(dir.join("points.shp"), table()).unwrap();
        for _ in 0..2 {
            w.write_shape_and_record(
                &shapefile::Multipoint::new(vec![shapefile::Point::new(1.0, 2.0)]),
                &record(),
            )
            .unwrap();
        }
        let mut w = shapefile::Writer::from_path(dir.join("nan.shp"), table()).unwrap();
        w.write_shape_and_record(&shapefile::Point::new(f64::NAN, 2.0), &record())
            .unwrap();
    }
    // The writer cannot write an empty multipoint, so empty the first record by hand: its
    // content shrinks from 28 words to 20 (type, box, a count of 0) and the file by 8.
    let mut shp = std::fs::read(dir.join("points.shp")).unwrap();
    let words = |b: &[u8]| u32::from_be_bytes(b.try_into().unwrap());
    let length = words(&shp[24..28]) - 8;
    shp[24..28].copy_from_slice(&length.to_be_bytes());
    shp[104..108].copy_from_slice(&20u32.to_be_bytes());
    shp[144..148].copy_from_slice(&0u32.to_le_bytes());
    shp.drain(148..164);
    std::fs::write(dir.join("points.shp"), &shp).unwrap();
    let mut shx = std::fs::read(dir.join("points.shx")).unwrap();
    shx[104..108].copy_from_slice(&20u32.to_be_bytes());
    let second = words(&shx[108..112]) - 8;
    shx[108..112].copy_from_slice(&second.to_be_bytes());
    std::fs::write(dir.join("points.shx"), &shx).unwrap();
    let got = triples(&dir, "fxe:location \"points.shp\"");
    let nan = try_triples(&dir, "fxe:location \"nan.shp\"");
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(wkts(&got), ["MULTIPOINT((1 2))"]);
    let e = nan.unwrap_err();
    assert!(
        e.contains("Shapefile: a coordinate is not a finite number"),
        "{e}"
    );
}

/// A zip of these files of `dir`, as `(name in the zip, file)`.
fn zipped(dir: &Path, zip: &str, files: &[(&str, &str)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(dir.join(zip)).unwrap());
    for (name, file) in files {
        w.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        let bytes = std::fs::read(dir.join(file)).unwrap();
        std::io::Write::write_all(&mut w, &bytes).unwrap();
    }
    w.finish().unwrap();
}

#[test]
fn a_shapefile_is_read_from_an_archive() {
    let dir = tripletrail_testdir::tempdir("fx-shp-zip");
    let field = [("name", b'C', 10, 0)];
    write_points(&dir, "a", 0, &field, &[&[b"Li\xE8ge"], &[b"Gent"]]);
    std::fs::write(dir.join("a.cpg"), "ISO-8859-1").unwrap();
    let plain = triples(&dir, "fxe:location \"a.shp\"");
    assert!(plain.iter().any(|l| l.contains("Liège")), "{plain:?}");

    // In a folder, with a name that no IRI can hold and extensions in capitals; what macOS
    // adds is not a shapefile.
    zipped(
        &dir,
        "a.zip",
        &[
            ("__MACOSX/gis/._Water, pipes.shp", "a.cpg"),
            ("gis/Water, pipes.dbf", "a.dbf"),
            ("gis/Water, pipes.SHP", "a.shp"),
            ("gis/Water, pipes.shx", "a.shx"),
            ("gis/Water, pipes.cpg", "a.cpg"),
            ("gis/other.dbf", "a.cpg"),
        ],
    );
    let bytes = std::fs::read(dir.join("a.zip")).unwrap();
    assert_eq!(
        tripletrail_fx::shapefiles("a.zip", &bytes),
        ["gis/Water, pipes.SHP"]
    );
    assert!(tripletrail_fx::shapefiles("a.csv", &bytes).is_empty());
    for name in ["gis/Water, pipes.SHP", "gis/Water%2C%20pipes.SHP"] {
        let options = format!("fxe:from-archive \"a.zip\" ; fxe:location \"{name}\"");
        assert_eq!(triples(&dir, &options), plain, "{name}");
    }

    // The same in a tar archive.
    {
        let mut tar = tar::Builder::new(std::fs::File::create(dir.join("a.tar")).unwrap());
        for ext in ["shp", "shx", "dbf", "cpg"] {
            let name = format!("a.{ext}");
            tar.append_path_with_name(dir.join(&name), &name).unwrap();
        }
        tar.finish().unwrap();
    }
    let options = "fxe:from-archive \"a.tar\" ; fxe:location \"a.shp\"";
    assert_eq!(triples(&dir, options), plain);

    // Without its table, or on its own, the error says what is missing.
    zipped(&dir, "bare.zip", &[("a.shp", "a.shp")]);
    let options = "fxe:from-archive \"bare.zip\" ; fxe:location \"a.shp\"";
    let error = try_triples(&dir, options).unwrap_err();
    assert!(error.contains("a.shp without its .dbf"), "{error}");
}

/// Belgian Lambert 72 as ArcGIS writes it.
const LAMBERT: &str = r#"PROJCS["Belge_Lambert_1972",GEOGCS["GCS_Belge_1972",DATUM["D_Belge_1972",SPHEROID["International_1924",6378388.0,297.0]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]],PROJECTION["Lambert_Conformal_Conic"],PARAMETER["False_Easting",150000.013],PARAMETER["False_Northing",5400088.438],PARAMETER["Central_Meridian",4.367486666666666],PARAMETER["Standard_Parallel_1",49.8333339],PARAMETER["Standard_Parallel_2",51.16666723333333],PARAMETER["Latitude_Of_Origin",90.0],UNIT["Meter",1.0]]"#;

#[test]
fn a_shapefiles_prj_gives_its_crs() {
    let dir = tripletrail_testdir::tempdir("fx-prj");
    write_points(&dir, "p", 0, &[("name", b'C', 5, 0)], &[&[b"a    "]]);
    let read = |options: &str| {
        let config = FxConfig {
            base: dir.to_path_buf(),
            ..FxConfig::default()
        };
        let fx = FxService::new(config, SparqlEvaluator::new);
        let iri = format!("x-sparql-anything:location=p.shp{options}");
        let size = SampleSize {
            items: 100,
            triples: 1000,
        };
        let graph = fx.sample(&iri, &[size]).unwrap().remove(0);
        assert!(graph.whole);
        let wkt = graph
            .triples
            .iter()
            .find(|t| t.predicate.as_str().ends_with("#asWKT"))
            .map(|t| t.object.to_string())
            .unwrap();
        (wkt, fx.take_warnings())
    };
    let lambert = "\"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(0 1)\"";
    let (wkt, warnings) = read("");
    assert!(wkt.starts_with("\"POINT(0 1)\""), "{wkt}");
    assert!(warnings.is_empty(), "{warnings:?}");

    // In upper case, as some programs write it.
    std::fs::write(dir.join("p.PRJ"), LAMBERT).unwrap();
    let (wkt, warnings) = read("");
    assert!(wkt.starts_with(lambert), "{wkt}");
    assert!(warnings.is_empty(), "{warnings:?}");
    let (wkt, _) = read(",geo.crs=EPSG:3812");
    assert!(wkt.contains("/3812> POINT(0 1)"), "{wkt}");
    std::fs::remove_file(dir.join("p.PRJ")).unwrap();

    std::fs::write(dir.join("p.prj"), LAMBERT.replace("150000.013", "1.0")).unwrap();
    let (wkt, warnings) = read("");
    assert!(wkt.starts_with("\"POINT(0 1)\""), "{wkt}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("p.shp: the .prj file names a coordinate system")
            && warnings[0].contains("Belge_Lambert_1972"),
        "{warnings:?}"
    );
}
