//! GeoParquet export and import.
#![cfg(feature = "geoparquet")]

use tripletrail::Engine;
use tripletrail::geoparquet::{Bytes, ExportOptions, ImportMapping};
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::NamedNode;
use tripletrail::oxigraph::sparql::QueryResults;

const DATA: &str = r#"
@prefix ex: <http://example.org/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

ex:a ex:id "a" ; ex:name "Station A" ; ex:tracks 4 ; ex:length 12.5 ; ex:open true ;
  geo:hasGeometry [ geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral ] .
ex:b ex:id "b" ; ex:name "Line B" ; ex:tracks 2 ; ex:length 3.0 ; ex:open false ;
  geo:hasGeometry [ geo:asWKT "LINESTRING(4 50, 5 51, 6 51.5)"^^geo:wktLiteral ] .
ex:c ex:id "c" ; ex:name "Yard C" ;
  geo:hasGeometry [ geo:asWKT "POLYGON((10 45, 11 45, 11 46, 10 46, 10 45))"^^geo:wktLiteral ] .
ex:d ex:id "d" ; ex:name "Signal D" ; ex:tracks 1 ;
  geo:hasGeometry [ geo:asWKT "POINT Z(5.5 50.5 120)"^^geo:wktLiteral ] .
"#;

const QUERY: &str = r#"
PREFIX ex: <http://example.org/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT ?id ?name ?tracks ?length ?open ?geometry WHERE {
  ?s ex:id ?id ; ex:name ?name ; geo:hasGeometry/geo:asWKT ?geometry .
  OPTIONAL { ?s ex:tracks ?tracks }
  OPTIONAL { ?s ex:length ?length }
  OPTIONAL { ?s ex:open ?open }
} ORDER BY ?id
"#;

fn source() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    engine
}

fn export(engine: &Engine, options: &ExportOptions) -> Vec<u8> {
    let mut file = Vec::new();
    let stats = engine.export_geoparquet(QUERY, &mut file, options).unwrap();
    assert_eq!(stats.rows, 4);
    assert_eq!(stats.geometry_columns, ["geometry"]);
    file
}

fn mapping() -> ImportMapping {
    ImportMapping {
        subject: Some("http://example.org/{id}".into()),
        predicate_prefix: "http://example.org/".into(),
        ..ImportMapping::default()
    }
}

fn rows(engine: &Engine, query: &str) -> Vec<Vec<String>> {
    let QueryResults::Solutions(solutions) = engine.query(query).unwrap() else {
        panic!("not a SELECT")
    };
    solutions
        .map(|s| {
            s.unwrap()
                .values()
                .iter()
                .map(|v| v.as_ref().map_or(String::new(), ToString::to_string))
                .collect()
        })
        .collect()
}

#[test]
fn round_trip() {
    let file = export(&source(), &ExportOptions::default());
    assert_eq!(&file[..4], b"PAR1");

    let target = Engine::new_tripletrail();
    let stats = target
        .load_geoparquet(Bytes::from(file), &mapping())
        .unwrap();
    assert_eq!(stats.rows, 4);
    assert_eq!(stats.invalid_geometries, 0);
    // The same rows come back, with typed values and the same geometries.
    let expected = rows(&source(), QUERY);
    let got = rows(&target, QUERY);
    assert_eq!(got.len(), 4);
    for (e, g) in expected.iter().zip(&got) {
        assert_eq!(e[..5], g[..5]);
    }
    let geometries: Vec<&str> = got.iter().map(|r| r[5].as_str()).collect();
    assert_eq!(
        geometries,
        [
            "\"POINT(4.35 50.85)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
            "\"LINESTRING(4 50,5 51,6 51.5)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
            "\"POLYGON((10 45,11 45,11 46,10 46,10 45))\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
            "\"POINT Z(5.5 50.5 120)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
        ]
    );
    // Geometry nodes are named after their feature.
    let nodes = rows(
        &target,
        "SELECT ?g WHERE { <http://example.org/a> <http://www.opengis.net/ont/geosparql#hasGeometry> ?g }",
    );
    assert_eq!(nodes, [["<http://example.org/a/geometry>"]]);
    // The loaded geometries are spatially indexed.
    let near = rows(
        &target,
        r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
        SELECT ?id WHERE { ?s <http://example.org/id> ?id ; geo:hasGeometry/geo:asWKT ?w
          FILTER(geof:sfIntersects(?w, "POLYGON((9 44, 12 44, 12 47, 9 47, 9 44))"^^geo:wktLiteral)) }"#,
    );
    assert_eq!(near, [["\"c\""]]);
}

