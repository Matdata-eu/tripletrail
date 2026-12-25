//! A shapes profile on the readers (#1367): `profile=` on Search and the describe pages has
//! them read only the node shapes in that profile and those in none. An unknown profile is a
//! 400, what is kept from the shapes is kept per profile, the links carry the profile, and the
//! data itself is the same: a profile changes what is shown, never what may be read.

use serde_json::Value;
use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const EX: &str = "http://example.com/";

/// Stations for the public, operators for operations.
const SHAPES: &str = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
    @prefix tts: <http://w3id.org/tripletrail/shapes#> .
    @prefix ex: <http://example.com/> .
    @prefix geo: <http://www.opengis.net/ont/geosparql#> .
    ex:Public a tts:Profile .
    ex:Ops a tts:Profile .
    ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#336699" ;
        tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;
        sh:property [ sh:path ex:name ; sh:name "Station name" ] ; tts:inProfile ex:Public .
    ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator ; tts:color "#996633" ;
        tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ; tts:inProfile ex:Ops ."##;

fn start(dir: &Path) -> String {
    let engine = Engine::new_tripletrail();
    // A third station in a named graph, which the search (on the default graph) does not
    // count, and the shapes' `tts:instances` (of every graph) does.
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                ex:s1 a ex:Station ; ex:name "One" ; ex:operator ex:o1 .
                ex:s9 a ex:Station ; ex:name "Nine" .
                ex:o1 a ex:Operator ; ex:name "Op" .
                GRAPH <urn:other> { ex:s5 a ex:Station ; ex:name "Five" . }"#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Stations for the public, operators for operations.

    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(SHAPES);
    assert!(r.is_ok(), "{r:?}");
    base
}

fn get(url: &str) -> (u16, String) {
    match ureq::get(url).call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The classes `/search/classes` lists, with `profile=` when given, and their counts.
fn counted(base: &str, profile: Option<&str>) -> Vec<(String, u64)> {
    let query = profile.map_or(String::new(), |p| {
        format!("?profile={}", enc(&format!("{EX}{p}")))
    });
    let (code, body) = get(&format!("{base}/kg/search/classes{query}"));
    assert_eq!(code, 200, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    let mut ids: Vec<(String, u64)> = answer["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let id = c["id"].as_str().unwrap().to_owned();
            (id, c["count"].as_u64().unwrap_or(0))
        })
        .collect();
    ids.sort();
    ids
}

/// The classes `/search/classes` lists, with `profile=` when given.
fn classes(base: &str, profile: Option<&str>) -> Vec<String> {
    counted(base, profile)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

#[test]
fn search_reads_the_shapes_of_the_profile_and_keeps_each_apart() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-search");
    let base = start(&dir);
    let both = vec!["operator".to_owned(), "station".to_owned()];
    // Asked in turns: what one answer kept is never another's.
    assert_eq!(classes(&base, Some("Ops")), vec!["Operator"]);
    assert_eq!(classes(&base, None), both);
    assert_eq!(classes(&base, Some("Public")), vec!["station"]);
    assert_eq!(classes(&base, Some("Ops")), vec!["Operator"]);
    // Two profiles, repeated or with a comma: the shapes of either.
    let two = format!(
        "{}%2C{}",
        enc(&format!("{EX}Ops")),
        enc(&format!("{EX}Public"))
    );
    let (code, body) = get(&format!("{base}/kg/search/classes?profile={two}"));
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains("\"operator\"") && body.contains("\"station\""),
        "{body}"
    );
    // The results link to describe pages with the same profile.
    let model = enc(r#"{"class":"station"}"#);
    let (code, body) = get(&format!(
        "{base}/kg/search/results?m={model}&profile={}",
        enc(&format!("{EX}Public"))
    ));
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains(&format!("&profile={}", enc(&format!("{EX}Public")))),
        "{body}"
    );
}

#[test]
fn the_counts_are_kept_per_profile() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-counts");
    let base = start(&dir);
    // The first counts of this data are of the operators' profile: the stations are counted
    // in their own fill, the default graph's two, not the shapes' three of every graph.
    assert_eq!(
        counted(&base, Some("Ops")),
        vec![("Operator".to_owned(), 1)]
    );
    let all = vec![("Operator".to_owned(), 1), ("station".to_owned(), 2)];
    assert_eq!(counted(&base, None), all);
    assert_eq!(
        counted(&base, Some("Public")),
        vec![("station".to_owned(), 2)]
    );
}

