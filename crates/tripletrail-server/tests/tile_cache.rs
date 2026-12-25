//! How tile answers are kept and revalidated (#595): an `ETag` from the data, the caller and
//! the request, `304` to a matching `If-None-Match`, gzipped answers kept, and one request
//! making a tile that several ask for at once; the tile version the URLs name (#869).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

struct Answer {
    status: u16,
    tag: Option<String>,
    cache: Option<String>,
    encoding: Option<String>,
    /// `TripleTrail-Tile-Version` (#869).
    version: Option<String>,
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
        version: header("TripleTrail-Tile-Version"),
        body,
    }
}

/// A server on `ttl`, with its base URL.
fn served(ttl: &str) -> String {
    served_with(ttl, Options::default().tile_max_age)
}

/// A server on `ttl` with `--tile-max-age` `max_age`, with its base URL.
fn served_with(ttl: &str, max_age: u64) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 8,
            tile_max_age: max_age,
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

#[test]
fn the_tile_urls_name_the_data_they_show() {
    let base = served(&stations(300));
    let json = |a: &Answer| serde_json::from_slice::<serde_json::Value>(&a.body).unwrap();
    let style_answer = get(&format!("{base}/kg/tiles/style.json"), &[]);
    let style = json(&style_answer);
    let token = style["metadata"]["tripletrail:tileVersion"]
        .as_str()
        .unwrap_or_else(|| panic!("{style}"))
        .to_owned();
    assert!(
        token.len() == 16 && token.chars().all(|c| c.is_ascii_hexdigit()),
        "{token}"
    );
    // The style's tile URLs carry it, and so do its answer and the facets' and search's.
    assert_eq!(
        style["sources"]["tripletrail"]["tiles"][0],
        format!("{base}/kg/tiles/all/{{z}}/{{x}}/{{y}}.mvt?v={token}")
    );
    assert_eq!(style_answer.version.as_deref(), Some(token.as_str()));
    let facets = get(&format!("{base}/kg/tiles/facets/Station"), &[]);
    assert_eq!(facets.status, 200);
    assert_eq!(facets.version.as_deref(), Some(token.as_str()));
    let several = get(&format!("{base}/kg/tiles/facets?collection=Station"), &[]);
    assert_eq!(several.version.as_deref(), Some(token.as_str()));
    let search = get(&format!("{base}/kg/tiles/search?q=s1"), &[]);
    assert_eq!(search.status, 200);
    assert_eq!(search.version.as_deref(), Some(token.as_str()));
    // The version endpoint: the token and the data version to cite, never kept, the token
    // as its tag.
    let version = get(&format!("{base}/kg/tiles/version"), &[]);
    assert_eq!(version.status, 200);
    assert_eq!(version.cache.as_deref(), Some("no-cache"));
    assert_eq!(version.tag, Some(format!("\"{token}\"")));
    assert_eq!(version.version.as_deref(), Some(token.as_str()));
    let body = json(&version);
    assert_eq!(body["tileVersion"], token.as_str());
    assert_eq!(
        body["dataVersion"],
        style["metadata"]["tripletrail:dataVersion"]
    );
    let tag = version.tag.clone().unwrap();
    let unchanged = get(
        &format!("{base}/kg/tiles/version"),
        &[("If-None-Match", &tag)],
    );
    assert_eq!((unchanged.status, unchanged.body.len()), (304, 0));
    // `v` is no filter: a tile with it has the bytes of one without.
    let plain = get(
        &format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind"),
        &[],
    );
    let versioned = get(
        &format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind&v={token}"),
        &[],
    );
    assert_eq!(versioned.status, 200);
    assert!(!plain.body.is_empty());
    assert_eq!(versioned.body, plain.body);
    // A write gives a new token at once, also while the collections are made again.
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("PREFIX ex: <http://example.com/> INSERT DATA { ex:s0 ex:kind ex:k9 }")
        .unwrap();
    let after = get(
        &format!("{base}/kg/tiles/version"),
        &[("If-None-Match", &tag)],
    );
    assert_eq!(after.status, 200);
    let new = json(&after)["tileVersion"].as_str().unwrap().to_owned();
    assert_ne!(new, token);
    assert_eq!(after.version.as_deref(), Some(new.as_str()));
}

