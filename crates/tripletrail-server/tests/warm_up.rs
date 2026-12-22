//! The map made ahead of its first visitor (#92): `serve` warms each dataset's collections
//! and facets once the datasets are open, and the unfiltered counts are kept until the next
//! write (#258).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// What `f` answers once it answers something, within 30 s.
fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Some(t) = f() {
            return t;
        }
        assert!(std::time::Instant::now() < until, "not within 30 s");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn the_map_is_made_before_its_first_request() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; ex:kind ex:Halt ; geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; ex:speed 160 ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1 1, 2 2)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    // A result cache, whose counts tell how many queries the engine was asked.
    engine.set_result_cache(16 << 20);
    let store = engine.clone();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let done = handle.warm_map("kg").unwrap();
    assert!(
        done.starts_with("map ready: 2 collections and their facets in "),
        "{done}"
    );
    assert!(!done.contains("failed"), "{done}");
    let get = |path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    // The queries the engine was asked, answered from its result cache or not.
    let asked = || {
        let stats = store.result_cache_stats();
        stats.hits + stats.misses
    };
    // Requests read what it made: the same collections and counts, without asking the
    // engine anything, however many collections a request names (#258).
    let before = asked();
    let facets = get("facets/Station");
    assert_eq!(facets["features"], 2, "{facets}");
    let both = get("facets?collection=Station&collection=Line");
    assert_eq!(both["features"], 3, "{both}");
    assert_eq!(asked(), before);
    // What it made counts in the dataset's memory (#392), as do the string ranks.
    assert!(handle.warm_ranks("kg").is_some());
    let stats: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/stats/kg"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    let s = &stats["datasets"]["/kg"];
    let memory = s["memory"].as_object().unwrap();
    assert!(memory["mapCaches"].as_u64().unwrap() > 0, "{s}");
    assert!(memory["stringRanks"].as_u64().unwrap() > 0, "{s}");
    let sum: u64 = memory.values().map(|v| v.as_u64().unwrap()).sum();
    assert_eq!(sum, s["memoryBytes"].as_u64().unwrap(), "{s}");
    // A box is counted from the facet index the warm-up made, and the collection's features
    // and those without a geometry are the kept counts: no query either (#887).
    let hubs = get("facets/Station?bbox=0.5,0.5,1.5,1.5");
    assert_eq!(hubs["features"], 1, "{hubs}");
    assert_eq!(asked(), before);
    // A write makes the kept counts stale: the next request is answered them, marked so,
    // while the map is warmed again in the background (#438); then the new counts.
    store
        .update(
            "INSERT DATA { <http://example.com/s3> a <http://example.com/Station> ; \
             <http://www.opengis.net/ont/geosparql#hasGeometry> <http://example.com/g3> . \
             <http://example.com/g3> <http://www.opengis.net/ont/geosparql#asWKT> \
             \"POINT(3 3)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> }",
        )
        .unwrap();
    let facets = get("facets/Station");
    assert_eq!(facets["features"], 2, "{facets}");
    assert_eq!(facets["stale"], true, "{facets}");
    // The warm-up that request started may already be over (it takes a few ms here): then
    // this one is answered the new counts, and never a mix marked fresh.
    let both = get("facets?collection=Station&collection=Line");
    let expected = if both["stale"] == true { 3 } else { 4 };
    assert_eq!(both["features"], expected, "{both}");
    let fresh = wait_for(|| {
        let f = get("facets?collection=Station&collection=Line");
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(fresh["features"], 4, "{fresh}");
    // Filtered counts are never stale: they are counted on the data as it is.
    let hubs = get("facets/Station?bbox=2.5,2.5,3.5,3.5");
    assert_eq!(hubs["features"], 1, "{hubs}");
    assert!(hubs["stale"].is_null(), "{hubs}");
    assert!(
        handle
            .warm_map("nowhere")
            .unwrap_err()
            .contains("no dataset")
    );
}

#[test]
fn the_warm_up_counts_each_named_graph_too() {
    // Two countries' railways, each in its graph (#478): a map that shows one at a time asks
    // for `graph=` facets.
    let trig = "@prefix ex: <http://example.com/> .\n\
                @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                ex:g1 { ex:s1 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
                        ex:s2 a ex:Station ; ex:kind ex:Halt ; geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] . }\n\
                ex:g2 { ex:s3 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(3 3)\"^^geo:wktLiteral ] . }\n";
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    engine.set_result_cache(16 << 20);
    let store = engine.clone();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let done = handle.warm_map("kg").unwrap();
    assert!(
        done.starts_with("map ready: 1 collection and its facets in "),
        "{done}"
    );
    assert!(
        done.ends_with(", and in each of its 2 named graphs"),
        "{done}"
    );
    let get = |path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let asked = || {
        let stats = store.result_cache_stats();
        stats.hits + stats.misses
    };
    // Each graph's counts are read from what the warm-up made, without asking the engine.
    let before = asked();
    let one = get("facets/Station?graph=http://example.com/g1");
    assert_eq!(one["features"], 2, "{one}");
    let two = get("facets?collection=Station&graph=http://example.com/g2");
    assert_eq!(two["features"], 1, "{two}");
    assert_eq!(asked(), before);
    // Graphs the warm-up did not count, as two at once, are counted on each request: they are
    // not kept, so they never push out what the warm-up made.
    let both = "facets/Station?graph=http://example.com/g1&graph=http://example.com/g2";
    assert_eq!(get(both)["features"], 3);
    let once = asked();
    assert!(once > before);
    assert_eq!(get(both)["features"], 3);
    assert!(asked() > once);
    let before = asked();
    assert_eq!(
        get("facets/Station?graph=http://example.com/g1")["features"],
        2
    );
    assert_eq!(asked(), before);
    // Another filter beside the graph is counted, in the facet index the warm-up made, without
    // asking the engine either (#1544).
    let near = get("facets/Station?graph=http://example.com/g1&bbox=0.5,0.5,1.5,1.5");
    assert_eq!(near["features"], 1, "{near}");
    assert_eq!(asked(), before);
    // After a write, the graph's counts of the data before it, marked stale (#438), until
    // the map is warmed again; then the new ones.
    store
        .update(
            "INSERT DATA { GRAPH <http://example.com/g2> { <http://example.com/s4> a <http://example.com/Station> ; \
             <http://www.opengis.net/ont/geosparql#hasGeometry> <http://example.com/w4> . \
             <http://example.com/w4> <http://www.opengis.net/ont/geosparql#asWKT> \
             \"POINT(4 4)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> } }",
        )
        .unwrap();
    let stale = get("facets/Station?graph=http://example.com/g2");
    if stale["stale"] == true {
        assert_eq!(stale["features"], 1, "{stale}");
    }
    let fresh = wait_for(|| {
        let f = get("facets/Station?graph=http://example.com/g2");
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(fresh["features"], 2, "{fresh}");
}

#[test]
fn the_map_is_made_again_once_a_load_is_over() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let mut watch = handle.map_watch("kg");
    handle.warm_map("kg").unwrap();
    // Nothing changed: nothing to do.
    assert!(handle.rewarm_map("kg", &mut watch).is_none());
    let more = "<http://example.com/s2> a <http://example.com/Station> ; \
                <http://www.opengis.net/ont/geosparql#hasGeometry> [ \
                <http://www.opengis.net/ont/geosparql#asWKT> \"POINT(2 2)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> ] .";
    ureq::post(&format!("{base}/kg/data"))
        .set("Content-Type", "text/turtle")
        .send_string(more)
        .unwrap();
    // The load is seen first, and warmed at the call after, once the dataset kept still.
    assert!(handle.rewarm_map("kg", &mut watch).is_none());
    let done = handle.rewarm_map("kg", &mut watch).unwrap().unwrap();
    assert!(
        done.starts_with("map ready: 1 collection and its facets"),
        "{done}"
    );
    assert!(handle.rewarm_map("kg", &mut watch).is_none());
    let facets: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/tiles/facets/Station"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(facets["features"], 2, "{facets}");
    assert!(handle.rewarm_map("nowhere", &mut watch).is_none());
}

/// The warm-up reads the boxes of the lines a collection draws between two ends (#479), so
/// the first request for a window does not make every line: here the window meets one of
/// them, and the other sections have a geometry of their own.
#[test]
fn the_warm_up_reads_the_boxes_of_lines_between_two_ends() {
    let dir = tripletrail_testdir::tempdir("warm-line-boxes");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:a a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n\
               ex:b a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral ] .\n\
               ex:c a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(10.3 10.8)\"^^geo:wktLiteral ] .\n\
               ex:straight a ex:Section ; ex:from ex:a ; ex:to ex:b .\n\
               ex:drawn a ex:Section ; ex:from ex:a ; ex:to ex:c ;\n\
                 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.9, 4.5 50.9)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let section = "@prefix ex: <http://example.com/> .\n\
                   @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                   @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                   @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                   ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"section\" ;\n\
                     tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ,\n\
                       [ tts:lineBetween ( ( ex:from geo:hasGeometry geo:asWKT ) ( ex:to geo:hasGeometry geo:asWKT ) ) ; sh:order 1 ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Section.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(section)
        .unwrap();
    let done = handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    let facets = |bbox: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/facets/section?bbox={bbox}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    // The window's part of the query that the answer shows.
    let window = |answer: &serde_json::Value| -> String {
        let query = answer["query"].as_str().unwrap();
        query[query.find("{ SELECT DISTINCT ?f").unwrap()..].to_owned()
    };
    const LINE: &str = "ST_MakeLine";
    // A window that meets no line between stations leaves the line way out of the query.
    let own = facets("4.39,50.89,4.41,50.91");
    assert_eq!(own["features"], 1, "{own}");
    assert!(!window(&own).contains(LINE), "{own}");
    // One that meets a line makes that line alone.
    let line = facets("4.39,50.79,4.41,50.81");
    assert_eq!(line["features"], 1, "{line}");
    let query = window(&line);
    assert!(query.contains(LINE), "{query}");
    assert!(
        query.contains("VALUES ?f { <http://example.com/straight> }"),
        "{query}"
    );
}

