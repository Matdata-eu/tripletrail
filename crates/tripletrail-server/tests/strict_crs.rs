//! `serve --strict-crs` (`Options::strict_crs`): every dataset's `geof:` tests between
//! geometries in different CRSs are an error, while another server in the same process keeps
//! computing them (#525, #564).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:brussels geo:hasGeometry [ geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)"^^geo:wktLiteral ] .
ex:ghent geo:hasGeometry [ geo:asWKT "POINT(3.72 51.05)"^^geo:wktLiteral ] .
"#;

const QUERY: &str = r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
SELECT ?f WHERE {
  ?f geo:hasGeometry/geo:asWKT ?w
  FILTER(geof:sfWithin(?w, "POLYGON((3.5 50.5, 4.5 50.5, 4.5 51.5, 3.5 51.5, 3.5 50.5))"^^geo:wktLiteral))
} ORDER BY ?f"#;

fn serve(strict_crs: bool) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        strict_crs,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn within(base: &str) -> String {
    ureq::get(&format!("{base}/ds/sparql"))
        .query("query", QUERY)
        .set("Accept", "text/csv")
        .call()
        .unwrap()
        .into_string()
        .unwrap()
}

#[test]
fn strict_crs_is_the_servers_setting() {
    let (lenient, strict) = (serve(false), serve(true));
    // The Lambert 72 point lies in the CRS84 box once transformed.
    assert_eq!(
        within(&lenient),
        "f\r\nhttp://example.com/brussels\r\nhttp://example.com/ghent\r\n"
    );
    // Strict: comparing it with the box is an error, so the filter drops it.
    assert_eq!(within(&strict), "f\r\nhttp://example.com/ghent\r\n");
    assert!(within(&lenient).contains("brussels"));
}

/// The `TripleTrail-Warning` header and the CSV rows of `select` with the prefixes below.
fn warned(base: &str, select: &str) -> (Option<String>, String) {
    let query = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
         PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
         PREFIX st: <http://w3id.org/tripletrail/st#> {select}"
    );
    let answer = ureq::get(&format!("{base}/ds/sparql"))
        .query("query", &query)
        .set("Accept", "text/csv")
        .call()
        .unwrap_or_else(|e| match e {
            ureq::Error::Status(code, r) => panic!("{code}: {}", r.into_string().unwrap()),
            e => panic!("{e}"),
        });
    let warning = answer.header("TripleTrail-Warning").map(str::to_owned);
    (warning, answer.into_string().unwrap())
}

/// An `st:` function that gets two CRSs leaves the row out, and the answer says so (#1763).
#[test]
fn two_crss_in_an_st_function_give_a_warning() {
    let (base, strict) = (serve(false), serve(true));
    const NEAR_PARIS: &str = r#""POINT(2.35 48.85)"^^geo:wktLiteral"#;
    const EPSG_3857: &str =
        r#""<http://www.opengis.net/def/crs/EPSG/0/3857> POINT(414000 6630000)"^^geo:wktLiteral"#;
    let mixed = [
        // The spatial index answers these two, and the function is never called.
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(st:ST_Intersects(?w, {EPSG_3857})) }}"),
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(st:ST_DWithin(?w, {NEAR_PARIS}, 0.1)) }}"),
        // Here it is.
        "SELECT ?d { ?f geo:asWKT ?a . ?g geo:asWKT ?b FILTER(?f != ?g)
           FILTER(st:ST_Distance(?a, ?b) < 10) }"
            .to_owned(),
        format!(
            "SELECT ?w {{ ?f geo:asWKT ?w FILTER(BOUND(?w) && st:ST_Distance(?w, {EPSG_3857}) < 9) }}"
        ),
    ];
    for query in &mixed {
        // Twice: a kept answer would lose the warning.
        for _ in 0..2 {
            let (warning, rows) = warned(&base, query);
            let warning = warning.unwrap_or_else(|| panic!("no warning: {query}"));
            assert!(
                warning.contains("EPSG:31370") || warning.contains("EPSG:3857"),
                "{warning}"
            );
            assert!(warning.contains("st:ST_Transform"), "{warning}");
            assert_eq!(rows.lines().count(), 1, "{query}: {rows}");
        }
    }
    // The geof: function transforms: nothing to say, unless the server is strict.
    let geof =
        format!("SELECT ?w {{ ?f geo:asWKT ?w FILTER(geof:sfIntersects(?w, {EPSG_3857})) }}");
    assert_eq!(warned(&base, &geof).0, None);
    assert!(warned(&strict, &geof).0.is_some());
    // One system, and rows found: nothing to say either.
    let one = r#"SELECT ?w { ?f geo:asWKT ?w
        FILTER(st:ST_DWithin(?w, "POINT(3.72 51.05)"^^geo:wktLiteral, 0.1)) }"#;
    let (warning, rows) = warned(&base, one);
    assert_eq!((warning, rows.lines().count()), (None, 2));
}