/// After a write a tile may be drawn from the data before it, until the map's indexes are
/// brought up to date. The version's answer says so (#2184), so that a page knows when to ask
/// its tiles once more: those asked once `tilesBehind` is false are of the data as it is.
#[test]
fn the_version_says_whether_tiles_are_behind_the_last_write() {
    let base = served(&stations(300));
    let version = || get(&format!("{base}/kg/tiles/version"), &[]);
    let json = |a: &Answer| serde_json::from_slice::<serde_json::Value>(&a.body).unwrap();
    let settled = || {
        for _ in 0..200 {
            let v = version();
            let body = json(&v);
            if body["tilesBehind"] == false {
                return (
                    v.tag.unwrap(),
                    body["tileVersion"].as_str().unwrap().to_owned(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the tiles stay behind");
    };
    settled();
    for i in 0..5 {
        ureq::post(&format!("{base}/kg/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(&format!(
                "PREFIX ex: <http://example.com/> DELETE {{ ex:s0 ex:kind ?k }} \
                 INSERT {{ ex:s0 ex:kind ex:new{i} }} WHERE {{ ex:s0 ex:kind ?k }}"
            ))
            .unwrap();
        // While it is behind, the tag is another one, so a check with it sees the end.
        let now = version();
        if json(&now)["tilesBehind"] == true {
            assert!(now.tag.unwrap().ends_with("-behind\""));
        }
        let (tag, token) = settled();
        assert_eq!(tag, format!("\"{token}\""));
        let tile = get(
            &format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind&v={token}"),
            &[],
        );
        let kind = format!("new{i}");
        assert!(
            tile.body.windows(kind.len()).any(|w| w == kind.as_bytes()),
            "the tile is not of write {i}"
        );
    }
}

#[test]
fn a_tile_asked_with_the_current_version_is_kept_for_the_max_age() {
    let base = served(&stations(300));
    let token = |base: &str| {
        let v = get(&format!("{base}/kg/tiles/version"), &[]);
        serde_json::from_slice::<serde_json::Value>(&v.body).unwrap()["tileVersion"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let v = token(&base);
    let url = format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind&v={v}");
    let first = get(&url, &[]);
    assert_eq!(first.status, 200);
    let kept = Some("public, max-age=3600, immutable");
    assert_eq!(first.cache.as_deref(), kept);
    // Its 304, and the gzipped answer the cache keeps, say the same.
    let tag = first.tag.clone().expect("an ETag");
    let again = get(&url, &[("If-None-Match", &tag)]);
    assert_eq!((again.status, again.cache.as_deref()), (304, kept));
    for _ in 0..2 {
        let zipped = get(&url, &[("Accept-Encoding", "gzip")]);
        assert_eq!(zipped.cache.as_deref(), kept);
    }
    // After a write, the old version's tiles are asked again each time, and so are the new
    // one's until the collections are made again for the new data; then they are kept.
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("PREFIX ex: <http://example.com/> INSERT DATA { ex:s0 ex:kind ex:k9 }")
        .unwrap();
    assert_eq!(get(&url, &[]).cache.as_deref(), Some("no-cache"));
    let new = token(&base);
    assert_ne!(new, v);
    let url = format!("{base}/kg/tiles/all/12/2093/1374.mvt?color.Station=kind&v={new}");
    let mut kept_after = false;
    for _ in 0..100 {
        let after = get(&url, &[]);
        assert_eq!(after.status, 200);
        match after.cache.as_deref() {
            Some("no-cache") => assert!(after.tag.is_none(), "a tag but not kept"),
            control => {
                assert_eq!(control, kept);
                kept_after = true;
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(kept_after, "never kept after the write");
    // With --tile-max-age 0, as before: every tile is asked again.
    let base = served_with(&stations(30), 0);
    let v = token(&base);
    let zero = get(&format!("{base}/kg/tiles/all/12/2093/1374.mvt?v={v}"), &[]);
    assert_eq!(zero.status, 200);
    assert!(zero.tag.is_some());
    assert_eq!(zero.cache.as_deref(), Some("no-cache"));
}