#[test]
fn geo_metadata() {
    let file = export(&source(), &ExportOptions::default());
    let reader = parquet_metadata(&file);
    let geo: serde_json::Value = serde_json::from_str(&reader).unwrap();
    assert_eq!(geo["version"], "2.0.0");
    assert_eq!(geo["primary_column"], "geometry");
    let column = &geo["columns"]["geometry"];
    assert_eq!(column["encoding"], "WKB");
    assert_eq!(
        column["geometry_types"],
        serde_json::json!(["Point", "LineString", "Polygon", "Point Z"])
    );
    assert_eq!(column["bbox"], serde_json::json!([4.0, 45.0, 11.0, 51.5]));
    // CRS84 is GeoParquet's default: no crs.
    assert!(column.get("crs").is_none());
    assert_eq!(
        column["covering"]["bbox"]["xmin"],
        serde_json::json!(["bbox", "xmin"])
    );
}

fn parquet_metadata(file: &[u8]) -> String {
    use tripletrail::geoparquet::parquet::file::reader::{FileReader, SerializedFileReader};
    let reader = SerializedFileReader::new(Bytes::from(file.to_vec())).unwrap();
    let kv = reader
        .metadata()
        .file_metadata()
        .key_value_metadata()
        .unwrap();
    kv.iter()
        .find(|kv| kv.key == "geo")
        .and_then(|kv| kv.value.clone())
        .unwrap()
}

#[test]
fn bbox_filter_skips_row_groups() {
    // One row per row group: the box keeps the Belgian features only.
    let file = export(
        &source(),
        &ExportOptions {
            row_group_size: 1,
            ..ExportOptions::default()
        },
    );
    let target = Engine::new_tripletrail();
    let stats = target
        .load_geoparquet(
            Bytes::from(file),
            &ImportMapping {
                bbox: Some([4.0, 50.0, 5.0, 51.0]),
                class: Some(NamedNode::new("http://example.org/Feature").unwrap()),
                graph: Some(NamedNode::new("http://example.org/g").unwrap()),
                ..mapping()
            },
        )
        .unwrap();
    assert_eq!(stats.rows, 2);
    assert_eq!(stats.skipped_rows, 2);
    let ids = rows(
        &target,
        "SELECT ?id WHERE { GRAPH <http://example.org/g> { ?s a <http://example.org/Feature> ; <http://example.org/id> ?id } } ORDER BY ?id",
    );
    assert_eq!(ids, [["\"a\""], ["\"b\""]]);
}

#[test]
fn crs_round_trip() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
            <http://example.org/x> geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(50.85 4.35)"^^geo:wktLiteral .
            <http://example.org/y> geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"^^geo:wktLiteral ."#
                .as_bytes(),
        )
        .unwrap();
    for (s, expected) in [
        (
            "x",
            "\"<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(50.85 4.35)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
        ),
        (
            "y",
            "\"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
        ),
    ] {
        let mut file = Vec::new();
        engine
            .export_geoparquet(
                &format!("SELECT ?w WHERE {{ <http://example.org/{s}> <http://www.opengis.net/ont/geosparql#asWKT> ?w }}"),
                &mut file,
                &ExportOptions::default(),
            )
            .unwrap();
        let target = Engine::new_tripletrail();
        target
            .load_geoparquet(Bytes::from(file), &ImportMapping::default())
            .unwrap();
        let got = rows(
            &target,
            "SELECT ?w WHERE { ?g <http://www.opengis.net/ont/geosparql#asWKT> ?w }",
        );
        assert_eq!(got, [[expected]]);
    }
}

#[test]
fn mixed_crs_column_is_refused() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
            <http://example.org/x> geo:asWKT "POINT(4 50)"^^geo:wktLiteral .
            <http://example.org/y> geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"^^geo:wktLiteral ."#
                .as_bytes(),
        )
        .unwrap();
    let e = engine
        .export_geoparquet(
            "SELECT ?w WHERE { ?s <http://www.opengis.net/ont/geosparql#asWKT> ?w }",
            Vec::new(),
            &ExportOptions::default(),
        )
        .unwrap_err();
    assert!(e.to_string().contains("one CRS"), "{e}");
    assert!(e.to_string().contains("--split-crs"), "{e}");
}

/// Lambert 72 and CRS84 under one variable (#530).
fn mixed() -> Engine {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
            <http://example.org/x> <http://example.org/id> "x" ; geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral .
            <http://example.org/y> <http://example.org/id> "y" ; geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"^^geo:wktLiteral ."#
                .as_bytes(),
        )
        .unwrap();
    engine
}

