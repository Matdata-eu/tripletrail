//! A map tile with a text filter (`q`, #771): drawn from the collection's facet index with the
//! features its search finds, and, when it is read with its query, held to the dataset's
//! `queryMemory` like a SPARQL query. A test file of its own: the memory limits are the
//! process's too.

use std::collections::BTreeSet;

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const TRACKS: usize = 4_000;
/// Every this many tracks, one labelled "Special".
const SPECIAL_EVERY: usize = 100;

/// The zoom 8 tile around Brussels and Namur, where every feature is, of the tracks, the sites
/// and both, drawn at that zoom although their collections are large.
const TRACK: &str = "all/8/131/86.mvt?collection=Track&allZoom=Track";
const SITE: &str = "all/8/131/86.mvt?collection=Site&allZoom=Site";
const BOTH: &str = "all/8/131/86.mvt?collection=Track&allZoom=Track&collection=Site&allZoom=Site";

/// [`TRACKS`] tracks over Belgium with a label each, one in [`SPECIAL_EVERY`] "Special", and
/// `sites` sites in Lambert 72 (a CRS the facet index does not draw), labelled "Site".
fn data(sites: usize) -> String {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    for i in 0..TRACKS {
        let x = 4.3 + (i % 100) as f64 * 0.012;
        let y = 49.9 + (i / 100) as f64 * 0.02;
        let label = if i % SPECIAL_EVERY == 0 {
            format!("Special track {i}")
        } else {
            format!("Track {i}")
        };
        ttl.push_str(&format!(
            "ex:t{i} a ex:Track ; rdfs:label \"{label}\" ; geo:hasGeometry [ geo:asWKT \
             \"LINESTRING({x} {y}, {} {})\"^^geo:wktLiteral ] .\n",
            x + 0.005,
            y + 0.005
        ));
    }
    for i in 0..sites {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Site ; rdfs:label \"Site {i}\" ; geo:hasGeometry [ geo:asWKT \
             \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT({} {})\"^^geo:wktLiteral ] .\n",
            150_000 + (i % 100) * 100,
            150_000 + (i / 100) * 100
        ));
    }
    ttl
}

/// The status and body of a GET.
fn get(url: &str) -> (u16, Vec<u8>) {
    match ureq::get(url).call() {
        Ok(r) => {
            let status = r.status();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            (status, body)
        }
        Err(ureq::Error::Status(status, r)) => (status, r.into_string().unwrap().into_bytes()),
        Err(e) => panic!("{url}: {e}"),
    }
}

/// The tracks a tile names by IRI (`http://example.com/t{n}`), each once.
fn tracks_in(tile: &[u8]) -> BTreeSet<usize> {
    let needle = b"http://example.com/t";
    let mut out = BTreeSet::new();
    for at in 0..tile.len().saturating_sub(needle.len()) {
        if &tile[at..at + needle.len()] == needle {
            let digits: String = tile[at + needle.len()..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .map(|&b| char::from(b))
                .collect();
            if let Ok(n) = digits.parse() {
                out.insert(n);
            }
        }
    }
    out
}

/// A dataset with a `queryMemory` of 64 KiB: a tile of a whole region with a text filter is drawn
/// from the facet index with the features its search finds, the same as the tile without the
/// filter has them; one whose layer has to be read with its query (no facet index draws it)
/// stops at the limit with 503, where the same tile of a dataset without one is drawn.
#[test]
fn a_text_filtered_tile_is_drawn_from_the_index_and_held_to_the_query_memory() {
    let dir = tripletrail_testdir::tempdir("text-tile-memory");
    let limits = dir.join("limits.json");
    std::fs::write(
        &limits,
        r#"{ "datasets": { "small": { "queryMemory": "64KiB" } } }"#,
    )
    .unwrap();
    let ttl = data(5_000);
    let engines = ["small", "big"].map(|name| {
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        (name.to_owned(), engine)
    });
    let server = Server::bind(
        "127.0.0.1:0",
        engines,
        Options {
            threads: 4,
            limits: Some(limits),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    server.spawn();
    for name in ["small", "big"] {
        let done = handle.warm_map(name).unwrap();
        assert!(!done.contains("failed"), "{name}: {done}");
    }

    // Every track in the tile without a filter; with "special", exactly the special ones,
    // from the index although the whole class's query would pass the limit.
    let (status, every) = get(&format!("{base}/small/tiles/{TRACK}"));
    assert_eq!(status, 200);
    assert_eq!(tracks_in(&every), (0..TRACKS).collect());
    for q in ["special", "SPECIAL%20tr", "special%20track"] {
        let (status, tile) = get(&format!("{base}/small/tiles/{TRACK}&q={q}"));
        assert_eq!(status, 200, "{q}: {}", String::from_utf8_lossy(&tile));
        let expected: BTreeSet<usize> = (0..TRACKS).step_by(SPECIAL_EVERY).collect();
        assert_eq!(tracks_in(&tile), expected, "{q}");
    }
    let (status, none) = get(&format!("{base}/small/tiles/{TRACK}&q=nowhere"));
    assert_eq!(status, 200);
    assert!(tracks_in(&none).is_empty());

    // The sites are read with their query: past 64 KiB, a 503, not more memory; the same
    // tile of the dataset without a limit is drawn. `site 12` searches `12*` first, the
    // rarer, and `site` only among what it found (#934), so the search fits.
    let site_tile = |dataset: &str, q: &str| get(&format!("{base}/{dataset}/tiles/{SITE}&q={q}"));
    let (status, body) = site_tile("small", "site%2012");
    let message = String::from_utf8_lossy(&body);
    assert_eq!(status, 503, "{message}");
    assert!(message.contains("memory"), "{message}");
    let (status, body) = site_tile("big", "site");
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    // The search of a text filter is held to it too (#934): a search that finds every site
    // is refused with 400, naming the word, before its matches are made; one that finds a
    // few is not.
    for tile in [SITE, BOTH] {
        let (status, body) = get(&format!("{base}/small/tiles/{tile}&q=site"));
        let message = String::from_utf8_lossy(&body);
        assert_eq!(status, 400, "{message}");
        assert!(
            message.contains(r#""site" match"#) && message.contains("query memory"),
            "{message}"
        );
    }
    let (status, _) = get(&format!("{base}/small/tiles/{TRACK}&q=special"));
    assert_eq!(status, 200);
}
