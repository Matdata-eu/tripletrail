//! A map request ends when its client goes away, or after `--map-timeout` (#878), and a server
//! that stops frees its port at once. A slow map request used to run to its end with no client
//! left, holding a worker thread, and a server stopping kept its port while it waited for it.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

/// Every feature joins all the triples six times over: minutes, not seconds.
const SLOW_SHAPES: &str = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key "track" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:speed ; tts:key "slow" ; tts:facet tts:Facet-Values ;
      tts:select """$this ?p ?o . ?a ?b ?c . ?d ?e ?g . ?h ?i ?j . ?k ?l ?m . ?n ?q ?r .
        BIND(?o AS ?value)""" ] .
"#;

fn server(name: &str, map_timeout: Option<Duration>) -> (Server, tripletrail_testdir::TestDir) {
    let dir = tripletrail_testdir::tempdir(name);
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..10 {
        ttl.push_str(&format!(
            "ex:t{i} a ex:Track ; ex:speed {i} ; \
             geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            // No limit of each query: only the request's end stops the slow one.
            timeout: None,
            map_timeout,
            shutdown_grace: Duration::from_secs(30),
            ..Options::default()
        },
    )
    .unwrap();
    (server, dir)
}

fn put_shapes(base: &str) {
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(SLOW_SHAPES)
        .unwrap();
}

/// The requests of `kg` running now.
fn running(base: &str) -> u64 {
    let stats: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/stats/kg"))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    stats["datasets"]["/kg"]["running"].as_u64().unwrap()
}

fn wait_until(what: &str, within: Duration, mut done: impl FnMut() -> bool) -> Duration {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < within, "{what}: not within {within:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    started.elapsed()
}

/// A facets request sent by hand, to close its connection without reading the answer.
fn ask_facets(base: &str) -> TcpStream {
    let address = base.strip_prefix("http://").unwrap();
    let mut client = TcpStream::connect(address).unwrap();
    write!(
        client,
        "GET /kg/tiles/facets/track HTTP/1.1\r\nHost: {address}\r\n\r\n"
    )
    .unwrap();
    client
}

#[cfg(target_os = "linux")]
#[test]
fn a_map_request_stops_when_its_client_goes_away() {
    let (server, _dir) = server("map-stop-gone", None);
    let base = format!("http://{}", server.address());
    server.spawn();
    put_shapes(&base);
    let client = ask_facets(&base);
    wait_until("the request runs", Duration::from_secs(10), || {
        running(&base) == 1
    });
    // Still counting with its client there.
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(running(&base), 1);
    drop(client);
    let took = wait_until("the request ends", Duration::from_secs(5), || {
        running(&base) == 0
    });
    assert!(took < Duration::from_secs(3), "{took:?}");
    // The server answers as before.
    let status = ureq::get(&format!("{base}/kg/tiles/style.json"))
        .call()
        .unwrap()
        .status();
    assert_eq!(status, 200);
}

#[test]
fn a_map_request_ends_after_the_map_timeout() {
    let (server, _dir) = server("map-stop-timeout", Some(Duration::from_secs(1)));
    let base = format!("http://{}", server.address());
    server.spawn();
    put_shapes(&base);
    let started = Instant::now();
    let answer = ureq::get(&format!("{base}/kg/tiles/facets/track")).call();
    let took = started.elapsed();
    match answer {
        Err(ureq::Error::Status(503, r)) => {
            let text = r.into_string().unwrap();
            assert!(text.contains("--map-timeout"), "{text}");
        }
        Err(e) => panic!("{e}"),
        Ok(r) => panic!("{} {}", r.status(), r.into_string().unwrap()),
    }
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(running(&base), 0);
    // The slow facet is not remembered as failed: what was made as the request stopped is
    // not kept, and the next request counts it again (and stops again).
    let again = Instant::now();
    assert!(matches!(
        ureq::get(&format!("{base}/kg/tiles/facets/track")).call(),
        Err(ureq::Error::Status(503, _))
    ));
    assert!(again.elapsed() >= Duration::from_millis(900));
}

#[test]
fn a_server_that_stops_frees_its_port_at_once() {
    let (server, _dir) = server("map-stop-port", Some(Duration::from_secs(20)));
    let address = server.address();
    let base = format!("http://{address}");
    let handle = server.handle();
    let stopped = std::thread::spawn(move || server.run_until_stopped());
    put_shapes(&base);
    let _client = ask_facets(&base);
    wait_until("the request runs", Duration::from_secs(10), || {
        running(&base) == 1
    });
    handle.stop();
    // Another server can listen on the port while the request still runs.
    let took = wait_until("the port is free", Duration::from_secs(3), || {
        TcpListener::bind(address).is_ok()
    });
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(!stopped.is_finished());
}