#[test]
fn an_unknown_profile_is_refused() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-unknown");
    let base = start(&dir);
    for path in ["search/classes", "describe"] {
        let (code, body) = get(&format!(
            "{base}/kg/{path}?iri={}&profile={}",
            enc(&format!("{EX}s1")),
            enc(&format!("{EX}Typo"))
        ));
        assert_eq!(code, 400, "{path}: {body}");
        assert!(
            body.contains(&format!("Unknown profile <{EX}Typo>")),
            "{body}"
        );
    }
    let (code, _) = get(&format!("{base}/kg/search/classes?profile=not%20an%20iri"));
    assert_eq!(code, 400);
    // A preview's files may declare a profile of their own.
    let preview: Value = serde_json::from_str(
        &ureq::post(&format!("{base}/kg/tiles/preview"))
            .set("Content-Type", "text/turtle")
            .send_string(
                "@prefix tts: <http://w3id.org/tripletrail/shapes#> . \
                 <http://example.com/Draft> a tts:Profile .",
            )
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    let (code, body) = get(&format!(
        "{base}/kg/search/classes?preview={}&profile={}",
        preview["id"].as_str().unwrap(),
        enc(&format!("{EX}Draft"))
    ));
    assert_eq!(code, 200, "{body}");
    // A profile neither the preview's files nor the dataset's shapes know is still refused.
    let (code, body) = get(&format!(
        "{base}/kg/search/classes?preview={}&profile={}",
        preview["id"].as_str().unwrap(),
        enc(&format!("{EX}Typo"))
    ));
    assert_eq!(code, 400, "{body}");
}

#[test]
fn a_describe_page_keeps_the_profile_and_shows_the_same_data() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-describe");
    let base = start(&dir);
    let station = enc(&format!("{EX}s1"));
    let public = enc(&format!("{EX}Public"));
    // The page's links to other resources keep the profile.
    let (code, html) = get(&format!(
        "{base}/kg/describe?iri={station}&profile={public}&format=html"
    ));
    assert_eq!(code, 200, "{html}");
    assert!(
        html.contains(&format!(
            "iri={}&amp;profile={public}",
            enc(&format!("{EX}o1"))
        )) || html.contains(&format!("iri={}&profile={public}", enc(&format!("{EX}o1")))),
        "{html}"
    );
    // The page is laid out with the profile's shapes: the name of the station shape, which is
    // in the public profile, not in the operations one.
    let (code, ops) = get(&format!(
        "{base}/kg/describe?iri={station}&profile={}&format=html",
        enc(&format!("{EX}Ops"))
    ));
    assert_eq!(code, 200, "{ops}");
    assert!(html.contains("Station name"), "{html}");
    assert!(!ops.contains("Station name"), "{ops}");
    // The data is the same with a profile as without: the profile only shapes the page.
    let turtle = |query: &str| {
        let (code, body) = get(&format!(
            "{base}/kg/describe?iri={station}{query}&format=nt"
        ));
        assert_eq!(code, 200, "{body}");
        let mut lines: Vec<String> = body.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    assert_eq!(turtle(&format!("&profile={public}")), turtle(""));
    assert_eq!(
        turtle(&format!("&profile={}", enc(&format!("{EX}Ops")))),
        turtle("")
    );
}