/// The warning is about the geometries the query asks for, not about others of the dataset
/// (#1928).
#[test]
fn a_class_in_one_system_gives_no_warning() {
    let engine = Engine::new_tripletrail();
    let data = r#"
@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:b1 a ex:Bridge ; geo:hasGeometry [ geo:asWKT "POINT(3.72 51.05)"^^geo:wktLiteral ] .
ex:b2 a ex:Bridge ; geo:hasGeometry [ geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral ] .
ex:t1 a ex:Tunnel ; geo:hasGeometry [ geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)"^^geo:wktLiteral ] .
ex:t2 a ex:Tunnel ; geo:hasGeometry [ geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(249000 170000)"^^geo:wktLiteral ] .
"#;
    engine.load(RdfFormat::Turtle, data.as_bytes()).unwrap();
    let named = data
        .replace("\nex:b", "\nex:nb")
        .replace("\nex:t", "\nex:nt");
    let turtle = |part: &str| {
        let lines = named
            .lines()
            .filter(|l| l.starts_with('@') || l.contains(part));
        let body: Vec<&str> = lines.filter(|l| !l.starts_with('@')).collect();
        format!("GRAPH <urn:{part}> {{ {} }}", body.join("\n"))
    };
    engine
        .update(&format!(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#>
             INSERT DATA {{ {} {} }}",
            turtle("Bridge"),
            turtle("Tunnel")
        ))
        .unwrap();
    let options = Options {
        threads: 2,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let near = |of: &str| {
        format!(r#"{of} FILTER(st:ST_DWithin(?w, "POINT(2.35 48.85)"^^geo:wktLiteral, 0.1))"#)
    };
    let of = |class: &str| {
        format!("?f a <http://example.com/{class}> . ?f geo:hasGeometry/geo:asWKT ?w .")
    };
    let pairs = |a: &str, b: &str| {
        format!(
            "?f a <http://example.com/{a}> ; geo:hasGeometry/geo:asWKT ?w .
             ?g a <http://example.com/{b}> ; geo:hasGeometry/geo:asWKT ?x .
             FILTER(?f != ?g) FILTER(st:ST_DWithin(?w, ?x, 0.001))"
        )
    };
    let cases = [
        (near(&of("Bridge")), false),
        (near(&of("Tunnel")), true),
        (near("?f geo:hasGeometry/geo:asWKT ?w ."), true),
        // What the class is, is not in a triple of a constant.
        (
            near(&format!(
                "VALUES ?c {{ <http://example.com/Bridge> }} ?f a ?c . {}",
                "?f geo:hasGeometry/geo:asWKT ?w ."
            )),
            false,
        ),
        (
            near(&format!(
                "{{ {} }} UNION {{ {} }}",
                of("Bridge"),
                of("Tunnel")
            )),
            true,
        ),
        // Of a class without geometries nothing was left out.
        (near(&of("Nothing")), false),
        (pairs("Bridge", "Bridge"), false),
        (pairs("Bridge", "Tunnel"), true),
        (
            format!(
                "GRAPH <urn:Bridge> {{ {} }}",
                near("?f geo:hasGeometry/geo:asWKT ?w .")
            ),
            false,
        ),
        (
            format!(
                "GRAPH <urn:Tunnel> {{ {} }}",
                near("?f geo:hasGeometry/geo:asWKT ?w .")
            ),
            true,
        ),
    ];
    for (body, expected) in cases {
        let (warning, rows) = warned(&base, &format!("SELECT ?f {{ {body} }}"));
        assert_eq!(rows.lines().count(), 1, "{body}: {rows}");
        assert_eq!(warning.is_some(), expected, "{body}: {warning:?}");
    }
    for (from, expected) in [
        ("FROM <urn:Bridge>", false),
        ("FROM <urn:Tunnel>", true),
        ("FROM <urn:Bridge> FROM <urn:empty>", false),
        ("FROM <urn:Bridge> FROM <urn:Tunnel>", true),
    ] {
        let body = near("?f geo:hasGeometry/geo:asWKT ?w .");
        let (warning, _) = warned(&base, &format!("SELECT ?f {from} {{ {body} }}"));
        assert_eq!(warning.is_some(), expected, "{from}: {warning:?}");
    }
}

/// The closest edge in degrees may not be the closest on the ground: the answer says so, each
/// time, and not when both sides are in metres.
#[test]
fn the_closest_edge_in_degrees_gives_a_warning() {
    let base = serve(false);
    // North of the point 0.0011 degrees (122 m), east of it 0.0012 (84 m).
    let snap = |wrap: fn(&str) -> String, tolerance: &str| {
        format!(
            r#"SELECT ?edge {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
              [] <http://w3id.org/tripletrail/fn#function> <http://w3id.org/tripletrail/pgr#pgr_findCloseEdges> ;
                 <http://w3id.org/tripletrail/pgr#tolerance> {tolerance} ;
                 <http://w3id.org/tripletrail/pgr#edge_id> ?edge .
              {{ SELECT ?pid ?geom {{ BIND(1 AS ?pid) BIND({} AS ?geom) }} }}
              {{ SELECT ?id ?source ?target ?geom {{
                  VALUES (?id ?source ?target ?g) {{
                    ("north" 1 2 "LINESTRING(3.71 51.0511, 3.73 51.0511)"^^geo:wktLiteral)
                    ("east" 3 4 "LINESTRING(3.7212 51.04, 3.7212 51.06)"^^geo:wktLiteral) }}
                  BIND({} AS ?geom) }} }} }} }}"#,
            wrap("\"POINT(3.72 51.05)\"^^geo:wktLiteral"),
            wrap("?g")
        )
    };
    let degrees = snap(str::to_owned, "0.01");
    for _ in 0..2 {
        let (warning, rows) = warned(&base, &degrees);
        let warning = warning.expect("a warning");
        assert!(
            warning.contains("CRS84") && warning.contains("st:ST_Transform"),
            "{warning}"
        );
        assert_eq!(rows, "edge\r\nnorth\r\n");
    }
    let metres = snap(|g| format!("st:ST_Transform({g}, 31370)"), "500");
    assert_eq!(
        warned(&base, &metres),
        (None, "edge\r\neast\r\n".to_owned())
    );
}