const MIXED: &str = "SELECT ?id ?w WHERE { ?s <http://example.org/id> ?id ; <http://www.opengis.net/ont/geosparql#asWKT> ?w } ORDER BY ?id";

/// The Parquet logical type of each column, as the schema prints it.
fn logical_types(file: &[u8]) -> Vec<String> {
    use tripletrail::geoparquet::parquet::file::reader::{FileReader, SerializedFileReader};
    let reader = SerializedFileReader::new(Bytes::from(file.to_vec())).unwrap();
    let schema = reader.metadata().file_metadata().schema_descr_ptr();
    schema
        .columns()
        .iter()
        .map(|c| format!("{} {:?}", c.path().string(), c.logical_type_ref()))
        .collect()
}

#[test]
fn split_crs_writes_a_geometry_column_per_crs() {
    let engine = mixed();
    let mut file = Vec::new();
    let stats = engine
        .export_geoparquet(
            MIXED,
            &mut file,
            &ExportOptions {
                split_crs: true,
                ..ExportOptions::default()
            },
        )
        .unwrap();
    assert_eq!(stats.geometry_columns, ["w_crs84", "w_epsg31370"]);
    // The Parquet GEOMETRY type: CRS84 as Parquet's default (no crs), Lambert 72 by its code.
    let types = logical_types(&file);
    assert!(
        types.contains(&"w_crs84 Some(Geometry(GeometryType { crs: None }))".to_owned()),
        "{types:?}"
    );
    assert!(
        types.contains(
            &"w_epsg31370 Some(Geometry(GeometryType { crs: Some(\"EPSG:31370\") }))".to_owned()
        ),
        "{types:?}"
    );
    let geo: serde_json::Value = serde_json::from_str(&parquet_metadata(&file)).unwrap();
    assert_eq!(geo["version"], "2.0.0");
    assert_eq!(geo["primary_column"], "w_crs84");
    assert!(geo["columns"]["w_crs84"].get("crs").is_none());
    assert_eq!(
        geo["columns"]["w_epsg31370"]["crs"]["id"],
        serde_json::json!({"authority": "EPSG", "code": 31370})
    );
    // Read back: each row's geometry in its CRS, in the column of that CRS.
    let target = Engine::new_tripletrail();
    target
        .load_geoparquet(Bytes::from(file), &mapping())
        .unwrap();
    let got = rows(
        &target,
        "SELECT ?id ?w WHERE { ?s <http://example.org/id> ?id ; <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w } ORDER BY ?id",
    );
    assert_eq!(
        got,
        [
            [
                "\"x\"",
                "\"POINT(4.35 50.85)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"
            ],
            [
                "\"y\"",
                "\"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"
            ],
        ]
    );
}

#[test]
fn crs_option_transforms_every_geometry() {
    let mut file = Vec::new();
    let stats = mixed()
        .export_geoparquet(
            MIXED,
            &mut file,
            &ExportOptions {
                crs: Some("http://www.opengis.net/def/crs/EPSG/0/31370".into()),
                ..ExportOptions::default()
            },
        )
        .unwrap();
    assert_eq!(stats.geometry_columns, ["w"]);
    let geo: serde_json::Value = serde_json::from_str(&parquet_metadata(&file)).unwrap();
    assert_eq!(geo["columns"]["w"]["crs"]["id"]["code"], 31370);
    let target = Engine::new_tripletrail();
    target
        .load_geoparquet(Bytes::from(file), &ImportMapping::default())
        .unwrap();
    let got = rows(
        &target,
        "SELECT ?w WHERE { ?g <http://www.opengis.net/ont/geosparql#asWKT> ?w } ORDER BY ?w",
    );
    assert_eq!(got.len(), 2);
    assert!(
        got.iter()
            .all(|r| r[0].starts_with("\"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(")),
        "{got:?}"
    );
}