/// #1922: the shapes in the data declare and name profiles too. A caller who may not read
/// their graph gets the same answer as for a profile that nobody knows.
#[test]
fn a_profile_of_the_shapes_in_the_data_is_known_to_who_may_read_them() {
    use tripletrail_server::auth::{sha256, to_hex};
    let dir = tripletrail_testdir::tempdir("shapes-profile-data");
    std::fs::write(
        dir.join("ds.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
         @prefix ex: <https://example.org/policies/> .
         ex:M a sg:Policy ; sg:group \"modeller\" ; sg:readGraph <urn:data> , <urn:model> .
         ex:C a sg:Policy ; sg:group \"contractor\" ; sg:readGraph <urn:data> .",
    )
    .unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [
                {{"sha256": "{}", "agent": "https://example.org/people/m", "groups": ["modeller"]}},
                {{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor"]}}]}},
                "datasets": {{"kg": {{"policies": ["ds.ttl"]}}}}}}"#,
            to_hex(&sha256(b"m")),
            to_hex(&sha256(b"c"))
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                @prefix sh: <http://www.w3.org/ns/shacl#> .
                @prefix tts: <http://w3id.org/tripletrail/shapes#> .
                GRAPH <urn:data> { ex:p1 a ex:Painting . ex:t1 a ex:Statue . }
                GRAPH <urn:model> {
                    ex:Curators a tts:Profile ; sh:name "Curators" .
                    ex:Empty a tts:Profile .
                    ex:PaintingShape a sh:NodeShape ; sh:targetClass ex:Painting ;
                        tts:inProfile ex:Curators .
                    ex:StatueShape a sh:NodeShape ; sh:targetClass ex:Statue ;
                        tts:inProfile ex:Named .
                }"#
            .as_slice(),
        )
        .unwrap();
    engine.set_union_default_graph(true);
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let get = |key: &str, path: &str, profile: &str| {
        let r = ureq::get(&format!(
            "{base}/kg/{path}{}",
            enc(&format!("{EX}{profile}"))
        ))
        .set("Authorization", &format!("Bearer {key}"))
        .call();
        match r {
            Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let paths = [
        "search/classes?profile=".to_owned(),
        format!("describe?iri={}&profile=", enc(&format!("{EX}p1"))),
        "tiles/style.json?profile=".to_owned(),
    ];
    for path in &paths {
        // Declared and used, only used, and only declared.
        for profile in ["Curators", "Named", "Empty"] {
            let (code, body) = get("m", path, profile);
            assert_eq!(code, 200, "{path}{profile}: {body}");
        }
        for (key, profile) in [("m", "Typo"), ("c", "Typo"), ("c", "Curators")] {
            let (code, body) = get(key, path, profile);
            assert_eq!(code, 400, "{key} {path}{profile}: {body}");
            assert_eq!(body.trim(), format!("Unknown profile <{EX}{profile}>"));
        }
    }
    // The classes of the profile, and not those of another.
    let (_, body) = get("m", &paths[0], "Curators");
    assert!(body.contains("Painting"), "{body}");
    assert!(!body.contains("Statue"), "{body}");
}

#[test]
fn a_profile_never_shows_more_or_less_than_the_caller_may_read() {
    use tripletrail_server::auth::{sha256, to_hex};
    let dir = tripletrail_testdir::tempdir("shapes-profile-access");
    std::fs::write(
        dir.join("ds.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
         @prefix ex: <https://example.org/policies/> .
         ex:C a sg:Policy ; sg:group \"contractor\" ; sg:readGraph <urn:release> .",
    )
    .unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [
                {{"sha256": "{}", "agent": "https://example.org/people/a", "groups": ["tripletrail:admin"]}},
                {{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor"]}}]}},
                "datasets": {{"kg": {{"policies": ["ds.ttl"]}}}}}}"#,
            to_hex(&sha256(b"admin")),
            to_hex(&sha256(b"c"))
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                GRAPH <urn:release> { ex:s1 a ex:Station ; ex:name "One" . }
                GRAPH <urn:secret> { ex:s2 a ex:Station ; ex:name "Two" . }"#
                .as_slice(),
        )
        .unwrap();
    engine.set_union_default_graph(true);
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        @prefix ex: <http://example.com/> .
        ex:Public a tts:Profile .
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#336699" ;
            tts:inProfile ex:Public ."##;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Authorization", "Bearer admin")
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    assert!(r.is_ok(), "{r:?}");
    let as_contractor = |path: &str| {
        let r = ureq::get(&format!("{base}{path}"))
            .set("Authorization", "Bearer c")
            .set("Accept", "application/sparql-results+json")
            .call();
        let body = match r {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_string().unwrap(),
            Err(e) => panic!("{e}"),
        };
        serde_json::from_str::<Value>(&body).unwrap_or_else(|_| panic!("{path}: {body}"))
    };
    let found = |profile: &str| {
        let m = enc(r#"{"class":"station"}"#);
        let answer = as_contractor(&format!("/kg/search/results?m={m}{profile}"));
        let mut ids: Vec<String> = answer["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("{answer}"))
            .iter()
            .map(|r| {
                r["iri"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{r}"))
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    let sparql = as_contractor(&format!(
        "/kg/sparql?query={}",
        enc("SELECT ?s { ?s a <http://example.com/Station> }")
    ));
    let mut read: Vec<String> = sparql["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["s"]["value"].as_str().unwrap().to_owned())
        .collect();
    read.sort();
    assert_eq!(read, vec![format!("{EX}s1")]);
    // With the profile as without: what SPARQL gives the same caller, no more and no less.
    assert_eq!(found(""), read);
    assert_eq!(
        found(&format!("&profile={}", enc(&format!("{EX}Public")))),
        read
    );
}

#[test]
fn the_map_draws_the_collections_of_the_profile() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-map");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix ex: <http://example.com/> .
                @prefix geo: <http://www.opengis.net/ont/geosparql#> .
                ex:s1 a ex:Station ; ex:name "One" ; geo:hasGeometry ex:g1 .
                ex:g1 geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral .
                ex:o1 a ex:Operator ; ex:name "Op" ; geo:hasGeometry ex:g2 .
                ex:g2 geo:asWKT "POINT(4.40 50.80)"^^geo:wktLiteral ."#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(SHAPES);
    assert!(r.is_ok(), "{r:?}");
    let profile = |p: &str| enc(&format!("{EX}{p}"));
    let style = |query: &str| {
        let (code, body) = get(&format!("{base}/kg/tiles/style.json{query}"));
        assert_eq!(code, 200, "{body}");
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let layers = |style: &Value| {
        let mut ids: Vec<String> = style["layers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l["source-layer"].as_str().map(str::to_owned))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let public = style(&format!("?profile={}", profile("Public")));
    let ops = style(&format!("?profile={}", profile("Ops")));
    assert_eq!(layers(&public), vec!["Station"]);
    assert_eq!(layers(&ops), vec!["Operator"]);
    assert_eq!(layers(&style("")), vec!["Operator", "Station"]);
    // The tiles of a profile's style are drawn with its shapes.
    let tiles = public["sources"]["tripletrail"]["tiles"][0]
        .as_str()
        .unwrap();
    assert!(
        tiles.ends_with(&format!("&profile={}", profile("Public"))),
        "{tiles}"
    );
    // The same tile under two profiles: two answers, neither kept for the other.
    let tile = |query: &str| {
        let r = ureq::get(&format!("{base}/kg/tiles/all/0/0/0.mvt{query}"))
            .call()
            .unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader(), &mut bytes).unwrap();
        bytes
    };
    let made = || {
        let (_, body) = get(&format!("{base}/$/stats/kg"));
        let stats: Value = serde_json::from_str(&body).unwrap();
        stats["datasets"]["/kg"]["mapTilesMade"].as_u64().unwrap()
    };
    let whole = tile("");
    // The profiles' collections read as the dataset's own do: its kept layers serve them
    // (#1406), and no layer is drawn again.
    let before = made();
    let of_public = tile(&format!("?profile={}", profile("Public")));
    let of_ops = tile(&format!("?profile={}", profile("Ops")));
    assert_eq!(made(), before);
    assert_ne!(of_public, of_ops);
    assert_ne!(of_public, whole);
    assert_eq!(tile(&format!("?profile={}", profile("Public"))), of_public);
    assert_eq!(tile(""), whole);
    // A collection outside the profile is not there; an unknown profile is refused.
    let (code, _) = get(&format!(
        "{base}/kg/tiles/facets/Operator?profile={}",
        profile("Public")
    ));
    assert_eq!(code, 404);
    let (code, body) = get(&format!(
        "{base}/kg/tiles/style.json?profile={}",
        profile("Typo")
    ));
    assert_eq!(code, 400, "{body}");
}

#[test]
fn a_profile_whose_collection_reads_otherwise_is_read_on_its_own() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-own");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix ex: <http://example.com/> .
                @prefix geo: <http://www.opengis.net/ont/geosparql#> .
                @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
                ex:Depot rdfs:subClassOf ex:Station .
                ex:s1 a ex:Station ; geo:hasGeometry ex:g1 .
                ex:g1 geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral .
                ex:d1 a ex:Station, ex:Depot ; geo:hasGeometry ex:g2 .
                ex:g2 geo:asWKT "POINT(4.40 50.80)"^^geo:wktLiteral ."#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Each feature under its most specific class: the depot is no station while the depots'
    // collection is shown, which the public profile leaves out.
    let shapes = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .
        @prefix ex: <http://example.com/> .
        <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map ; tts:mostSpecificOnly true .
        ex:Public a tts:Profile .
        ex:Works a tts:Profile .
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ;
            tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .
        ex:DepotShape a sh:NodeShape ; sh:targetClass ex:Depot ; tts:inProfile ex:Works ;
            tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ."##;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    assert!(r.is_ok(), "{r:?}");
    let listed = |query: &str| {
        let (code, body) = get(&format!(
            "{base}/kg/tiles/features?collection=Station{query}"
        ));
        assert_eq!(code, 200, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        answer
    };
    let own = listed("");
    let public = listed(&format!("&profile={}", enc(&format!("{EX}Public"))));
    assert!(
        own.to_string().contains("s1") && !own.to_string().contains("d1"),
        "{own}"
    );
    assert!(
        public.to_string().contains("s1") && public.to_string().contains("d1"),
        "{public}"
    );
}

#[test]
fn a_shape_only_put_in_a_profile_keeps_its_generated_geometry_and_properties() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-bare");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix ex: <http://example.com/> .
                @prefix geo: <http://www.opengis.net/ont/geosparql#> .
                ex:s1 a ex:Station ; ex:code "S1" ; geo:hasGeometry ex:g1 .
                ex:g1 geo:asWKT "POINT(4.35 50.85)"^^geo:wktLiteral .
                ex:x1 a ex:Section ; ex:code "X1" ; geo:hasGeometry ex:g2 .
                ex:g2 geo:asWKT "LINESTRING(4.35 50.85, 4.40 50.80)"^^geo:wktLiteral ."#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Only a name and a profile: the docs' way to put a class in a profile (#1419).
    let shapes = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        @prefix ex: <http://example.com/> .
        ex:Public a tts:Profile .
        ex:Works a tts:Profile .
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; sh:name "Station" ;
            tts:inProfile ex:Public ."#;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/p.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    assert!(r.is_ok(), "{r:?}");
    let collections = |query: &str| {
        let (code, body) = get(&format!("{base}/kg/tiles/style.json{query}"));
        assert_eq!(code, 200, "{body}");
        let style: Value = serde_json::from_str(&body).unwrap();
        let mut ids: Vec<String> = style["layers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|l| l["source-layer"].as_str().map(str::to_owned))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    };
    let profile = |p: &str| format!("?profile={}", enc(&format!("{EX}{p}")));
    assert_eq!(collections(""), vec!["Section", "Station"]);
    assert_eq!(collections(&profile("Public")), vec!["Section", "Station"]);
    // Another profile leaves the station out: the profile chooses where it shows.
    assert_eq!(collections(&profile("Works")), vec!["Section"]);
    // The station keeps its generated geometry and properties for the readers.
    let (code, body) = get(&format!("{base}/$/datasets/kg/shapes?reader=map"));
    assert_eq!(code, 200, "{body}");
    let mut graph = tripletrail::oxigraph::model::Graph::new();
    for t in tripletrail::oxigraph::io::RdfParser::from_format(RdfFormat::Turtle)
        .for_reader(body.as_bytes())
    {
        let q = t.unwrap();
        graph.insert(&tripletrail::oxigraph::model::Triple::new(
            q.subject,
            q.predicate,
            q.object,
        ));
    }
    let named = |iri: &str| tripletrail::oxigraph::model::NamedNode::new(iri).unwrap();
    let station_shapes: Vec<_> = graph
        .subjects_for_predicate_object(
            &named("http://www.w3.org/ns/shacl#targetClass"),
            &named(&format!("{EX}Station")),
        )
        .map(|s| s.into_owned())
        .collect();
    let has = |p: &str| {
        station_shapes
            .iter()
            .any(|s| graph.object_for_subject_predicate(s, &named(p)).is_some())
    };
    assert!(
        has("http://w3id.org/tripletrail/shapes#geometry"),
        "the station's shape has no geometry: {body}"
    );
    assert!(
        has("http://www.w3.org/ns/shacl#property"),
        "the station's shape has no property shapes: {body}"
    );
    let (code, body) = get(&format!("{base}/kg/search/classes{}", profile("Public")));
    assert_eq!(code, 200, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    let station = answer["classes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "Station")
        .unwrap_or_else(|| panic!("{body}"));
    assert!(
        station["geometry"].as_bool().unwrap_or(false) || !station["geometry"].is_null(),
        "{station}"
    );
    assert!(station.to_string().contains("code"), "{station}");
}