/// Compatibility rules that no edge has a value for give a warning, each time (#2029).
#[test]
fn rules_that_compare_nothing_give_a_warning() {
    let base = serve(false);
    ureq::post(&format!("{base}/ds/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <http://example.com/> PREFIX compat: <http://w3id.org/tripletrail/compat#>
             INSERT DATA { ex:track ex:gauge 1435 . ex:tram ex:gauge 1000 .
               GRAPH ex:rules { ex:gaugeRule a compat:Rule ; compat:vehiclePath ex:gauge ;
                 compat:edgePath ex:gauge ;
                 compat:constraint <http://www.w3.org/ns/shacl#hasValue> } }",
        )
        .unwrap();
    let route = |focus: &str| {
        warned(
            &base,
            &format!(
                r#"SELECT (COUNT(?edge) AS ?edges) {{ SERVICE <http://w3id.org/tripletrail/pgr> {{
                  [] <http://w3id.org/tripletrail/fn#function> <http://w3id.org/tripletrail/fn#route> ;
                     <http://w3id.org/tripletrail/pgr#start_vid> 1 ;
                     <http://w3id.org/tripletrail/pgr#end_vid> 2 ;
                     <http://w3id.org/tripletrail/fn#vehicle> <http://example.com/tram> ;
                     <http://w3id.org/tripletrail/fn#rules> <http://example.com/rules> ; {focus}
                     <http://w3id.org/tripletrail/pgr#edge> ?edge .
                  {{ SELECT ?id ?source ?target ?cost ?c_track {{ VALUES (?id ?source ?target ?cost ?c_track) {{
                      (<http://example.com/section> 1 2 1 <http://example.com/track>) }} }} }} }} }}"#
            ),
        )
    };
    for _ in 0..2 {
        let (warning, rows) = route("");
        let warning = warning.expect("a warning");
        assert!(
            warning.contains("<http://example.com/gauge> of ?id"),
            "{warning}"
        );
        assert_eq!(rows, "edges\r\n1\r\n");
    }
    let focus = "<http://w3id.org/tripletrail/fn#focus> \"c_track\" ;";
    assert_eq!(route(focus), (None, "edges\r\n0\r\n".to_owned()));
}

/// The geometries of a class that the query does not name are not compared, also when a test
/// reads the measure of each pair from a `BIND`: they give no warning.
#[test]
fn a_join_with_a_measure_says_nothing_of_other_classes() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> . @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    const CRS: &str = "<http://www.opengis.net/def/crs/EPSG/0/31370> ";
    for (id, class, wkt) in [
        (
            "r",
            "Road",
            format!("{CRS}LINESTRING(150000 170000, 150300 170000)"),
        ),
        (
            "f",
            "Zone",
            format!(
                "{CRS}POLYGON((150100 169000, 150200 169000, 150200 171000, 150100 171000, 150100 169000))"
            ),
        ),
        ("a", "Address", "POINT(4.36 50.84)".to_owned()),
    ] {
        ttl += &format!(
            "ex:{id} a ex:{class} ; geo:hasGeometry [ geo:asWKT \"{wkt}\"^^geo:wktLiteral ] .\n"
        );
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let options = Options {
        threads: 2,
        ..Options::default()
    };
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let join = |zone: &str| {
        format!(
            "SELECT ?m {{ ?r a <http://example.com/Road> ; geo:hasGeometry/geo:asWKT ?rg .
               ?f a <http://example.com/{zone}> ; geo:hasGeometry/geo:asWKT ?fg .
               FILTER(st:ST_Intersects(?rg, ?fg))
               BIND(st:ST_Length(st:ST_Intersection(?rg, ?fg)) AS ?m) FILTER(?m > 1) }}"
        )
    };
    assert_eq!(
        warned(&base, &join("Zone")),
        (None, "m\r\n100\r\n".to_owned())
    );
    // The class in CRS84 itself is named in one.
    let (warning, rows) = warned(&base, &join("Address"));
    assert!(warning.is_some_and(|w| w.contains("EPSG:31370")));
    assert_eq!(rows, "m\r\n");
}
