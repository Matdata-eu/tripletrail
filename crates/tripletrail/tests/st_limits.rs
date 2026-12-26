//! Every function of the `st` SERVICE keeps to the limits of its query: with an input that is
//! too much for it, it stops soon after the query is cancelled (a timeout, or a client that
//! left), or once what it makes takes more than the query memory, and says which. A function
//! without an input here fails the test. One test, as it reads the memory of the process.

use std::fmt::Write;
use std::time::{Duration, Instant};
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::{CancellationToken, QueryResults};
use tripletrail::{Engine, ST_SERVICE_FUNCTIONS};

const MEMORY: usize = 48 << 20;
const TIMEOUT: Duration = Duration::from_millis(1500);
/// How long a function may go on after that: the slowest single step in a debug build.
const LATE: Duration = Duration::from_secs(4);
/// The peak above the start, next to what the limit counts: the parsed geometries of the
/// inputs, the evaluator, and what the allocator keeps.
const PEAK: usize = 6 * MEMORY;

const CRS: &str = "<http://www.opengis.net/def/crs/EPSG/0/3857>";

/// 60,000 points, 60 polygons of 8,000 vertices that overlap, and 4,000 long lines close to each
/// other.
fn engine() -> Engine {
    let mut nt = String::new();
    let wkt = "\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .";
    for i in 0..60_000_u64 {
        let (x, y) = (i * 7919 % 100_003, i * 104_729 % 99_991);
        writeln!(
            nt,
            "<urn:p{i}> <urn:point> \"{CRS} POINT({x}.5 {y}.25){wkt}"
        )
        .unwrap();
    }
    for i in 0..60 {
        let ring: Vec<String> = (0..=8_000)
            .map(|k| {
                let a = f64::from(k % 8_000) / 8_000.0 * std::f64::consts::TAU;
                let r = if k % 2 == 0 { 1_000.0 } else { 990.0 };
                format!("{:.3} {:.3}", f64::from(i) * 3.7 + r * a.cos(), r * a.sin())
            })
            .collect();
        let ring = ring.join(",");
        writeln!(
            nt,
            "<urn:a{i}> <urn:polygon> \"{CRS} POLYGON(({ring})){wkt}"
        )
        .unwrap();
    }
    for i in 0..4_000 {
        let line: Vec<String> = (0..20)
            .map(|k| format!("{} {}", k * 100, i + k % 3))
            .collect();
        let line = line.join(",");
        writeln!(nt, "<urn:l{i}> <urn:line> \"{CRS} LINESTRING({line}){wkt}").unwrap();
    }
    let e = Engine::new_tripletrail();
    e.load(RdfFormat::NTriples, nt.as_bytes()).unwrap();
    e
}

/// The bytes that a line of `/proc/self/status` gives, on Linux.
fn memory(line: &str) -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(line))?;
    Some(line.split_whitespace().nth(1)?.parse::<usize>().ok()? << 10)
}

fn run(e: &Engine, query: &str) -> Result<Vec<String>, String> {
    let QueryResults::Solutions(solutions) = e.query(query).map_err(|e| e.to_string())? else {
        panic!("{query}")
    };
    solutions
        .map(|s| {
            let s = s.map_err(|e| e.to_string())?;
            Ok(s.values()[0].as_ref().unwrap().to_string())
        })
        .collect()
}