/// A server on `trig` (TriG, union default graph), warmed or not.
fn served(trig: &str, warmed: bool) -> (String, Engine) {
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    engine.set_result_cache(16 << 20);
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine.clone())],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    if warmed {
        let done = handle.warm_map("kg").unwrap();
        assert!(!done.contains("failed"), "{done}");
    }
    (base, engine)
}

#[test]
fn a_window_s_facets_from_the_warm_up_s_index_are_those_of_its_queries() {
    // Stations on a grid and lines across it, in two graphs (#483): some lines' boxes meet a
    // window that the lines themselves miss, and some lines cross its edge.
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..36 {
        let (x, y) = (i % 6, i / 6);
        let graph = if i % 2 == 0 { "g1" } else { "g2" };
        let status = ["open", "closed", "planned"][i % 3];
        let power = if i % 4 == 0 { "ac" } else { "dc" };
        trig.push_str(&format!(
            "ex:{graph} {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; ex:power ex:{power} ; \
             ex:length {} ; geo:hasGeometry [ geo:asWKT \"POINT({x}.5 {y}.5)\"^^geo:wktLiteral ] . }}\n",
            (i * 7) % 50
        ));
    }
    for i in 0..12 {
        let graph = if i % 2 == 0 { "g1" } else { "g2" };
        let status = ["open", "closed"][i % 2];
        // From the left edge to the top, and back down: their boxes cover most windows.
        let (a, b) = (i as f64 * 0.5, 6.0 - i as f64 * 0.5);
        trig.push_str(&format!(
            "ex:{graph} {{ ex:l{i} a ex:Line ; ex:status ex:{status} ; ex:speed {} ; \
             geo:hasGeometry [ geo:asWKT \"LINESTRING(0 {a}, {b} 6)\"^^geo:wktLiteral ] . }}\n",
            80 + i * 10
        ));
    }
    let (warm, warm_engine) = served(&trig, true);
    let (cold, _) = served(&trig, false);
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let asked = || {
        let stats = warm_engine.result_cache_stats();
        stats.hits + stats.misses
    };
    let g1 = "graph=http://example.com/g1";
    let open = "status=http%3A%2F%2Fexample.com%2Fopen";
    for window in [
        "0.2,0.2,2.8,2.8",
        "1,1,4,3",
        "4.6,0.1,5.9,1.9",
        "-10,-10,10,10",
        "7,7,8,8",
    ] {
        for more in ["", g1, open] {
            let path = format!("facets?collection=Station&collection=Line&bbox={window}&{more}");
            let before = asked();
            let (a, b) = (get(&warm, &path), get(&cold, &path));
            assert_eq!(a, b, "{path}");
            assert!(a["features"].as_u64().is_some(), "{a}");
            if more.is_empty() {
                // Counted in the index: a query of the edge's geometries at most, per collection.
                assert!(
                    asked() - before <= 6,
                    "{path}: {} queries",
                    asked() - before
                );
            }
        }
        let one = format!("facets/Line?bbox={window}");
        assert_eq!(get(&warm, &one), get(&cold, &one), "{one}");
    }
    // The facets have values to count.
    let some = get(&warm, "facets/Station?bbox=0.2,0.2,2.8,2.8");
    assert!(some["features"].as_u64().unwrap() > 0, "{some}");
    assert!(some["facets"].as_array().unwrap().len() >= 2, "{some}");
}