/// `crs` takes `EPSG:<code>` and `CRS84` as well as an IRI; on the Parquet type, CRS84 and
/// EPSG:4326 are both the default, longitude and latitude (no `crs`), and the `geo` metadata
/// tells them apart (#530).
#[test]
fn crs_option_names_and_parquet_crs_of_wgs84() {
    let export = |crs: &str| {
        let mut file = Vec::new();
        mixed()
            .export_geoparquet(
                MIXED,
                &mut file,
                &ExportOptions {
                    crs: Some(crs.into()),
                    ..ExportOptions::default()
                },
            )
            .unwrap();
        file
    };
    let file = export("EPSG:4326");
    assert_eq!(
        logical_types(&file)[1],
        "w Some(Geometry(GeometryType { crs: None }))"
    );
    let geo: serde_json::Value = serde_json::from_str(&parquet_metadata(&file)).unwrap();
    assert_eq!(geo["columns"]["w"]["crs"]["id"]["code"], 4326);
    let file = export("CRS84");
    assert_eq!(
        logical_types(&file)[1],
        "w Some(Geometry(GeometryType { crs: None }))"
    );
    let geo: serde_json::Value = serde_json::from_str(&parquet_metadata(&file)).unwrap();
    assert!(geo["columns"]["w"].get("crs").is_none());
}

/// `crs: null` is an unknown CRS, not CRS84 (#530), and the epoch is kept on each geometry.
#[test]
fn null_crs_is_unknown_and_epoch_round_trips() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
            <http://example.org/x> geo:asWKT "<http://www.opengis.net/def/crs/OGC/0/unknown> POINT(10 20)"^^geo:wktLiteral ."#
                .as_bytes(),
        )
        .unwrap();
    let mut file = Vec::new();
    engine
        .export_geoparquet(
            "SELECT ?w WHERE { ?s <http://www.opengis.net/ont/geosparql#asWKT> ?w }",
            &mut file,
            &ExportOptions {
                epoch: Some(2021.47),
                ..ExportOptions::default()
            },
        )
        .unwrap();
    let geo: serde_json::Value = serde_json::from_str(&parquet_metadata(&file)).unwrap();
    assert_eq!(geo["columns"]["w"]["crs"], serde_json::Value::Null);
    assert_eq!(geo["columns"]["w"]["epoch"], 2021.47);
    // srid:0 on the Parquet type.
    assert!(
        logical_types(&file)
            .contains(&"w Some(Geometry(GeometryType { crs: Some(\"srid:0\") }))".to_owned()),
        "{:?}",
        logical_types(&file)
    );
    let target = Engine::new_tripletrail();
    let stats = target
        .load_geoparquet(
            Bytes::from(file),
            &ImportMapping {
                predicate_prefix: "http://example.org/".into(),
                ..ImportMapping::default()
            },
        )
        .unwrap();
    assert_eq!(stats.unknown_crs_columns, ["w"]);
    let got = rows(
        &target,
        "SELECT ?w ?epoch WHERE { ?g <http://www.opengis.net/ont/geosparql#asWKT> ?w ; <http://example.org/epoch> ?epoch }",
    );
    assert_eq!(
        got,
        [[
            "\"<http://www.opengis.net/def/crs/OGC/0/unknown> POINT(10 20)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>",
            "\"2021.47\"^^<http://www.w3.org/2001/XMLSchema#double>"
        ]]
    );
}

/// A file with the Parquet GEOMETRY type and no `geo` metadata, as some writers give it: its
/// columns are read as geometries, in the CRS of their type (#530).
#[test]
fn native_geometry_columns_without_geo_metadata() {
    use std::sync::Arc;
    use tripletrail::geoparquet::parquet::arrow::ArrowWriter;
    use tripletrail::geoparquet::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    // Our own file, rewritten without its key-value metadata.
    let mut file = Vec::new();
    mixed()
        .export_geoparquet(
            MIXED,
            &mut file,
            &ExportOptions {
                split_crs: true,
                bbox_column: false,
                ..ExportOptions::default()
            },
        )
        .unwrap();
    let reader = ParquetRecordBatchReaderBuilder::try_new(Bytes::from(file))
        .unwrap()
        .build()
        .unwrap();
    let batches: Vec<_> = reader.map(Result::unwrap).collect();
    let schema = Arc::new(
        batches[0]
            .schema()
            .as_ref()
            .clone()
            .with_metadata(std::collections::HashMap::<String, String>::new()),
    );
    let mut bare = Vec::new();
    let mut w = ArrowWriter::try_new(&mut bare, schema.clone(), None).unwrap();
    for b in &batches {
        w.write(&b.clone().with_schema(schema.clone()).unwrap())
            .unwrap();
    }
    w.close().unwrap();
    let target = Engine::new_tripletrail();
    target
        .load_geoparquet(Bytes::from(bare.clone()), &ImportMapping::default())
        .unwrap();
    let got = rows(
        &target,
        "SELECT ?w WHERE { ?g <http://www.opengis.net/ont/geosparql#asWKT> ?w } ORDER BY ?w",
    );
    assert_eq!(
        got,
        [
            [
                "\"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"
            ],
            ["\"POINT(4.35 50.85)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral>"],
        ]
    );
}

