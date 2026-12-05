//! `serve --bd72-grid` and `TRIPLETRAIL_BD72_GRID` (#527): Belgian Lambert 72 converts through
//! the BD72 → ETRS89 grid built in (#1033), or one the user gives (here a grid of one shift),
//! or with `none` through the 7-parameter shift. A store whose derived spatial data was built
//! with other transformations builds it again (#523).

use std::path::Path;
use std::process::{Command, Output};

const QUERY: &str = r#"PREFIX st: <http://w3id.org/tripletrail/st#>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
SELECT ?x ?y WHERE {
  BIND(st:ST_Transform("<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"^^geo:wktLiteral, 4326) AS ?p)
  BIND(st:ST_X(?p) AS ?x)
  BIND(st:ST_Y(?p) AS ?y)
}"#;

/// An NTv2 grid over 2° to 7° E and 49° to 52° N that moves every point 7.2" east and 3.6"
/// north.
fn constant_grid() -> Vec<u8> {
    let mut out = Vec::new();
    let record = |out: &mut Vec<u8>, name: &str, value: [u8; 8]| {
        out.extend(format!("{name:<8}").as_bytes());
        out.extend(value);
    };
    let int = |v: u32| {
        let mut b = [0; 8];
        b[..4].copy_from_slice(&v.to_le_bytes());
        b
    };
    let text = |v: &str| {
        let mut b = [b' '; 8];
        b[..v.len()].copy_from_slice(v.as_bytes());
        b
    };
    record(&mut out, "NUM_OREC", int(11));
    record(&mut out, "NUM_SREC", int(11));
    record(&mut out, "NUM_FILE", int(1));
    record(&mut out, "GS_TYPE", text("SECONDS"));
    for name in ["VERSION", "SYSTEM_F", "SYSTEM_T"] {
        record(&mut out, name, text("x"));
    }
    for name in ["MAJOR_F", "MINOR_F", "MAJOR_T", "MINOR_T"] {
        record(&mut out, name, 6e6f64.to_le_bytes());
    }
    for name in ["SUB_NAME", "PARENT", "CREATED", "UPDATED"] {
        record(&mut out, name, text("x"));
    }
    // Arc-seconds, longitudes positive west.
    record(&mut out, "S_LAT", (49.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "N_LAT", (52.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "E_LONG", (-7.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "W_LONG", (-2.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "LAT_INC", (3.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "LONG_INC", (5.0f64 * 3600.0).to_le_bytes());
    record(&mut out, "GS_COUNT", int(4));
    for _ in 0..4 {
        for v in [3.6f32, -7.2, 0.0, 0.0] {
            out.extend(v.to_le_bytes());
        }
    }
    record(&mut out, "END", [0; 8]);
    out
}

fn query(dir: &Path, grid: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
    command.current_dir(dir).env_remove("TRIPLETRAIL_BD72_GRID");
    if let Some(grid) = grid {
        command.env("TRIPLETRAIL_BD72_GRID", grid);
    }
    command
        .args([
            "query",
            "--data",
            "empty.ttl",
            "--format",
            "csv",
            "--query",
            QUERY,
        ])
        .output()
        .unwrap()
}

/// The longitude and latitude of the query's answer.
fn point(out: &Output) -> (f64, f64) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let row = text.lines().nth(1).unwrap();
    let (x, y) = row.split_once(',').unwrap();
    (x.trim().parse().unwrap(), y.trim().parse().unwrap())
}

#[test]
fn lambert_72_goes_through_the_grid_given() {
    let dir = tripletrail_testdir::tempdir("bd72-grid");
    std::fs::write(dir.join("empty.ttl"), "").unwrap();
    std::fs::write(dir.join("bd72.gsb"), constant_grid()).unwrap();

    // With the grid: Lambert 72 on BD72 (PROJ 9.4: 4.367486482105, 50.840956191275), moved
    // 0.002° east and 0.001° north.
    let with = query(&dir, Some("bd72.gsb"));
    let (x, y) = point(&with);
    assert!((x - 4.369_486_482_105).abs() < 1e-9, "{x}");
    assert!((y - 50.841_956_191_275).abs() < 1e-9, "{y}");
    assert!(!String::from_utf8_lossy(&with.stderr).contains("warning"));

    // Without: the grid built in (PROJ 9.4 with it: 4.368752611523, 50.840412409412).
    let built_in = query(&dir, None);
    let (x, y) = point(&built_in);
    assert!((x - BUILT_IN.0).abs() < 1e-9, "{x}");
    assert!((y - BUILT_IN.1).abs() < 1e-9, "{y}");
    assert!(!String::from_utf8_lossy(&built_in.stderr).contains("warning"));

    // `none`: the 7-parameter shift (PROJ: 4.368752140904, 50.840411283108).
    let none = query(&dir, Some("none"));
    let (x, y) = point(&none);
    assert!((x - 4.368_752_140_9).abs() < 1e-8, "{x}");
    assert!((y - 50.840_411_283_1).abs() < 1e-8, "{y}");

    // A file that is not the grid: the variable warns, and the grid built in is used.
    let wrong = query(&dir, Some("empty.ttl"));
    let stderr = String::from_utf8_lossy(&wrong.stderr);
    assert!(
        stderr.contains(
            "warning: TRIPLETRAIL_BD72_GRID: empty.ttl: not an NTv2 (.gsb) or GeoTIFF (.tif) grid; not used, the built-in BD72 grid is"
        ),
        "{stderr}"
    );
    assert!((point(&wrong).0 - BUILT_IN.0).abs() < 1e-9);
}

/// Lambert 72 `POINT(150000 170000)` in longitude and latitude through the BD72 grid.
const BUILT_IN: (f64, f64) = (4.368_752_611_523, 50.840_412_409_412);

#[test]
fn serve_refuses_a_file_that_is_not_the_grid() {
    let dir = tripletrail_testdir::tempdir("bd72-grid-serve");
    std::fs::write(dir.join("x.ttl"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(&dir)
        .env_remove("TRIPLETRAIL_BD72_GRID")
        .args(["serve", "--bind", "127.0.0.1:0", "--bd72-grid", "x.ttl"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Error: --bd72-grid: x.ttl: not an NTv2 (.gsb) or GeoTIFF (.tif) grid"),
        "{stderr}"
    );
}

/// A store loaded without a grid (`none`) and opened with one (#523): `disk-usage` says the lon/lat
/// boxes were built with other transformations, the open says it derives them again, and a
/// spatial query answers as on a fresh load with the grid. Opened without the grid again, the
/// spatial index saved with it is built again. A store with no Lambert 72 geometry keeps what
/// it saved whatever the grid (#1033).
#[test]
fn derived_spatial_data_follows_the_transformations() {
    let dir = tripletrail_testdir::tempdir("bd72-grid-stamp");
    std::fs::write(dir.join("bd72.gsb"), constant_grid()).unwrap();
    std::fs::write(
        dir.join("data.ttl"),
        r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.com/> .
ex:point geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)"^^geo:wktLiteral .
ex:square geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POLYGON((149000 169000, 151000 169000, 151000 171000, 149000 171000, 149000 169000))"^^geo:wktLiteral .
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("other.ttl"),
        r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <http://example.com/> .
ex:point geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/3812> POINT(650000 670000)"^^geo:wktLiteral .
"#,
    )
    .unwrap();
    let run = |grid: bool, args: &[&str]| -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
        command
            .current_dir(&dir)
            .env_remove("TRIPLETRAIL_BD72_GRID");
        // Without the stand-in grid, none at all (not the one built in).
        command.env(
            "TRIPLETRAIL_BD72_GRID",
            if grid { "bd72.gsb" } else { "none" },
        );
        let out = command.args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    run(false, &["load", "--location", "db", "data.ttl"]);

    // A small window around where the grid puts the point (0.002° east and 0.001° north of
    // the 7-parameter shift's 4.3688, 50.8404): the square always, the point with the grid.
    let window = r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT ?f WHERE { ?f geo:asWKT ?w
  FILTER(geof:sfIntersects(?w, "POLYGON((4.3694 50.8419, 4.3696 50.8419, 4.3696 50.8421, 4.3694 50.8421, 4.3694 50.8419))"^^geo:wktLiteral)) }
ORDER BY ?f"#;
    let on_store = [
        "query",
        "--location",
        "db",
        "--format",
        "csv",
        "--query",
        window,
    ];
    let fresh = run(
        true,
        &[
            "query", "--data", "data.ttl", "--format", "csv", "--query", window,
        ],
    );
    assert_eq!(
        text(&fresh.stdout).lines().collect::<Vec<_>>(),
        ["f", "http://example.com/point", "http://example.com/square"]
    );

    let usage = text(&run(true, &["disk-usage", "--location", "db"]).stdout);
    assert!(
        usage.contains("transformations: this build has version 1, BD72 grid ")
            && usage.contains(
                "lon/lat boxes built with version 1, no BD72 grid: derived again at the next open"
            ),
        "{usage}"
    );
    let json: serde_json::Value =
        serde_json::from_slice(&run(true, &["disk-usage", "--location", "db", "--json"]).stdout)
            .unwrap();
    assert_eq!(json["transforms"]["current"], false, "{json}");
    assert_eq!(json["transforms"]["geometries"][0], "0000000000000001");

    let with = run(true, &on_store);
    assert_eq!(text(&with.stdout), text(&fresh.stdout));
    let stderr = text(&with.stderr);
    assert!(
        stderr.contains("were derived with the transformations of version 1, no BD72 grid, this build has version 1, BD72 grid "),
        "{stderr}"
    );

    // No Lambert 72 geometry: saved without the grid, current with it.
    run(false, &["load", "--location", "other", "other.ttl"]);
    let usage = text(&run(true, &["disk-usage", "--location", "other"]).stdout);
    assert!(
        usage.contains("lon/lat boxes built with version 1, no BD72 geometry: current"),
        "{usage}"
    );
    let json: serde_json::Value =
        serde_json::from_slice(&run(true, &["disk-usage", "--location", "other", "--json"]).stdout)
            .unwrap();
    assert_eq!(json["transforms"]["current"], true, "{json}");
    assert_eq!(json["transforms"]["geometries"][0], "ffffffff00000001");
    let opened = run(
        true,
        &[
            "query",
            "--location",
            "other",
            "--format",
            "csv",
            "--query",
            "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT ?f WHERE { ?f geo:asWKT ?w
  FILTER(geof:sfIntersects(?w, \"POLYGON((4 50, 6 50, 6 52, 4 52, 4 50))\"^^geo:wktLiteral)) }",
        ],
    );
    assert_eq!(
        text(&opened.stdout).lines().collect::<Vec<_>>(),
        ["f", "http://example.com/point"]
    );
    let stderr = text(&opened.stderr);
    assert!(!stderr.contains("transformations"), "{stderr}");

    // Without the grid: the point is outside the window, whatever was saved with the grid.
    let without = run(false, &on_store);
    assert_eq!(
        text(&without.stdout).lines().collect::<Vec<_>>(),
        ["f", "http://example.com/square"]
    );
}