/// The triples and the sub-selects of a call that is too much for `function`.
fn heavy(function: &str) -> Vec<&'static str> {
    const POINTS: &str = "{ SELECT ?id ?geom { ?id <urn:point> ?geom } }";
    const POLYGONS: &str = "{ SELECT ?id ?geom { ?id <urn:polygon> ?geom } }";
    const LINES: &str = "{ SELECT ?id ?geom { ?id <urn:line> ?geom } }";
    // A box for each point.
    const BOXES: &str = "{ SELECT ?id (\"POLYGON((0 0,900 0,900 900,0 900,0 0))\"^^\
                         <http://www.opengis.net/ont/geosparql#wktLiteral> AS ?geom) \
                         { ?id <urn:point> ?g } }";
    let calls: Vec<(&str, &str)> = match function {
        "ST_Dump" => vec![("st:geom ?x", POINTS)],
        "ST_DumpPoints" | "ST_DumpSegments" => vec![("st:geom ?x", POLYGONS)],
        "ST_DumpRings" => vec![("st:geom ?x", POLYGONS)],
        "ST_Subdivide" => vec![("st:max_vertices 5 ; st:geom ?x", POLYGONS)],
        "ST_HexagonGrid" | "ST_SquareGrid" => vec![("st:size 1 ; st:geom ?x", BOXES)],
        "ST_ClusterDBSCAN" => vec![("st:eps 100000 ; st:minpoints 3 ; st:cluster_id ?x", POINTS)],
        "ST_ClusterKMeans" => vec![
            ("st:k 1000 ; st:cluster_id ?x", POINTS),
            ("st:k 50000 ; st:cluster_id ?x", POINTS),
            ("st:k 2 ; st:max_radius 0.0001 ; st:cluster_id ?x", POINTS),
        ],
        "ST_ClusterIntersectingWin" => {
            vec![("st:cluster_id ?x", POLYGONS), ("st:cluster_id ?x", LINES)]
        }
        "ST_ClusterWithinWin" => vec![("st:distance 5 ; st:cluster_id ?x", POINTS)],
        "ST_ClusterIntersecting" => vec![("st:geom ?x", POLYGONS)],
        "ST_ClusterWithin" => vec![("st:distance 5 ; st:geom ?x", POINTS)],
        "ST_CoverageInvalidEdges" => vec![("st:geom ?x", POLYGONS)],
        "ST_CoverageSimplify" => vec![("st:tolerance 1 ; st:geom ?x", POLYGONS)],
        "ST_CoverageClean" => vec![("st:gap_width 1 ; st:geom ?x", POLYGONS)],
        "ST_AsMVT" => vec![("st:mvt ?x", POLYGONS)],
        "ST_AsFlatGeobuf" => vec![("st:flatgeobuf ?x", POLYGONS)],
        "ST_AsGeobuf" => vec![("st:geobuf ?x", POLYGONS)],
        // Not the polygons: one test of a large ring is a single step that cannot stop.
        "ST_IsValidDetail" => vec![("st:valid ?x", LINES)],
        "tt:conflate" => vec![
            (
                "st:tolerance 100 ; st:source ?x",
                "{ SELECT ?id ?geom { ?id <urn:line> ?geom } } \
                 { SELECT ?id ?geom { ?id <urn:line> ?geom } }",
            ),
            (
                "st:tolerance 100 ; st:method \"hausdorff\" ; st:source ?x",
                "{ SELECT ?id ?geom { ?id <urn:line> ?geom } } \
                 { SELECT ?id ?geom { ?id <urn:line> ?geom } }",
            ),
        ],
        // The data is that of `ST_AsFlatGeobuf`, below.
        "ST_FromFlatGeobuf" => vec![("st:geom ?x", "FLATGEOBUF")],
        "srs" => vec![("st:srname ?x", "")],
        "srsSearch" => vec![("st:srtext ?x", POINTS)],
        _ => panic!("st:{function} has no heavy input: add one here"),
    };
    calls
        .into_iter()
        .map(|(triples, input)| {
            let function = match function.strip_prefix("tt:") {
                Some(own) => format!("<http://w3id.org/tripletrail/fn#{own}>"),
                None => format!("st:{function}"),
            };
            &*Box::leak(
                format!(
                    "PREFIX st: <http://w3id.org/tripletrail/st#> SELECT (COUNT(?x) AS ?n) {{
                       SERVICE <http://w3id.org/tripletrail/st> {{
                         [] st:function {function} ; {triples} . {input} }} }}"
                )
                .into_boxed_str(),
            )
        })
        .collect()
}

#[test]
fn every_function_stays_within_the_limits() {
    let engine = engine();
    let file = run(
        &engine,
        "PREFIX st: <http://w3id.org/tripletrail/st#> SELECT ?x {
           SERVICE <http://w3id.org/tripletrail/st> {
             [] st:function st:ST_AsFlatGeobuf ; st:flatgeobuf ?x .
             { SELECT ?geom { ?id <urn:point> ?geom } LIMIT 300 } } }",
    )
    .unwrap()
    .remove(0);
    let files = format!("{{ SELECT ?id ({file} AS ?data) {{ ?id <urn:line> ?g }} LIMIT 400 }}");
    let mut failures = Vec::new();
    for function in ST_SERVICE_FUNCTIONS {
        for query in heavy(function) {
            let query = query.replace("FLATGEOBUF", &files);
            let token = CancellationToken::new();
            let limited = engine
                .with_query_memory(MEMORY)
                .with_cancellation_token(token.clone());
            let _ = std::fs::write("/proc/self/clear_refs", "5");
            let before = memory("VmRSS:");
            let started = Instant::now();
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let answer = std::thread::scope(|s| {
                s.spawn(move || {
                    if wait.recv_timeout(TIMEOUT).is_err() {
                        token.cancel();
                    }
                });
                let answer = run(&limited, &query);
                let _ = done.send(());
                answer
            });
            let took = started.elapsed();
            let peak = memory("VmHWM:")
                .zip(before)
                .map_or(0, |(peak, before)| peak.saturating_sub(before));
            let said = match &answer {
                Ok(rows) => rows[0].clone(),
                Err(e) => e.chars().take(110).collect(),
            };
            println!("{function}: {took:?}, {} MiB: {said}", peak >> 20);
            let known = match &answer {
                Ok(_) => true,
                Err(e) => e.contains("cancelled") || e.contains("more memory than its limit"),
            };
            if !known || took > TIMEOUT + LATE || peak > PEAK {
                failures.push(format!("{function}: {took:?}, {} MiB: {said}", peak >> 20));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