/// Reads a 2-D WKB geometry as GEOS does, which takes no line of one point and no ring of fewer
/// than four; gives what follows it.
fn read_wkb(b: &[u8]) -> Result<&[u8], String> {
    let count = |at: &[u8]| u32::from_le_bytes(at[..4].try_into().unwrap()) as usize;
    let points = |b: &[u8], refused: std::ops::Range<usize>| {
        let n = count(b);
        if refused.contains(&n) {
            return Err(format!("a line or ring of {n} points"));
        }
        Ok(4 + 16 * n)
    };
    assert_eq!(b[0], 1, "little endian");
    let (kind, mut b) = (count(&b[1..]), &b[5..]);
    match kind {
        1 => b = &b[16..],
        2 => b = &b[points(b, 1..2)?..],
        3 => {
            let rings = count(b);
            b = &b[4..];
            for _ in 0..rings {
                b = &b[points(b, 1..4)?..];
            }
        }
        4..=7 => {
            let parts = count(b);
            b = &b[4..];
            for _ in 0..parts {
                b = read_wkb(b)?;
            }
        }
        other => return Err(format!("type {other}")),
    }
    Ok(b)
}

/// #2283: a geometry that GEOS refuses, which would make the whole file unreadable for GeoPandas,
/// is left empty, and the export says so.
#[test]
fn a_geometry_that_readers_refuse_is_left_empty() {
    use arrow_array::Array;
    use arrow_array::cast::AsArray;
    use tripletrail::geoparquet::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    let export = |geometries: &[&str]| {
        let mut ttl = String::from("@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n");
        for (i, g) in geometries.iter().enumerate() {
            ttl.push_str(&format!(
                "<http://example.org/{i}> geo:asWKT \"{g}\"^^geo:wktLiteral .\n"
            ));
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let q = "SELECT ?s ?g { ?s <http://www.opengis.net/ont/geosparql#asWKT> ?g } ORDER BY ?s";
        let mut file = Vec::new();
        let stats = engine
            .export_geoparquet(q, &mut file, &ExportOptions::default())
            .unwrap();
        (stats, Bytes::from(file))
    };
    let good = [
        "POINT(4 50)",
        "LINESTRING EMPTY",
        "LINESTRING(4 50,5 51)",
        "POLYGON((0 0,1 0,1 1,0 0))",
        "GEOMETRYCOLLECTION(POINT(1 2),MULTILINESTRING((0 0,1 1)))",
    ];
    let bad = [
        "LINESTRING(5 51)",
        "MULTILINESTRING((0 0,1 1),(0 0))",
        "POLYGON((0 0,1 1,0 0))",
        "MULTIPOLYGON(((0 0,9 0,9 9,0 0),(5 2,6 3,5 2)))",
        "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(5 51))",
    ];
    let (stats, file) = export(&[good, bad].concat());
    assert_eq!(stats.geometry_columns, ["g"]);
    assert_eq!(
        stats.warnings,
        [
            "column g: 5 geometries, the first in row 6 (<http://example.org/5>), are left empty, \
             because GeoPandas, QGIS and others cannot open a file with a line of one point or a \
             ring of fewer than four"
        ]
    );
    let reader = ParquetRecordBatchReaderBuilder::try_new(file)
        .unwrap()
        .build()
        .unwrap();
    let mut row = 0;
    for batch in reader {
        let batch = batch.unwrap();
        let column = batch.column_by_name("g").unwrap().as_binary::<i32>();
        for wkb in column {
            assert_eq!(wkb.is_none(), row >= good.len(), "row {row}");
            if let Some(wkb) = wkb {
                assert_eq!(read_wkb(wkb), Ok(&[][..]), "row {row}");
            }
            row += 1;
        }
        assert_eq!(column.null_count(), bad.len());
    }
    assert_eq!(row, good.len() + bad.len());

    // A literal that is no geometry makes the column text, as before, and now it says why.
    let (stats, _) = export(&["POINT(4 50)", "not wkt", "nor this"]);
    assert!(stats.geometry_columns.is_empty());
    assert_eq!(
        stats.warnings,
        [
            "column g is written as text, not as geometries: the geometry in row 2 \
             (<http://example.org/1>) and 1 more cannot be read"
        ]
    );
    assert!(export(&good).0.warnings.is_empty());
}