#[test]
fn a_window_after_a_write_is_answered_from_the_index_before_it_until_the_map_is_warmed() {
    // Stations and lines across a grid (#501): after a write, the first window's facets come
    // from the facet index of the data before it, marked stale, then from the new data.
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..25 {
        let (x, y) = (i % 5, i / 5);
        let status = ["open", "closed"][i % 2];
        trig.push_str(&format!(
            "ex:g1 {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; ex:length {i} ; \
             geo:hasGeometry [ geo:asWKT \"POINT({x}.5 {y}.5)\"^^geo:wktLiteral ] . }}\n"
        ));
    }
    for i in 0..8 {
        let (a, b) = (i as f64 * 0.6, 5.0 - i as f64 * 0.6);
        trig.push_str(&format!(
            "ex:g1 {{ ex:l{i} a ex:Line ; ex:speed {} ; \
             geo:hasGeometry [ geo:asWKT \"LINESTRING(0 {a}, {b} 5)\"^^geo:wktLiteral ] . }}\n",
            80 + i * 10
        ));
    }
    let added = "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:g1 { ex:s99 a ex:Station ; ex:status ex:open ; ex:length 99 ; \
                 geo:hasGeometry [ geo:asWKT \"POINT(1.2 1.2)\"^^geo:wktLiteral ] . }\n";
    let (warm, engine) = served(&trig, true);
    let (cold, _) = served(&format!("{trig}{added}"), false);
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    fn fresh(mut v: serde_json::Value) -> serde_json::Value {
        if let Some(o) = v.as_object_mut() {
            o.remove("stale");
            for c in o.values_mut() {
                if let Some(a) = c.as_array_mut() {
                    for x in a {
                        *x = fresh(x.take());
                    }
                }
            }
        }
        v
    }
    let path = "facets?collection=Station&collection=Line&bbox=0.2,0.2,2.8,2.8";
    let before = get(&warm, path);
    assert!(before["stale"].is_null(), "{before}");
    engine.load(RdfFormat::TriG, added.as_bytes()).unwrap();
    // The first request after the write: the counts of the data before it, marked so, each
    // collection's from one version.
    let stale = get(&warm, path);
    assert_eq!(stale["stale"], true, "{stale}");
    assert!(
        stale["collections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["stale"] == true),
        "{stale}"
    );
    assert_eq!(fresh(stale), before);
    // Once the map is warmed again: fresh, and what a server started on the new data answers.
    let after = wait_for(|| {
        let f = get(&warm, path);
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(after, get(&cold, path));
    assert_ne!(after, before);
}

#[test]
fn filtered_facets_and_the_feature_list_after_a_write_use_the_index_before_it() {
    // Stations on a grid (#559): after a write, until the map is warmed again, filtered facets
    // count the facets they do not filter in the index of the data before it, and the feature
    // list takes its boxes from there, reading only the added stations' geometries. Both are
    // marked stale; without the index, each facet and every station's geometry was read again.
    // The write adds a station and changes another's power and place: the stale answers show
    // the changed one as it was, which they could only have from the index.
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        let (x, y) = (i % 8, i / 8);
        let status = ["open", "closed"][i % 2];
        let power = ["ac", "dc", "none"][i % 3];
        let owner = ["a", "b", "c", "d"][i % 4];
        trig.push_str(&format!(
            "ex:g1 {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; ex:power ex:{power} ; \
             ex:owner ex:{owner} ; ex:length {i} ; \
             geo:hasGeometry [ geo:asWKT \"POINT({x}.5 {y}.5)\"^^geo:wktLiteral ] . }}\n"
        ));
    }
    let write = "PREFIX ex: <http://example.com/>\n\
                 PREFIX geo: <http://www.opengis.net/ont/geosparql#>\n\
                 INSERT DATA { GRAPH ex:g1 { ex:s99 a ex:Station ; ex:status ex:open ; \
                   ex:power ex:ac ; ex:owner ex:a ; ex:length 99 ; geo:hasGeometry ex:s99g . \
                   ex:s99g geo:asWKT \"POINT(1.2 1.2)\"^^geo:wktLiteral } } ;\n\
                 DELETE { GRAPH ex:g1 { ex:s0 ex:power ?p . ?g geo:asWKT ?w } }\n\
                 INSERT { GRAPH ex:g1 { ex:s0 ex:power ex:dc . \
                   ?g geo:asWKT \"POINT(3.3 3.3)\"^^geo:wktLiteral } }\n\
                 WHERE { GRAPH ex:g1 { ex:s0 ex:power ?p ; geo:hasGeometry ?g . ?g geo:asWKT ?w } }";
    // A server for each of the two requests: the first stale answer starts the warm-up, which
    // could end before a second request on the same server.
    let (warm, engine) = served(&trig, true);
    let (warm_list, list_engine) = served(&trig, true);
    let (cold, cold_engine) = served(&trig, false);
    cold_engine.update(write).unwrap();
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let open = "status=http%3A%2F%2Fexample.com%2Fopen";
    let facets = format!("facets/Station?{open}");
    let list = format!("features?collection=Station&{open}");
    let power = |f: &serde_json::Value| -> serde_json::Value {
        f["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "power")
            .cloned()
            .unwrap_or_else(|| panic!("no power facet: {f}"))
    };
    let row = |l: &serde_json::Value, iri: &str| -> serde_json::Value {
        l["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["iri"] == iri)
            .cloned()
            .unwrap_or_else(|| panic!("no {iri}: {l}"))
    };
    let before = get(&warm, &facets);
    assert!(before["stale"].is_null(), "{before}");
    assert!(get(&warm_list, &list)["stale"].is_null());
    engine.update(write).unwrap();
    list_engine.update(write).unwrap();
    // The first requests after it, stale. The filter is tested on the new data: the added
    // station is kept. The power facet is counted in the index: s0 is still "ac" there.
    let stale = get(&warm, &facets);
    assert_eq!(stale["stale"], true, "{stale}");
    let new = get(&cold, &facets);
    assert_eq!(stale["features"], new["features"], "{stale}");
    assert_eq!(power(&stale), power(&before), "{stale}");
    assert_ne!(power(&stale), power(&new), "{stale}");
    // The list: the added station read with its geometry, s0 where the index has it.
    let listed = get(&warm_list, &list);
    assert_eq!(listed["stale"], true, "{listed}");
    let fresh_list = get(&cold, &list);
    assert_eq!(listed["total"], fresh_list["total"]);
    assert_eq!(
        row(&listed, "http://example.com/s99"),
        row(&fresh_list, "http://example.com/s99")
    );
    let s0 = row(&listed, "http://example.com/s0");
    assert_eq!(
        (s0["lon"].as_f64(), s0["lat"].as_f64()),
        (Some(0.5), Some(0.5)),
        "{s0}"
    );
    assert_eq!(
        row(&fresh_list, "http://example.com/s0")["lon"].as_f64(),
        Some(3.3)
    );
    // Once the map is warmed again: fresh, and what a server started on the new data answers.
    let after = wait_for(|| {
        let f = get(&warm, &facets);
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(after, new);
    let after = wait_for(|| {
        let f = get(&warm_list, &list);
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(after, fresh_list);
}

/// The first counts after a write, answered stale (#438), are labelled with the labels kept
/// for the data they were counted on, not looked up again (#502: on RINF the lookups were
/// 0.55 s of the first request's 0.56 s); once the map is warmed again, the new labels.
#[test]
fn stale_counts_keep_the_labels_of_their_version() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
               ex:Hub rdfs:label \"Hub\" .\n\
               ex:s1 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let store = engine.clone();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let done = handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    let get = |path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let kind = |answer: &serde_json::Value| -> (u64, String) {
        let facet = answer["collections"][0]["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "kind")
            .cloned()
            .unwrap();
        let value = &facet["values"][0];
        (
            value["count"].as_u64().unwrap(),
            value["label"].as_str().unwrap_or_default().to_owned(),
        )
    };
    let path = "facets?collection=Station";
    assert_eq!(kind(&get(path)), (2, "Hub".to_owned()));
    // A third hub, and the hubs' label changed.
    store
        .update(
            "PREFIX ex: <http://example.com/> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> \
             DELETE DATA { ex:Hub rdfs:label \"Hub\" } ; \
             INSERT DATA { ex:Hub rdfs:label \"Main station\" . ex:s3 a ex:Station ; ex:kind ex:Hub ; \
             <http://www.opengis.net/ont/geosparql#hasGeometry> ex:g3 . \
             ex:g3 <http://www.opengis.net/ont/geosparql#asWKT> \
             \"POINT(3 3)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> }",
        )
        .unwrap();
    // The counts before the write, and the label they were counted with.
    let stale = get(path);
    assert_eq!(stale["stale"], true, "{stale}");
    assert_eq!(kind(&stale), (2, "Hub".to_owned()), "{stale}");
    // Warmed again: the new count and the new label.
    let fresh = wait_for(|| {
        let f = get(path);
        (f["stale"].is_null()).then_some(f)
    });
    assert_eq!(kind(&fresh), (3, "Main station".to_owned()), "{fresh}");
}

/// The stations of a graph, as TriG: `(i, status, x, y)` each, its geometry a node of its own.
fn stations(graph: &str, of: &[(usize, &str, f64, f64)]) -> String {
    let mut out = String::new();
    for (i, status, x, y) in of {
        out.push_str(&format!(
            "ex:{graph} {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; ex:length {i} ; \
             geo:hasGeometry ex:gs{i} . ex:gs{i} geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral . }}\n"
        ));
    }
    out
}

#[test]
fn after_a_write_the_facet_index_is_brought_up_to_date_as_a_new_one_would_be_made() {
    // Stations in two graphs (#508): after each write, the warm-up re-reads only the features
    // it could have changed, and the windows' facets are those of a server started on the
    // data as it is then.
    const PREFIXES: &str = "@prefix ex: <http://example.com/> .\n\
                            @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n";
    let grid = |from: usize, to: usize, skip: &[usize]| -> Vec<(usize, &'static str, f64, f64)> {
        (from..to)
            .filter(|i| !skip.contains(i))
            .map(|i| {
                let k = i % 25;
                (
                    i,
                    ["open", "closed"][i % 2],
                    (k % 5) as f64 + 0.5,
                    (k / 5) as f64 + 0.5,
                )
            })
            .collect()
    };
    let g1 = grid(0, 25, &[]);
    let g2 = grid(25, 40, &[]);
    let trig = format!("{PREFIXES}{}{}", stations("g1", &g1), stations("g2", &g2));
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    handle.warm_map("kg").unwrap();
    let paths = [
        "facets?collection=Station&bbox=0.2,0.2,2.8,2.8",
        "facets?collection=Station&bbox=1.6,1.6,4.9,4.9",
        "facets?collection=Station&bbox=-10,-10,10,10",
        "facets?collection=Station&bbox=0,0,3,3&graph=http%3A%2F%2Fexample.com%2Fg2",
    ];
    // Tiles with `graph=` and `bbox=`, drawn from the index brought up to date (#868), and
    // read with their queries on a server that was not warmed.
    let g = |g: &str| format!("graph=http%3A%2F%2Fexample.com%2F{g}");
    let tiles = [
        format!("all/6/32/31.mvt?{}", g("g1")),
        format!("all/6/32/31.mvt?{}&{}&color=status", g("g2"), g("g3")),
        format!("all/6/32/31.mvt?{}&bbox=0.2,0.2,2.8,2.8", g("g1")),
        "all/6/32/31.mvt?bbox=1.6,1.6,4.9,4.9&prop=status".to_owned(),
        format!("all/6/32/31.mvt?{}", g("none")),
    ];
    let tile = |base: &str, path: &str| -> Vec<u8> {
        let r = ureq::get(&format!("{base}/kg/tiles/{path}"))
            .call()
            .unwrap();
        let mut body = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
        body
    };
    assert!(
        tile(&base, &tiles[0]).len() > 100,
        "the tile draws stations"
    );
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let graph = |g: &str| format!("{base}/kg/data?graph=http%3A%2F%2Fexample.com%2F{g}");
    let nt = |trig: &str| -> String {
        // The graph's triples alone, as Turtle.
        trig.lines()
            .filter_map(|l| {
                let inner = l.split_once("{ ")?.1.rsplit_once(" }")?.0;
                Some(format!("{inner}\n"))
            })
            .collect()
    };
    let check = |data: &str, what: &str| {
        let done = handle.warm_map("kg").unwrap();
        assert!(
            done.contains("facet values of 1 collection brought up to date"),
            "{what}: {done}"
        );
        let (cold, _) = served(data, false);
        for path in paths {
            let now = get(&base, path);
            assert!(now["stale"].is_null(), "{what}: {now}");
            assert_eq!(now, get(&cold, path), "{what}: {path}");
        }
        for path in &tiles {
            assert_eq!(tile(&base, path), tile(&cold, path), "{what}: {path}");
        }
    };
    // One graph replaced: a station's status changed, one gone, one new, one moved by its
    // geometry's node alone (the station's own triples are as they were).
    let mut g1 = grid(0, 25, &[4]);
    g1[3].1 = "open";
    g1.push((60, "closed", 1.5, 1.5));
    let moved = g1.iter().position(|s| s.0 == 7).unwrap();
    g1[moved].2 = 4.5;
    let replaced = format!("{PREFIXES}{}", stations("g1", &g1));
    ureq::put(&graph("g1"))
        .set("Content-Type", "text/turtle")
        .send_string(&format!("{PREFIXES}{}", nt(&replaced)))
        .unwrap();
    let mut data = format!("{replaced}{}", stations("g2", &g2));
    check(&data, "replaced");
    // A graph added.
    let g3 = stations("g3", &grid(70, 80, &[]));
    ureq::put(&graph("g3"))
        .set("Content-Type", "text/turtle")
        .send_string(&format!("{PREFIXES}{}", nt(&g3)))
        .unwrap();
    data.push_str(&g3);
    check(&data, "added");
    // A graph removed.
    ureq::delete(&graph("g2")).call().unwrap();
    data = format!("{replaced}{g3}");
    check(&data, "removed");
    // A write to the default graph.
    let default = "ex:s90 a ex:Station ; ex:status ex:open ; ex:length 90 ; \
                   geo:hasGeometry ex:gs90 . ex:gs90 geo:asWKT \"POINT(2.5 2.5)\"^^geo:wktLiteral .\n";
    ureq::post(&format!("{base}/kg/data"))
        .set("Content-Type", "text/turtle")
        .send_string(&format!("{PREFIXES}{default}"))
        .unwrap();
    data.push_str(default);
    check(&data, "default graph");
}

/// A warm-up after a write that cannot make the new counts and facet index (out of time here;
/// a memory limit or a failing query alike) ends the stale answers (#511): the facets are
/// then counted on the data as it is, as a server started on it counts them, not answered
/// from the data before the write until the next restart.
#[test]
fn a_warm_up_that_cannot_finish_ends_the_stale_answers() {
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..16 {
        let (x, y) = (i % 4, i / 4);
        let status = ["open", "closed"][i % 2];
        trig.push_str(&format!(
            "ex:g1 {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; \
             geo:hasGeometry [ geo:asWKT \"POINT({x}.5 {y}.5)\"^^geo:wktLiteral ] . }}\n"
        ));
    }
    let added = "@prefix ex: <http://example.com/> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 ex:g1 { ex:s99 a ex:Station ; ex:status ex:open ; \
                 geo:hasGeometry [ geo:asWKT \"POINT(1.2 1.2)\"^^geo:wktLiteral ] . }\n";
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine.clone())],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let warm = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let done = handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    let (cold, _) = served(&format!("{trig}{added}"), false);
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let window = "facets?collection=Station&bbox=0.2,0.2,2.8,2.8";
    let all = "facets/Station";
    let before = (get(&warm, window), get(&warm, all));
    assert!(before.0["stale"].is_null() && before.1["stale"].is_null());
    // The write, then a warm-up with no time for anything but the collections, before any
    // request: one would warm the map again in the background, with time to finish.
    engine.load(RdfFormat::TriG, added.as_bytes()).unwrap();
    handle
        .warm_map_within("kg", std::time::Duration::ZERO)
        .unwrap();
    let after = (get(&warm, window), get(&warm, all));
    assert!(after.0["stale"].is_null(), "{}", after.0);
    assert!(after.1["stale"].is_null(), "{}", after.1);
    assert_eq!(after.0, get(&cold, window));
    assert_eq!(after.1, get(&cold, all));
    assert_ne!(after.0, before.0);
    assert_ne!(after.1, before.1);
}

/// A computed facet of sections that reads their tracks' classes and speeds (#508), the shape
/// of RINF's train checks.
const SECTION_SHAPES: &str = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key "section" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:kind ; tts:key "kind" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:fast ; tts:key "fast" ; tts:facet tts:Facet-Values ;
      tts:select """BIND(IF(EXISTS {
            { ?t (<http://example.com/isPartOf>|^<http://example.com/hasPart>) $this .
              ?t a <http://example.com/Track> .
              FILTER(EXISTS { ?t <http://example.com/speed> ?s FILTER(?s >= 160) }) }
            UNION
            { ?t (<http://example.com/isPartOf>|^<http://example.com/hasPart>) $this .
              ?t a <http://example.com/RunningTrack> .
              FILTER(EXISTS { ?t <http://example.com/speed> ?s FILTER(?s >= 160) }) } },
          <http://example.com/Meets>,
          IF(EXISTS { ?t (<http://example.com/isPartOf>|^<http://example.com/hasPart>) $this .
                      ?t <http://example.com/speed> ?s },
            <http://example.com/DoesNotMeet>, <http://example.com/NoData>)) AS ?value)""" ] .
"#;

/// A server on `ttl` with [`SECTION_SHAPES`], warmed.
fn sections_served(
    ttl: &str,
    name: &str,
) -> (
    String,
    tripletrail_server::Handle,
    tripletrail_testdir::TestDir,
) {
    let dir = tripletrail_testdir::tempdir(name);
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Section.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(SECTION_SHAPES)
        .unwrap();
    let done = handle.warm_map("kg").unwrap();
    assert!(!done.contains("failed"), "{done}");
    (base, handle, dir)
}

#[test]
fn after_a_write_a_computed_facet_is_brought_up_to_date_as_a_new_one_would_be_made() {
    // Sections whose computed facet reads their tracks (#508): after each write, which
    // changes only a track's triples, the warm-up brings the index up to date, and the
    // windows' facets are those of a server started on the data as it is then.
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..20 {
        let (x, y) = (i % 5, i / 5);
        ttl.push_str(&format!(
            "ex:s{i} a ex:Section ; ex:kind ex:k{} ; \
             geo:hasGeometry [ geo:asWKT \"POINT({x}.5 {y}.5)\"^^geo:wktLiteral ] .\n\
             ex:t{i}a a ex:Track ; ex:isPartOf ex:s{i} ; ex:speed {} .\n\
             ex:s{i} ex:hasPart ex:t{i}b . ex:t{i}b a ex:RunningTrack ; ex:speed {} .\n",
            i % 3,
            100 + (i * 37) % 120,
            80 + (i * 53) % 100,
        ));
    }
    let (base, handle, _dir) = sections_served(&ttl, "warm-computed-live");
    // The cold servers' folders, kept until the test ends.
    let mut folders = Vec::new();
    let paths = [
        "facets/section?bbox=0.2,0.2,2.8,2.8",
        "facets/section?bbox=1.6,1.6,4.9,4.9",
        "facets/section",
    ];
    let get = |base: &str, path: &str| -> serde_json::Value {
        serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/{path}"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap()
    };
    let update = |sparql: &str| {
        ureq::post(&format!("{base}/kg/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(&format!("PREFIX ex: <http://example.com/> {sparql}"))
            .unwrap();
    };
    let mut cold_count = 0;
    let mut check = |data: &str, what: &str| {
        let done = handle.warm_map("kg").unwrap();
        assert!(
            done.contains("collections brought up to date"),
            "{what}: {done}"
        );
        cold_count += 1;
        let (cold, _, folder) = sections_served(data, &format!("warm-computed-cold{cold_count}"));
        folders.push(folder);
        for path in paths {
            let now = get(&base, path);
            assert!(now["stale"].is_null(), "{what}: {now}");
            assert_eq!(now, get(&cold, path), "{what}: {path}");
        }
    };
    let mut data = ttl.clone();
    let change = |data: &mut String, from: &str, to: &str| {
        assert!(data.contains(from), "{from}");
        *data = data.replace(from, to);
    };
    // A track's speed (from slow to fast): only the track's own triple changes.
    update(
        "DELETE { ex:t4a ex:speed ?s } INSERT { ex:t4a ex:speed 300 } WHERE { ex:t4a ex:speed ?s }",
    );
    change(
        &mut data,
        &format!(
            "ex:t4a a ex:Track ; ex:isPartOf ex:s4 ; ex:speed {} .",
            100 + (4 * 37) % 120
        ),
        "ex:t4a a ex:Track ; ex:isPartOf ex:s4 ; ex:speed 300 .",
    );
    check(&data, "speed");
    // The class of a section's one fast track.
    update("DELETE DATA { ex:t2a a ex:Track } ; INSERT DATA { ex:t2a a ex:Other }");
    change(&mut data, "ex:t2a a ex:Track ;", "ex:t2a a ex:Other ;");
    check(&data, "class");
    // A section's tracks taken away, one of them through the section's own hasPart.
    update("DELETE WHERE { ex:t5a ex:isPartOf ex:s5 } ; DELETE WHERE { ex:s5 ex:hasPart ex:t5b }");
    change(
        &mut data,
        "ex:t5a a ex:Track ; ex:isPartOf ex:s5 ;",
        "ex:t5a a ex:Track ;",
    );
    change(&mut data, "ex:s5 ex:hasPart ex:t5b .", "");
    check(&data, "parts removed");
    // A new fast track on a section.
    update("INSERT DATA { ex:s7 ex:hasPart ex:t7c . ex:t7c a ex:RunningTrack ; ex:speed 250 }");
    data.push_str("ex:s7 ex:hasPart ex:t7c . ex:t7c a ex:RunningTrack ; ex:speed 250 .\n");
    check(&data, "part added");
}

/// A server on `ttl` with tunnels drawn from their own geometry or, for a few, from that of
/// the line they are part of, warmed or not.
fn tunnels_served(ttl: &str, name: &str, warmed: bool) -> (String, tripletrail_testdir::TestDir) {
    let dir = tripletrail_testdir::tempdir(name);
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:TunnelShape a sh:NodeShape ; sh:targetClass ex:Tunnel ; tts:key \"tunnel\" ;\n\
                    tts:geometry [ sh:order 0 ; sh:path [ sh:alternativePath (\n\
                      ( geo:hasGeometry geo:asWKT ) ( ex:isPartOf geo:hasGeometry geo:asWKT ) ) ] ] ;\n\
                    sh:property [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Tunnel.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    if warmed {
        let done = handle.warm_map("kg").unwrap();
        assert!(!done.contains("failed"), "{done}");
    }
    (base, dir)
}

/// The warm-up's facet index draws a tile from the features near it (#557): it skips layers
/// with none and names those it has, and the tiles are the same bytes as those drawn without
/// it, at every zoom, empty or not.
#[test]
fn tiles_drawn_from_the_facet_index_are_those_drawn_without_it() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        let (x, y) = (
            4.0 + f64::from(i % 8) * 0.01,
            50.8 + f64::from(i / 8) * 0.01,
        );
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n"
        ));
        if i % 4 == 0 {
            // A tunnel drawn from its line.
            ttl.push_str(&format!(
                "ex:t{i} a ex:Tunnel ; ex:kind ex:k{} ; ex:isPartOf ex:l{i} .\n\
                 ex:l{i} a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING({x} {y}, {} {})\"^^geo:wktLiteral ] .\n",
                i % 3,
                x + 0.004,
                y + 0.004
            ));
        } else if i % 4 == 1 {
            ttl.push_str(&format!(
                "ex:t{i} a ex:Tunnel ; ex:kind ex:k{} ; \
                 geo:hasGeometry [ geo:asWKT \"LINESTRING({x} {y}, {} {})\"^^geo:wktLiteral ] .\n",
                i % 3,
                x + 0.003,
                y
            ));
        }
    }
    let (warm, _warm_dir) = tunnels_served(&ttl, "warm-tiles-index", true);
    let (cold, _cold_dir) = tunnels_served(&ttl, "warm-tiles-cold", false);
    let tile = |base: &str, path: &str| -> Vec<u8> {
        let mut bytes = Vec::new();
        ureq::get(&format!("{base}/kg/tiles/{path}"))
            .call()
            .unwrap()
            .into_reader()
            .read_to_end(&mut bytes)
            .unwrap();
        bytes
    };
    use std::io::Read;
    let xy = |lon: f64, lat: f64, z: u32| -> (u32, u32) {
        let n = f64::from(1u32 << z);
        let x = ((lon + 180.0) / 360.0 * n) as u32;
        let lat = lat.to_radians();
        let y =
            ((1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n) as u32;
        (x, y)
    };
    let mut drawn = 0;
    for z in [8, 12, 14, 15, 16, 17] {
        let (cx, cy) = xy(4.03, 50.82, z);
        for dx in -2i32..=2 {
            for dy in -2i32..=2 {
                let (x, y) = (cx.wrapping_add_signed(dx), cy.wrapping_add_signed(dy));
                for layer in ["all", "tunnel"] {
                    let path = format!("{layer}/{z}/{x}/{y}.mvt");
                    let (a, b) = (tile(&warm, &path), tile(&cold, &path));
                    assert_eq!(a, b, "{path}");
                    drawn += usize::from(!a.is_empty() && layer == "tunnel");
                }
            }
        }
    }
    // Tunnels were drawn, not only empty tiles compared.
    assert!(drawn > 10, "{drawn}");
}

/// The tile `(z, x, y)` of Web Mercator that holds `(lon, lat)`.
fn tile_of(lon: f64, lat: f64, z: u32) -> (u32, u32, u32) {
    let n = f64::from(1u32 << z);
    let x = ((lon + 180.0) / 360.0 * n).floor() as u32;
    let r = lat.to_radians();
    let y =
        ((1.0 - (r.tan() + 1.0 / r.cos()).ln() / std::f64::consts::PI) / 2.0 * n).floor() as u32;
    (z, x, y)
}

#[test]
fn a_facet_index_the_warm_up_had_no_time_for_is_made_in_the_background() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; ex:kind ex:Hub ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; ex:kind ex:Halt ; geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    // A result cache, whose counts tell how many queries the engine was asked.
    engine.set_result_cache(16 << 20);
    let store = engine.clone();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    // Out of time before any facet index (#643): the log names it.
    let done = handle
        .warm_map_within("kg", std::time::Duration::ZERO)
        .unwrap();
    assert!(
        done.contains(
            "out of time for the facet index of Station, which is made in the background"
        ),
        "{done}"
    );
    let asked = || {
        let stats = store.result_cache_stats();
        stats.hits + stats.misses
    };
    // Each tile is a new one (none is cached): once the index is made, the tile is drawn from
    // it, with no query.
    let mut zooms = 4..=20;
    wait_for(|| {
        let (z, x, y) = tile_of(1.0, 1.0, zooms.next().expect("the index was never made"));
        let before = asked();
        let reply = ureq::get(&format!("{base}/kg/tiles/Station/{z}/{x}/{y}.mvt"))
            .call()
            .unwrap();
        let mut tile = Vec::new();
        std::io::Read::read_to_end(&mut reply.into_reader(), &mut tile).unwrap();
        assert!(!tile.is_empty(), "tile {z}/{x}/{y} holds s1");
        (asked() == before).then_some(())
    });
}
