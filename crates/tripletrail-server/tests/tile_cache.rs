//! How tile answers are kept and revalidated (#595): an `ETag` from the data, the caller and
//! the request, `304` to a matching `If-None-Match`, gzipped answers kept, and one request
//! making a tile that several ask for at once.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

struct Answer {
    status: u16,
    tag: Option<String>,
    cache: Option<String>,
    encoding: Option<String>,
    body: Vec<u8>,
}

/// A GET of `url` with `headers` (and `Accept-Encoding: identity` unless they give one), over
/// a plain socket: ureq unpacks gzip and drops its header.
fn get(url: &str, headers: &[(&str, &str)]) -> Answer {
    use std::io::{Read, Write};
    let rest = url.strip_prefix("http://").unwrap();
    let (address, path) = rest.split_at(rest.find('/').unwrap());
    let mut socket = std::net::TcpStream::connect(address).unwrap();
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n");
    if !headers.iter().any(|(n, _)| *n == "Accept-Encoding") {
        request.push_str("Accept-Encoding: identity\r\n");
    }
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    socket.write_all(request.as_bytes()).unwrap();
    let mut answer = Vec::new();
    socket.read_to_end(&mut answer).unwrap();
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&answer[..end]).into_owned();
    let header = |name: &str| {
        head.lines().find_map(|l| {
            let (n, v) = l.split_once(':')?;
            n.eq_ignore_ascii_case(name).then(|| v.trim().to_owned())
        })
    };
    let mut body = answer[end + 4..].to_vec();
    if header("Transfer-Encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        let (mut joined, mut i) = (Vec::new(), 0);
        loop {
            let line = i + body[i..].windows(2).position(|w| w == b"\r\n").unwrap();
            let size =
                usize::from_str_radix(std::str::from_utf8(&body[i..line]).unwrap().trim(), 16)
                    .unwrap();
            if size == 0 {
                break;
            }
            joined.extend_from_slice(&body[line + 2..line + 2 + size]);
            i = line + 2 + size + 2;
        }
        body = joined;
    }
    Answer {
        status: head[9..12].parse().unwrap(),
        tag: header("ETag"),
        cache: header("Cache-Control"),
        encoding: header("Content-Encoding"),
        body,
    }
}

/// A server on `ttl`, with its base URL.
fn served(ttl: &str) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// Stations on a grid around Brussels, enough that a tile of them takes a while to draw.
fn stations(n: u32) -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..n {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:kind ex:k{} ; geo:hasGeometry [ geo:asWKT \"POINT({} {})\"^^geo:wktLiteral ] .\n",
            i % 4,
            4.0 + f64::from(i % 100) * 0.001,
            50.8 + f64::from(i / 100) * 0.001
        ));
    }
    ttl
}

fn tiles_made(base: &str) -> u64 {
    let stats: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/$/stats/kg"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    stats["datasets"]["/kg"]["mapTilesMade"]
        .as_u64()
        .unwrap_or_else(|| panic!("{stats}"))
}

#[test]
fn a_tile_has_a_tag_and_a_matching_one_gets_304_until_the_data_changes() {
    let base = served(&stations(300));
    let url = format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind");
    let first = get(&url, &[]);
    assert_eq!(first.status, 200);
    assert!(!first.body.is_empty());
    let tag = first.tag.clone().expect("an ETag");
    assert!(tag.starts_with("W/\""), "{tag}");
    assert_eq!(first.cache.as_deref(), Some("no-cache"));
    // Asked again with its tag: 304, no body, before any tile work.
    let made = tiles_made(&base);
    let again = get(&url, &[("If-None-Match", &tag)]);
    assert_eq!((again.status, again.body.len()), (304, 0));
    assert_eq!(again.tag.as_deref(), Some(tag.as_str()));
    assert_eq!(tiles_made(&base), made);
    // Another tile, layer or parameter has another tag; the order of parameters does not
    // matter.
    let other = get(&format!("{base}/kg/tiles/all/12/2093/1374.mvt"), &[]);
    assert_ne!(other.tag, first.tag);
    let swapped = get(
        &format!("{base}/kg/tiles/all/12/2093/1374.mvt?collection=Station&color.Station=kind"),
        &[],
    );
    let reordered = get(
        &format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind&collection=Station"),
        &[],
    );
    assert_eq!(swapped.tag, reordered.tag);
    assert_ne!(swapped.tag, first.tag);
    // Gzipped, the same tag, kept: the second gzipped answer draws nothing.
    assert!(first.encoding.is_none());
    let zipped = get(&url, &[("Accept-Encoding", "gzip")]);
    assert_eq!(zipped.encoding.as_deref(), Some("gzip"));
    assert!(zipped.body.len() < first.body.len());
    assert_eq!(zipped.tag.as_deref(), Some(tag.as_str()));
    let made = tiles_made(&base);
    let zipped_again = get(&url, &[("Accept-Encoding", "gzip")]);
    assert_eq!(zipped_again.body, zipped.body);
    assert_eq!(tiles_made(&base), made);
    // After a write, the old tag gets the tile again, with a new tag.
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("PREFIX ex: <http://example.com/> INSERT DATA { ex:s0 ex:kind ex:k9 }")
        .unwrap();
    // Until the collections are made again for the new data, the tile has no tag; then a new
    // one.
    let mut new = None;
    for _ in 0..100 {
        let after = get(&url, &[("If-None-Match", &tag)]);
        assert_eq!(after.status, 200);
        assert!(!after.body.is_empty());
        assert_ne!(after.tag.as_deref(), Some(tag.as_str()));
        if after.tag.is_some() {
            new = after.tag;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(new.is_some(), "no tag after the write");
}

#[test]
fn several_requests_for_one_new_tile_draw_it_once() {
    let base = served(&stations(20_000));
    let url = format!("{base}/kg/tiles/Station/12/2093/1374.mvt?color=kind");
    let before = tiles_made(&base);
    let start = std::sync::Barrier::new(6);
    let bodies: Vec<Vec<u8>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    get(&url, &[]).body
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(bodies.iter().all(|b| *b == bodies[0] && !b.is_empty()));
    // One layer, drawn once.
    assert_eq!(tiles_made(&base) - before, 1);
}
