//! OGC API – Features over a dataset (#138).

use serde_json::{Value, json};
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Mode, Options, Server};

fn start(engine: Engine) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn get(url: &str) -> (u16, String, Value) {
    match ureq::get(url).call() {
        Ok(r) => {
            let kind = r.content_type().to_owned();
            (
                r.status(),
                kind,
                serde_json::from_str(&r.into_string().unwrap()).unwrap(),
            )
        }
        Err(ureq::Error::Status(code, r)) => {
            (code, String::new(), Value::String(r.into_string().unwrap()))
        }
        Err(e) => panic!("{e}"),
    }
}

/// The collection at `url` once its extent is made (in the background), or after 5 s.
fn with_extent(url: &str) -> Value {
    let mut collection = Value::Null;
    for _ in 0..500 {
        collection = get(url).2;
        if !collection["extent"].is_null() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    collection
}

fn href(links: &Value, rel: &str) -> Option<String> {
    links
        .as_array()?
        .iter()
        .find(|l| l["rel"] == rel)
        .map(|l| l["href"].as_str().unwrap().to_owned())
}

/// The first look after a write shows what it changed (#2280): a class that is new, and not one
/// whose last feature is gone.
#[test]
fn a_class_shows_right_after_the_write_that_makes_it() {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n"
                .as_bytes(),
        )
        .unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc/collections");
    let style = format!("{base}/kg/tiles/style.json");
    let ids = || -> Vec<String> {
        get(&ogc).2["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let update = |text: &str| {
        let r = ureq::post(&format!("{base}/kg/update"))
            .set("Content-Type", "application/sparql-update")
            .send_string(&format!(
                "PREFIX ex: <http://example.com/> \
                 PREFIX geo: <http://www.opengis.net/ont/geosparql#> {text}"
            ));
        assert_eq!(r.unwrap().status(), 200);
    };
    let add = |class: &str| {
        update(&format!(
            "INSERT DATA {{ ex:{class}1 a ex:{class} ; geo:hasGeometry ex:{class}g . \
             ex:{class}g geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral }}"
        ));
    };
    assert_eq!(ids(), ["Station"]);
    assert!(get(&style).2.to_string().contains("Station"));
    // Each kind of request as the first one after a write.
    add("Bridge");
    assert_eq!(ids(), ["Bridge", "Station"]);
    add("Tunnel");
    assert_eq!(get(&format!("{ogc}/Tunnel")).0, 200);
    add("Signal");
    let items = get(&format!("{ogc}/Signal/items"));
    assert_eq!((items.0, &items.2["numberMatched"]), (200, &1.into()));
    add("Switch");
    assert!(get(&style).2.to_string().contains("Switch"));
    update("DELETE WHERE { ex:Bridge1 ?p ?o . ex:Bridgeg ?q ?w }");
    assert_eq!(ids(), ["Signal", "Station", "Switch", "Tunnel"]);
    update("DELETE WHERE { ex:Switch1 ?p ?o . ex:Switchg ?q ?w }");
    assert!(!get(&style).2.to_string().contains("Switch"));
}

#[test]
fn features_from_the_shapes() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..25 {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:name \"S{i}\" ; ex:tracks {} ; ex:open {} ; ex:limit {} ; ex:operator ex:o1 ;\n\
             geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n",
            i % 3,
            i % 2 == 0,
            i % 2
        ));
    }
    // Every other station has a second geometry.
    for i in (0..25).step_by(2) {
        ttl.push_str(&format!(
            "ex:s{i} geo:hasGeometry [ geo:asWKT \"POINT({i} 3.25)\"^^geo:wktLiteral ] .\n"
        ));
    }
    ttl.push_str("ex:o1 a ex:Operator ; ex:name \"O1\" .\n");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc");

    let (status, kind, landing) = get(&ogc);
    assert_eq!(status, 200);
    assert_eq!(kind, "application/json");
    assert_eq!(
        href(&landing["links"], "data").unwrap(),
        format!("{ogc}/collections")
    );
    let (_, _, conformance) = get(&format!("{ogc}/conformance"));
    assert!(
        conformance["conformsTo"]
            .to_string()
            .contains("conf/geojson")
    );
    let (status, kind, api) = get(&format!("{ogc}/api"));
    assert_eq!(status, 200);
    assert!(
        kind.starts_with("application/vnd.oai.openapi+json"),
        "{kind}"
    );
    assert!(
        api["paths"]["/collections/Station/items"].is_object(),
        "{api}"
    );
    // What Spectral's OpenAPI rules ask: a contact, a description, and every operation tagged
    // with a declared tag and described.
    assert!(api["info"]["contact"].is_object() && api["info"]["description"].is_string());
    let declared: Vec<&str> = api["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for (path, item) in api["paths"].as_object().unwrap() {
        for op in item.as_object().unwrap().values() {
            let tag = op["tags"][0].as_str().unwrap_or_else(|| panic!("{path}"));
            assert!(declared.contains(&tag), "{path}: {tag}");
            assert!(!op["description"].as_str().unwrap().is_empty(), "{path}");
        }
    }
    assert_eq!(
        api["paths"]["/collections/Station/items"]["get"]["tags"],
        json!(["Station"])
    );

    // Stations have a geometry; operators do not, so they are no collection.
    let (_, _, collections) = get(&format!("{ogc}/collections"));
    let ids: Vec<&str> = collections["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Station"], "{collections}");
    let (status, _, station) = get(&format!("{ogc}/collections/Station"));
    assert_eq!(status, 200);
    assert_eq!(station["itemType"], "feature");
    assert_eq!(get(&format!("{ogc}/collections/Operator")).0, 404);

    // Pages of ten features, then the rest: a feature with two geometries is one feature.
    let (status, kind, page) = get(&format!("{ogc}/collections/Station/items"));
    assert_eq!(status, 200);
    assert_eq!(kind, "application/geo+json");
    assert_eq!(page["type"], "FeatureCollection");
    assert_eq!(page["numberReturned"], 10);
    // All 25 match (#317): counted once, then kept until the next write.
    assert_eq!(page["numberMatched"], 25, "{page}");
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items")).2["numberMatched"],
        25
    );
    let mut seen = 0;
    let mut next = Some(format!("{ogc}/collections/Station/items?limit=7"));
    let mut ids = std::collections::HashSet::new();
    while let Some(url) = next {
        let (_, _, page) = get(&url);
        assert_eq!(
            page["numberReturned"],
            if seen < 21 { 7 } else { 4 },
            "{page}"
        );
        assert_eq!(page["numberMatched"], 25, "{page}");
        for f in page["features"].as_array().unwrap() {
            assert!(ids.insert(f["id"].as_str().unwrap().to_owned()));
            seen += 1;
        }
        next = href(&page["links"], "next");
    }
    assert_eq!(seen, 25);

    // A box around x = 2..4.
    let (_, _, boxed) = get(&format!(
        "{ogc}/collections/Station/items?bbox=1.5,0,4.5,2&limit=100"
    ));
    let mut names: Vec<&str> = boxed["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["properties"]["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["S2", "S3", "S4"], "{boxed}");
    // A filtered page is counted too: whole, the last page tells the number itself.
    assert_eq!(boxed["numberMatched"], 3, "{boxed}");
    let first = get(&format!(
        "{ogc}/collections/Station/items?bbox=1.5,0,4.5,2&limit=1"
    ))
    .2;
    assert_eq!(first["numberMatched"], 3, "{first}");
    let past = get(&format!(
        "{ogc}/collections/Station/items?bbox=1.5,0,4.5,2&offset=10"
    ))
    .2;
    assert_eq!(past["numberMatched"], 3, "{past}");
    let s2 = boxed["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["properties"]["name"] == "S2")
        .unwrap();
    // One of its two geometries: the most detailed, here the one with more digits.
    assert_eq!(s2["geometry"]["type"], "Point", "{s2}");
    assert_eq!(s2["geometry"]["coordinates"][1], 3.25);
    // Both, though only one is in the box, when asked for.
    let (_, _, all) = get(&format!(
        "{ogc}/collections/Station/items?bbox=1.5,0,2.5,2&geometries=all"
    ));
    let s2 = &all["features"][0];
    assert_eq!(s2["geometry"]["type"], "GeometryCollection", "{s2}");
    assert_eq!(s2["geometry"]["geometries"].as_array().unwrap().len(), 2);
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?geometries=some")).0,
        400
    );
    let s3 = boxed["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["properties"]["name"] == "S3")
        .unwrap();
    assert_eq!(s3["geometry"]["type"], "Point");
    assert_eq!(s3["geometry"]["coordinates"][0], 3.0);
    assert_eq!(s2["properties"]["tracks"], 2);
    assert_eq!(s2["properties"]["open"], true);
    assert_eq!(s2["properties"]["operator"], "http://example.com/o1");

    // One feature, by its percent-encoded IRI.
    let one = href(&s2["links"], "self").unwrap();
    assert!(
        one.ends_with("/items/http%3A%2F%2Fexample.com%2Fs2"),
        "{one}"
    );
    let (status, _, feature) = get(&one);
    assert_eq!(status, 200);
    // The OGC test suite leaves the IRI's slashes unencoded.
    let (status, _, same) = get(&one.replace("%2Fs2", "/s2"));
    assert_eq!(status, 200, "{same}");
    assert_eq!(same["id"], feature["id"]);
    assert_eq!(feature["id"], "http://example.com/s2");
    assert_eq!(feature["properties"]["name"], "S2");
    assert_eq!(
        get(&format!(
            "{ogc}/collections/Station/items/http%3A%2F%2Fexample.com%2Fo1"
        ))
        .0,
        404
    );

    // Other CRSs (Part 2): EPSG:4326 is latitude first, a box may be in Web Mercator.
    let epsg = |code: u32| format!("http%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FEPSG%2F0%2F{code}");
    let r = ureq::get(&format!(
        "{ogc}/collections/Station/items?bbox=2.5,0.5,3.5,1.5&crs={}",
        epsg(4326)
    ))
    .call()
    .unwrap();
    assert_eq!(
        r.header("Content-Crs"),
        Some("<http://www.opengis.net/def/crs/EPSG/0/4326>")
    );
    let latlon: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    assert_eq!(
        latlon["features"][0]["geometry"]["coordinates"],
        json!([1, 3])
    );
    // x 2.5..3.5 and y 0.5..1.5 degrees, in metres.
    let (_, _, mercator) = get(&format!(
        "{ogc}/collections/Station/items?bbox=278298,55660,389618,166998&bbox-crs={}&crs={}",
        epsg(3857),
        epsg(3857)
    ));
    let features = mercator["features"].as_array().unwrap();
    assert_eq!(features.len(), 1, "{mercator}");
    let x = features[0]["geometry"]["coordinates"][0].as_f64().unwrap();
    assert!((x - 333_958.47).abs() < 0.1, "{x}");
    let (_, _, station) = get(&format!("{ogc}/collections/Station"));
    assert_eq!(station["crs"].as_array().unwrap().len(), 3);
    // The extent: the box around every geometry, no time without tts:time.
    let station = with_extent(&format!("{ogc}/collections/Station"));
    assert_eq!(
        station["extent"]["spatial"]["bbox"],
        json!([[0.0, 1.0, 24.0, 3.25]]),
        "{station}"
    );
    assert!(station["extent"]["temporal"].is_null(), "{station}");
    let page = ureq::get(&format!("{ogc}/collections/Station?f=html"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(
        page.contains("<dt>Extent</dt><dd>0.0, 1.0, 24.0, 3.25</dd>"),
        "{page}"
    );
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?crs=EPSG:4326")).0,
        400
    );
    assert!(
        conformance["conformsTo"]
            .to_string()
            .contains("ogcapi-features-2/1.0/conf/crs")
    );

    // Property filters on the facets: tracks has a few values, name does not.
    let (status, _, two) = get(&format!(
        "{ogc}/collections/Station/items?tracks=2&limit=100"
    ));
    assert_eq!(status, 200, "{two}");
    let mut names: Vec<&str> = two["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["properties"]["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["S11", "S14", "S17", "S2", "S20", "S23", "S5", "S8"],
        "{two}"
    );
    let (_, _, both) = get(&format!(
        "{ogc}/collections/Station/items?tracks=2&open=true&limit=100"
    ));
    assert_eq!(both["numberReturned"], 4, "{both}");
    // Names are a text facet, so they filter too (the whole value, as property filters do).
    let (_, _, s2) = get(&format!("{ogc}/collections/Station/items?name=S2"));
    assert_eq!(s2["numberReturned"], 1, "{s2}");
    assert!(
        api["paths"]["/collections/Station/items"]["get"]["parameters"]
            .to_string()
            .contains("\"tracks\"")
    );
    // Query parameters as OGC API – Features defines them: one comma-separated value.
    for p in api["paths"]["/collections/Station/items"]["get"]["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["in"] == "query")
    {
        assert_eq!(
            (&p["style"], &p["explode"]),
            (&"form".into(), &false.into()),
            "{p}"
        );
    }
    // A facet whose key is a parameter of the items (`limit`) stays a parameter only.
    let (_, _, ten) = get(&format!("{ogc}/collections/Station/items?limit=10"));
    assert_eq!(ten["numberReturned"], 10, "{ten}");
    assert_eq!(
        api["paths"]["/collections/Station/items"]["get"]["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "limit")
            .count(),
        1
    );

    // Unknown parameters and bad values are refused.
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?colour=red")).0,
        400
    );
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?bbox=1,2,3")).0,
        400
    );
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?limit=0")).0,
        400
    );
    assert_eq!(
        get(&format!("{ogc}/collections/Station/items?f=xml")).0,
        406
    );
    assert_eq!(get(&format!("{ogc}/nope")).0, 404);

    // The definition lists every parameter the items and one feature take, and their 400
    // (#367): what the 400 of an unknown parameter says it takes.
    for (path, url) in [
        (
            "/collections/Station/items",
            format!("{ogc}/collections/Station/items?colour=red"),
        ),
        (
            "/collections/Station/items/{featureId}",
            format!("{ogc}/collections/Station/items/http%3A%2F%2Fexample.com%2Fs2?colour=red"),
        ),
    ] {
        let (status, _, refused) = get(&url);
        assert_eq!(status, 400, "{refused}");
        // A problem (#659): its detail says what is wrong.
        let problem: Value = serde_json::from_str(refused.as_str().unwrap()).unwrap();
        let refused = problem["detail"].as_str().unwrap();
        let mut taken: Vec<&str> = refused
            .split("takes ")
            .nth(1)
            .unwrap_or_else(|| panic!("{refused}"))
            .trim()
            .split(", ")
            .collect();
        taken.sort_unstable();
        let operation = &api["paths"][path]["get"];
        let mut documented: Vec<&str> = operation["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["in"] == "query")
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        documented.sort_unstable();
        assert_eq!(documented, taken, "{path}");
        assert!(operation["responses"]["400"].is_object(), "{path}");
    }
    let items = &api["paths"]["/collections/Station/items"]["get"]["parameters"];
    let properties = items
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "properties")
        .unwrap();
    let keys = properties["schema"]["items"]["enum"].to_string();
    assert!(
        keys.contains("\"*\"") && keys.contains("\"tracks\""),
        "{properties}"
    );
}

/// `GET url` with `accept`: status, content type, body.
fn page(url: &str, accept: &str) -> (u16, String, String) {
    match ureq::get(url).set("Accept", accept).call() {
        Ok(r) => {
            let kind = r.content_type().to_owned();
            (r.status(), kind, r.into_string().unwrap())
        }
        Err(ureq::Error::Status(code, r)) => (code, String::new(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn html_pages_for_browsers() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:s1 a ex:Station ; ex:name \"Ås <1>\" ; geo:hasGeometry [ geo:asWKT \"POINT(10 60)\"^^geo:wktLiteral ] .\n\
         ex:s2 a ex:Station ; ex:name \"S2\" ; geo:hasGeometry [ geo:asWKT \"POINT(11 61)\"^^geo:wktLiteral ] .\n\
         ex:t1 a ex:Track ; ex:name \"T1\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(10 60, 11 61)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc");
    let browser = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

    // A browser gets HTML, a client asking for JSON (or nothing) gets JSON.
    let (status, kind, landing) = page(&ogc, browser);
    assert_eq!(status, 200, "{landing}");
    assert!(kind.starts_with("text/html"), "{kind}");
    assert!(
        landing.contains(&format!("href=\"{ogc}/collections\"")),
        "{landing}"
    );
    assert!(landing.contains("?f=json"), "{landing}");
    let (_, kind, _) = page(&ogc, "application/json");
    assert_eq!(kind, "application/json");
    assert_eq!(get(&ogc).1, "application/json");
    // `f` wins over `Accept`, and the links of an `f=html` page keep it.
    let (_, kind, collections) = page(&format!("{ogc}/collections?f=html"), "*/*");
    assert!(kind.starts_with("text/html"));
    assert!(collections.contains("Station") && collections.contains("Track"));
    assert!(
        collections.contains(&format!("href=\"{ogc}/collections/Station/items?f=html\"")),
        "{collections}"
    );
    let (_, kind, _) = page(&format!("{ogc}/collections?f=json"), browser);
    assert_eq!(kind, "application/json");

    // The JSON documents link their HTML form.
    let (_, _, items) = get(&format!("{ogc}/collections/Station/items"));
    assert!(
        href(&items["links"], "alternate")
            .unwrap()
            .ends_with("items?f=html")
    );
    // Typed `text/html` without parameters, as clients match it.
    assert!(
        items["links"]
            .to_string()
            .contains("\"type\":\"text/html\"")
    );
    let (_, _, conformance) = get(&format!("{ogc}/conformance"));
    assert!(conformance["conformsTo"].to_string().contains("conf/html"));

    // Items: a sketch of the geometries, a table of the properties, text escaped.
    let (status, _, items) = page(&format!("{ogc}/collections/Station/items"), browser);
    assert_eq!(status, 200, "{items}");
    assert!(items.contains("<svg"), "{items}");
    assert_eq!(items.matches("<circle").count(), 2, "{items}");
    assert!(items.contains("Ås &lt;1&gt;"), "{items}");
    assert!(!items.contains("<1>"), "{items}");
    let (_, _, tracks) = page(&format!("{ogc}/collections/Track/items"), browser);
    assert!(tracks.contains("<polyline"), "{tracks}");
    // Which features of how many, and the way back after the first page (#371).
    assert!(items.contains("Features 1–2 of 2."), "{items}");
    let (_, _, second) = page(
        &format!("{ogc}/collections/Station/items?limit=1&offset=1"),
        browser,
    );
    assert!(second.contains("Feature 2 of 2."), "{second}");
    assert!(second.contains(">Previous page</a>"), "{second}");
    assert!(!second.contains(">Next page</a>"), "{second}");

    // A feature, and the other resources.
    let one = format!(
        "{ogc}/collections/Station/items/{}",
        "http%3A%2F%2Fexample.com%2Fs2"
    );
    let (status, kind, feature) = page(&one, browser);
    assert_eq!(status, 200, "{feature}");
    assert!(kind.starts_with("text/html"));
    assert!(
        feature.contains("<circle") && feature.contains("S2"),
        "{feature}"
    );
    for path in ["conformance", "api", "collections/Station"] {
        let (status, kind, body) = page(&format!("{ogc}/{path}"), browser);
        assert_eq!(status, 200, "{path}: {body}");
        assert!(kind.starts_with("text/html"), "{path}");
    }
    // Errors stay plain text, and say they depend on `Accept` too.
    let missing = ureq::get(&format!("{ogc}/collections/Nope"))
        .set("Accept", browser)
        .call();
    match missing {
        Err(ureq::Error::Status(404, r)) => assert_eq!(r.header("Vary"), Some("Accept")),
        other => panic!("expected a 404, got {other:?}"),
    }
    // A polygon's hole stays empty, however its rings are wound.
    assert!(items.contains("fill-rule:evenodd"));
}

fn tile(url: &str) -> (u16, Vec<u8>) {
    match ureq::get(url).call() {
        Ok(r) => {
            assert_eq!(r.content_type(), "application/vnd.mapbox-vector-tile");
            let status = r.status();
            let mut body = Vec::new();
            std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
            (status, body)
        }
        Err(ureq::Error::Status(code, _)) => (code, Vec::new()),
        Err(e) => panic!("{e}"),
    }
}

fn holds(tile: &[u8], text: &str) -> bool {
    tile.windows(text.len()).any(|w| w == text.as_bytes())
}

fn varint(b: &[u8], i: &mut usize) -> u64 {
    let (mut out, mut shift) = (0, 0);
    loop {
        let byte = b[*i];
        *i += 1;
        out |= u64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte < 0x80 {
            return out;
        }
    }
}

/// The fields of a protocol buffer message: (field, varint value or bytes).
fn fields(b: &[u8]) -> Vec<(u64, u64, &[u8])> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let key = varint(b, &mut i);
        match key & 7 {
            0 => out.push((key >> 3, varint(b, &mut i), &b[..0])),
            2 => {
                let n = usize::try_from(varint(b, &mut i)).unwrap();
                out.push((key >> 3, 0, &b[i..i + n]));
                i += n;
            }
            other => panic!("wire type {other}"),
        }
    }
    out
}

/// Whether a tile has feature `iri`: by its IRI, or, for one smaller than a pixel from zoom 8
/// to 12 (#597) or in a generalised low-zoom layer (#261), by its number.
fn shows(tile: &[u8], iri: &str) -> bool {
    if holds(tile, iri) {
        return true;
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in iri.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let number = hash & 0xff_ffff_ffff;
    fields(tile)
        .iter()
        .filter(|f| f.0 == 3)
        .any(|(_, _, layer)| {
            fields(layer)
                .iter()
                .filter(|f| f.0 == 2)
                .any(|(_, _, feature)| fields(feature).iter().any(|x| x.0 == 1 && x.1 == number))
        })
}

#[test]
fn a_tile_has_the_same_bytes_whatever_order_the_data_came_in() {
    let station = |i: u32| {
        format!(
            "ex:s{i} a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT({} 50.85)\"^^geo:wktLiteral ] .\n",
            4.0 + f64::from(i) / 100.0
        )
    };
    let prefixes = "@prefix ex: <http://example.com/> .\n\
                    @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n";
    let tile_of = |ids: Vec<u32>| {
        let ttl: String = std::iter::once(prefixes.to_owned())
            .chain(ids.into_iter().map(station))
            .collect();
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        let base = start(engine);
        tile(&format!("{base}/kg/tiles/Station/3/4/2.mvt"))
    };
    let (status, forward) = tile_of((0..60).collect());
    assert_eq!(status, 200);
    assert!(holds(&forward, "http://example.com/s59"));
    let (_, backward) = tile_of((0..60).rev().collect());
    assert_eq!(forward, backward);
}

#[test]
fn a_tile_of_a_large_class_and_a_small_one_holds_both() {
    // Over 100,000 instances, a tile reads the window first; under, the class first (#558).
    // Both collections share a geometry path, so one query reads them.
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    // A track in Brussels, one in Chile, and 99,999 more without a geometry.
    ttl += "ex:t0 a ex:Track ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n\
            ex:t1 a ex:Track ; geo:hasGeometry [ geo:asWKT \"POINT(-70.9 -30.5)\"^^geo:wktLiteral ] .\n\
            ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n";
    for i in 2..100_001 {
        ttl += &format!("ex:t{i} a ex:Track .\n");
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    // Brussels at z10 (tile 524/343): the track and the station there, not the other tracks.
    // (Generated shapes draw a class this large from a higher zoom only.)
    let both = "collection=Track&collection=Station&allZoom=Track";
    let (status, brussels) = tile(&format!("{base}/kg/tiles/all/10/524/343.mvt?{both}"));
    assert_eq!(status, 200);
    assert!(shows(&brussels, "http://example.com/t0") && shows(&brussels, "http://example.com/s1"));
    assert!(!shows(&brussels, "http://example.com/t1"));
    let (_, chile) = tile(&format!("{base}/kg/tiles/all/10/310/603.mvt?{both}"));
    assert!(shows(&chile, "http://example.com/t1") && !shows(&chile, "http://example.com/t0"));
}

#[test]
fn a_tile_shows_the_first_instance_a_write_adds_to_a_class() {
    // A class with no instance is left out of a tile's query (#558); the first instance an
    // HTTP write adds shows up on the next tile.
    let dir = tripletrail_testdir::tempdir("ogc-first-instance");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    // Depots share the stations' geometry path, so one query reads both.
    shapes("POST", "/customise").call().unwrap();
    shapes("PUT", "/files/depots.ttl")
        .send_string(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             <urn:my:depots> a sh:NodeShape ; sh:targetClass <http://example.com/Depot> ;\n\
               tts:key \"depots\" ; sh:name \"Depots\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n",
        )
        .unwrap();
    let world = format!("{base}/kg/tiles/all/0/0/0.mvt");
    let before = tile(&world).1;
    assert!(holds(&before, "http://example.com/s1"));
    assert!(!holds(&before, "http://example.com/d1"));
    // The first depot, in the same place, written over HTTP into a named graph.
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { GRAPH ex:g { ex:d1 a ex:Depot ; geo:hasGeometry [ \
             geo:asWKT \"POINT(4.36 50.86)\"^^geo:wktLiteral ] } }",
        )
        .unwrap();
    // The world tile again, and a tile not asked before (not from the tile cache).
    for url in [world.clone(), format!("{base}/kg/tiles/all/10/524/343.mvt")] {
        let mut shown = false;
        for _ in 0..500 {
            let (status, body) = tile(&url);
            assert_eq!(status, 200);
            if shows(&body, "http://example.com/d1") {
                assert!(shows(&body, "http://example.com/s1"));
                shown = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(shown, "{url}");
    }
}

#[test]
fn vector_tiles_from_the_shapes() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n\
               ex:z1 a ex:Zone ; ex:area [ geo:asWKT \"POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))\"^^geo:wktLiteral ] .\n\
               ex:o1 a ex:Operator .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let tiles = format!("{base}/kg/tiles");

    // The whole world: a layer per collection, each feature with its IRI.
    let (status, world) = tile(&format!("{tiles}/all/0/0/0.mvt"));
    assert_eq!(status, 200);
    assert!(holds(&world, "Station") && holds(&world, "Line"));
    assert!(holds(&world, "http://example.com/s1"));
    assert!(holds(&world, "http://example.com/l1"));
    // A collection with another geometry path, read by its own query.
    assert!(holds(&world, "Zone") && holds(&world, "http://example.com/z1"));
    // One layer; Brussels at z10 is tile 524/343.
    let (_, station) = tile(&format!("{tiles}/Station/10/524/343.mvt"));
    assert!(shows(&station, "http://example.com/s1"));
    assert!(!holds(&station, "Line"));
    // Elsewhere, an empty tile.
    let (status, empty) = tile(&format!("{tiles}/all/10/0/0.mvt"));
    assert_eq!((status, empty.len()), (200, 0));
    // A write shows in the tiles, cached or not, once the map's facet index is brought up to
    // date: until then a tile is drawn from the index before the write (#870).
    assert_eq!(
        tile(&format!("{tiles}/Station/0/0/0.mvt")).1,
        tile(&format!("{tiles}/Station/0/0/0.mvt")).1
    );
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { ex:s2 a ex:Station ; geo:hasGeometry ex:g2 . \
             ex:g2 geo:asWKT \"POINT(-70 -30)\"^^geo:wktLiteral }",
        )
        .unwrap();
    let mut shown = false;
    for _ in 0..500 {
        if holds(
            &tile(&format!("{tiles}/Station/0/0/0.mvt")).1,
            "http://example.com/s2",
        ) {
            shown = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(shown);

    assert_eq!(tile(&format!("{tiles}/Operator/0/0/0.mvt")).0, 404);
    assert_eq!(tile(&format!("{tiles}/all/1/2/0.mvt")).0, 404);
    assert_eq!(tile(&format!("{tiles}/all/a/0/0.mvt")).0, 400);
    assert_eq!(tile(&format!("{tiles}/all/0/0")).0, 404);
}

#[test]
fn a_style_draws_each_collection_over_the_tiles() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.36 50.86)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n\
               ex:o1 a ex:Operator .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let (status, kind, style) = get(&format!("{base}/kg/tiles/style.json"));
    assert_eq!((status, kind.as_str()), (200, "application/json"));
    assert_eq!(style["version"], 8);
    // The tile URL names the data it shows (#869).
    let token = style["metadata"]["tripletrail:tileVersion"]
        .as_str()
        .unwrap();
    assert_eq!(
        style["sources"]["tripletrail"]["tiles"][0],
        format!("{base}/kg/tiles/all/{{z}}/{{x}}/{{y}}.mvt?v={token}")
    );
    // Fetched up to zoom 16, enlarged past it (#595).
    assert_eq!(style["sources"]["tripletrail"]["maxzoom"], 16);
    // No base map unless the server names one: a plain background.
    assert!(style["sources"]["basemap"].is_null());
    assert_eq!(style["metadata"]["tripletrail:basemaps"], json!([]));
    assert_eq!(style["layers"][0]["type"], "background");
    // A collection per class with a geometry, for the legend, in its generated colour.
    let legend = style["metadata"]["tripletrail:collections"]
        .as_array()
        .unwrap();
    let ids: Vec<&str> = legend.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["Line", "Station"]);
    let station = &legend[1];
    assert_eq!(station["class"], "http://example.com/Station");
    assert_eq!(station["instances"], 2);
    assert_eq!(station["minZoom"], 0);
    let colour = station["color"].as_str().unwrap();
    assert!(colour.starts_with('#') && colour.len() == 7, "{colour}");
    // Three layers each, areas under lines under points, in the collection's colour; within
    // each, the collection with more features below.
    let layers: Vec<&Value> = style["layers"].as_array().unwrap().iter().skip(1).collect();
    let ids: Vec<&str> = layers.iter().map(|l| l["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "Station-fill",
            "Line-fill",
            "Station-line",
            "Line-line",
            "Station-point",
            "Line-point"
        ]
    );
    let point = layers[4];
    assert_eq!(point["source-layer"], "Station");
    assert_eq!(point["paint"]["circle-color"], colour);
    // A server with a base map puts it under the layers.
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 2,
            map_tiles: Some("https://tile.example.org/{z}/{x}/{y}.png".to_owned()),
            map_attribution: Some("© Example".to_owned()),
            map_basemaps: vec![tripletrail_server::Basemap {
                title: "Aerial".to_owned(),
                tiles: "https://aerial.example.org/{z}/{y}/{x}.jpg".to_owned(),
                attribution: "© Aerial".to_owned(),
                maxzoom: 17,
            }],
            ..Options::default()
        },
    )
    .unwrap();
    let other = format!("http://{}", server.address());
    server.spawn();
    let style = get(&format!("{other}/kg/tiles/style.json")).2;
    assert_eq!(style["layers"][0]["id"], "basemap");
    assert_eq!(style["sources"]["basemap"]["attribution"], "© Example");
    // The base maps the Map page switches between: the server's own, then the others.
    let basemaps = &style["metadata"]["tripletrail:basemaps"];
    assert_eq!(basemaps[0]["key"], "map");
    assert_eq!(basemaps[0]["title"], "Base map");
    assert_eq!(basemaps[1]["key"], "basemap-1");
    assert_eq!(basemaps[1]["title"], "Aerial");
    assert_eq!(
        basemaps[1]["tiles"],
        "https://aerial.example.org/{z}/{y}/{x}.jpg"
    );
    assert_eq!(basemaps[1]["attribution"], "© Aerial");
    // The last zoom of each one's tiles, for the page to enlarge them beyond it (#52).
    assert_eq!(basemaps[0]["maxzoom"], 19);
    assert_eq!(basemaps[1]["maxzoom"], 17);
}

/// The features without a geometry are left out of the facets by name when they can be
/// (#946), and by testing every feature's geometry when one is a blank node: both count the
/// same.
#[test]
fn facets_leave_out_features_without_a_geometry_either_way() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..4 {
        let status = if i < 3 { "open" } else { "closed" };
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:status ex:{status} ;\n\
             \x20 geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ] .\n"
        ));
    }
    // Without a geometry, and a station in two graphs: left out once.
    ttl.push_str("ex:s8 a ex:Station ; ex:status ex:closed .\n");
    ttl.push_str("ex:g { ex:s8 a ex:Station }\n");
    let counts = |ttl: &str| {
        let engine = Engine::new_tripletrail();
        // The default graph is the union, as Fuseki's unionDefaultGraph: ex:s8, typed in two
        // graphs, is one feature.
        engine.set_union_default_graph(true);
        engine.load(RdfFormat::TriG, ttl.as_bytes()).unwrap();
        let base = start(engine);
        let out = get(&format!("{base}/kg/tiles/facets/Station")).2;
        let status: Vec<(String, u64)> = out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "status")
            .unwrap()["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["value"].as_str().unwrap().to_owned(),
                    v["count"].as_u64().unwrap(),
                )
            })
            .collect();
        (out["features"].as_u64().unwrap(), status)
    };
    let expected = (
        4,
        vec![
            ("http://example.com/open".to_owned(), 3),
            ("http://example.com/closed".to_owned(), 1),
        ],
    );
    assert_eq!(counts(&ttl), expected, "named");
    ttl.push_str("[] a ex:Station ; ex:status ex:closed .\n");
    assert_eq!(counts(&ttl), expected, "tested");
}

/// The facets count the features without a geometry apart (#445), under the same filters and
/// a graph filter, both when those features are few enough to name and when they are tested;
/// a filter on the geometry leaves them out, and the answer says so with null.
#[test]
fn facets_count_the_features_without_a_geometry() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    // Posts 0-3 located, in ex:a; 4-8 unlocated, 4-6 in ex:a and 7-8 in ex:b; even ones open.
    for i in 0..9 {
        let status = if i % 2 == 0 { "open" } else { "closed" };
        let graph = if i < 7 { "a" } else { "b" };
        let geometry = if i < 4 {
            format!(" ; geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ]")
        } else {
            String::new()
        };
        ttl.push_str(&format!(
            "ex:{graph} {{ ex:p{i} a ex:Post ; ex:status ex:{status}{geometry} . }}\n"
        ));
    }
    // A second collection, every one located.
    ttl.push_str(
        "ex:a { ex:s0 a ex:Station ; ex:status ex:open ;\n\
         \x20 geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral ] . }\n",
    );
    let run = |ttl: &str, how: &str, extra: u64| {
        let engine = Engine::new_tripletrail();
        engine.set_union_default_graph(true);
        engine.load(RdfFormat::TriG, ttl.as_bytes()).unwrap();
        let base = start(engine);
        let facets = |query: &str| get(&format!("{base}/kg/tiles/facets/Post{query}")).2;
        let counts = |out: &Value| (out["features"].clone(), out["unlocated"].clone());
        let open = "status=http%3A%2F%2Fexample.com%2Fopen";
        let b = "graph=http%3A%2F%2Fexample.com%2Fb";
        assert_eq!(counts(&facets("")), (json!(4), json!(5 + extra)), "{how}");
        // Open: p0, p2 located; p4, p6, p8 not.
        assert_eq!(
            counts(&facets(&format!("?{open}"))),
            (json!(2), json!(3 + extra)),
            "{how}"
        );
        assert_eq!(
            counts(&facets(&format!("?{b}"))),
            (json!(0), json!(2 + extra)),
            "{how}"
        );
        assert_eq!(
            counts(&facets(&format!("?{b}&{open}"))),
            (json!(0), json!(1 + extra)),
            "{how}"
        );
        // A box keeps only located features: the unlocated are not counted, and null says so.
        assert_eq!(
            counts(&facets("?bbox=4,50,5,51")),
            (json!(4), Value::Null),
            "{how}"
        );
        let both = get(&format!(
            "{base}/kg/tiles/facets?collection=Post&collection=Station&{open}"
        ))
        .2;
        assert_eq!(both["unlocated"], json!(3 + extra), "{how}: {both}");
        assert_eq!(both["collections"][1]["unlocated"], json!(0), "{how}");
        let boxed = get(&format!(
            "{base}/kg/tiles/facets?collection=Post&collection=Station&bbox=4,50,5,51"
        ))
        .2;
        assert_eq!(boxed["unlocated"], Value::Null, "{how}");
    };
    run(&ttl, "named", 0);
    // An open post in ex:b as a blank node: the features are tested rather than named.
    ttl.push_str("ex:b { [] a ex:Post ; ex:status ex:open . }\n");
    run(&ttl, "tested", 1);
}

#[test]
fn facets_count_and_filter_the_map() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:open rdfs:label \"Open\" .\n",
    );
    // Stations 0-3 open, 4-5 closed; even ones electrified.
    for i in 0..6 {
        let status = if i < 4 { "open" } else { "closed" };
        let power = if i % 2 == 0 { "ac" } else { "none" };
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:status ex:{status} ; ex:power ex:{power} ; ex:length {} ;\n\
             \x20 ex:name \"{} {i}\" ;\n\
             \x20 geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ] .\n",
            i * 10,
            if i < 3 { "North" } else { "South" }
        ));
    }
    // A station without a geometry: not on the map, so not counted.
    ttl.push_str("ex:s9 a ex:Station ; ex:status ex:closed ; ex:name \"South 9\" .\n");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let facets = |query: &str| get(&format!("{base}/kg/tiles/facets/Station{query}")).2;
    let counts = |out: &Value, key: &str| -> Vec<(String, u64)> {
        out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .unwrap_or_else(|| panic!("{key} in {out}"))["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["label"]
                        .as_str()
                        .unwrap_or(v["value"].as_str().unwrap())
                        .to_owned(),
                    v["count"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    let all = facets("");
    assert_eq!(all["features"], 6);
    assert_eq!(
        counts(&all, "status"),
        [
            ("Open".to_owned(), 4),
            ("http://example.com/closed".to_owned(), 2)
        ]
    );
    // A filter counts the other facets under it, and its own under the others only.
    let open = facets("?status=http%3A%2F%2Fexample.com%2Fopen");
    assert_eq!(open["features"], 4);
    assert_eq!(counts(&open, "status").len(), 2);
    assert_eq!(
        counts(&open, "power"),
        [
            ("http://example.com/ac".to_owned(), 2),
            ("http://example.com/none".to_owned(), 2)
        ]
    );
    let both =
        facets("?status=http%3A%2F%2Fexample.com%2Fclosed&power=http%3A%2F%2Fexample.com%2Fac");
    assert_eq!(both["features"], 1);
    // Tiles keep the features the filters keep: on the collection's own tile by key, on
    // `all` by `{collection}.{key}`.
    let (_, closed) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?Station.status=http%3A%2F%2Fexample.com%2Fclosed"
    ));
    assert!(holds(&closed, "http://example.com/s4") && holds(&closed, "http://example.com/s5"));
    assert!(!holds(&closed, "http://example.com/s0"));
    let (_, open) = tile(&format!(
        "{base}/kg/tiles/Station/0/0/0.mvt?status=http%3A%2F%2Fexample.com%2Fopen"
    ));
    assert!(holds(&open, "http://example.com/s0") && !holds(&open, "http://example.com/s4"));
    // The unfiltered tile, cached before or after, keeps them all.
    let (_, every) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt"));
    assert!(holds(&every, "http://example.com/s0") && holds(&every, "http://example.com/s4"));
    assert!(!holds(&every, "http://example.com/open"));
    // A bare key on `all` filters each collection with the facet, as `/tiles/features` does
    // (#733), and its tile is kept apart from the unfiltered one cached above.
    let (_, bare) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?status=http%3A%2F%2Fexample.com%2Fclosed"
    ));
    assert!(holds(&bare, "http://example.com/s4") && !holds(&bare, "http://example.com/s0"));
    let (_, every) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt"));
    assert!(holds(&every, "http://example.com/s0"));
    // Coloured by a values facet, each feature carries its value as `value`; on `all` with
    // `color.{collection}`, on the collection's own tile with `color`.
    let (_, coloured) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?color.Station=status"
    ));
    assert!(
        holds(&coloured, "http://example.com/open")
            && holds(&coloured, "http://example.com/closed")
    );
    let (_, own) = tile(&format!("{base}/kg/tiles/Station/0/0/0.mvt?color=power"));
    assert!(holds(&own, "http://example.com/ac") && !holds(&own, "http://example.com/open"));
    // By a key that is no facet, it is left out, as a filter on such a key is.
    let (status, plain) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?color.Station=nope"));
    assert_eq!((status, plain), (200, every.clone()));
    // By a range facet, each feature carries its highest number.
    let (_, ranged) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?color.Station=length"
    ));
    assert!(holds(&ranged, "50") && !holds(&every, "50"));
    // A text facet: searched, not counted; `.text` keeps the features whose value contains
    // it, whatever its case.
    let name = all["facets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "name")
        .unwrap_or_else(|| panic!("name in {all}"))
        .clone();
    assert_eq!(
        name,
        json!({ "key": "name", "title": "name", "text": true })
    );
    assert_eq!(facets("?name.text=SOUTH")["features"], 3);
    assert_eq!(facets("?name.text=th%201")["features"], 1);
    let (_, north) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?Station.name.text=north"
    ));
    assert!(holds(&north, "http://example.com/s2") && !holds(&north, "http://example.com/s3"));
    // Nor is a text facet a colour.
    let (_, plain) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?color.Station=name"));
    assert_eq!(plain, every);
    // The facets' features as a query, each with its geometry, for the query page.
    let closed = facets("?status=http%3A%2F%2Fexample.com%2Fclosed");
    assert_eq!(closed["features"], 2);
    let query = closed["query"].as_str().unwrap();
    let r = ureq::get(&format!("{base}/kg/sparql"))
        .query("query", query)
        .set("Accept", "application/sparql-results+json")
        .call()
        .unwrap();
    let results: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    let rows = results["results"]["bindings"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{query}");
    assert!(rows.iter().all(|b| {
        b["geometry"]["value"]
            .as_str()
            .unwrap()
            .starts_with("POINT")
    }));
    assert_eq!(get(&format!("{base}/kg/tiles/facets/Nope")).0, 404);
    // A range facet: its span, and bounds that filter.
    let length = |out: &Value| {
        out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "length")
            .unwrap_or_else(|| panic!("length in {out}"))
            .clone()
    };
    let span = length(&all);
    assert_eq!(
        (
            span["range"].clone(),
            span["min"].clone(),
            span["max"].clone()
        ),
        (json!(true), json!(0.0), json!(50.0))
    );
    let long = facets("?length.min=20");
    assert_eq!(long["features"], 4);
    // The span of the range itself is under the other filters only.
    assert_eq!(length(&long)["min"], json!(0.0));
    assert_eq!(facets("?length.min=20&length.max=30")["features"], 2);
    let (_, short) = tile(&format!(
        "{base}/kg/tiles/all/0/0/0.mvt?Station.length.max=10"
    ));
    assert!(holds(&short, "http://example.com/s1") && !holds(&short, "http://example.com/s2"));
    assert_eq!(
        get(&format!("{base}/kg/tiles/facets/Station?length.min=x")).0,
        400
    );
}

#[test]
fn the_all_tiles_take_some_collections_and_some_at_every_zoom() {
    let dir = tripletrail_testdir::tempdir("ogc-all-tiles");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n\
               ex:z1 a ex:Zone ; ex:area [ geo:asWKT \"POLYGON((4 50, 5 50, 5 51, 4 51, 4 50))\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let all = |query: &str| tile(&format!("{base}/kg/tiles/all/0/0/0.mvt{query}"));
    let whole = all("");
    assert_eq!(whole.0, 200);
    let has = |t: &[u8], iri: &str| holds(t, &format!("http://example.com/{iri}"));
    assert!(has(&whole.1, "s1") && has(&whole.1, "l1") && has(&whole.1, "z1"));

    // Only the collections asked for, in the map's order whatever the order asked in, and
    // each layer as `all` has it.
    let (status, two) = all("?collection=Zone&collection=Station");
    assert_eq!(status, 200);
    assert!(has(&two, "s1") && has(&two, "z1") && !has(&two, "l1"));
    assert_eq!(
        two,
        all("?collection=Station&collection=Zone&collection=Station").1
    );
    let station = tile(&format!("{base}/kg/tiles/Station/0/0/0.mvt")).1;
    assert_eq!(all("?collection=Station").1, station);
    // The tile without them is still the whole one, after the cached layers.
    assert_eq!(all(""), whole);

    // A name that is no collection is a 400 that names it.
    let refused =
        |query: &str| match ureq::get(&format!("{base}/kg/tiles/all/0/0/0.mvt{query}")).call() {
            Err(ureq::Error::Status(400, r)) => r.into_string().unwrap(),
            other => panic!("expected a 400 for {query}, got {other:?}"),
        };
    assert!(refused("?collection=Nope").contains("Nope"));
    assert!(refused("?allZoom=Nope").contains("Nope"));
    assert!(refused("?collection=Line&allZoom=Station").contains("Station"));

    // Stations from zoom 5 on: left out below, unless allZoom names them.
    let shapes = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    shapes("POST", "/customise").call().unwrap();
    let file = shapes("GET", "/files/Station.ttl")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    let edited = file.replacen("tts:color", "tts:minZoom 5 ;\n    tts:color", 1);
    shapes("PUT", "/files/Station.ttl")
        .send_string(&edited)
        .unwrap();
    let low = all("").1;
    assert!(!has(&low, "s1") && has(&low, "l1"));
    let every = all("?allZoom=Station").1;
    assert!(has(&every, "s1") && has(&every, "l1"));
    assert_eq!(all("?collection=Station&allZoom=Station").1, station);
    assert_eq!(all("?collection=Station").1, Vec::<u8>::new());
    // One request's allZoom is not another's: the tile without it leaves them out again.
    assert_eq!(all("").1, low);
}

#[test]
fn tiles_follow_the_shapes() {
    let dir = tripletrail_testdir::tempdir("ogc-shapes");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; ex:speed 120 ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    let world = format!("{base}/kg/tiles/Station/0/0/0.mvt");
    assert!(holds(&tile(&world).1, "http://example.com/s1"));
    // The dataset's own shapes put the stations from zoom 5 on: the cached tile goes.
    shapes("POST", "/customise").call().unwrap();
    let station = shapes("GET", "/files/Station.ttl")
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    assert!(station.contains("tts:color"), "{station}");
    let points = |style: &Value| -> Vec<String> {
        style["layers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["type"] == "circle")
            .map(|l| l["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    assert_eq!(points(&style), ["Line-point", "Station-point"]);
    let edited = station.replacen(
        "tts:color",
        "tts:minZoom 5 ;\n    tts:drawOrder -1 ;\n    tts:color",
        1,
    );
    shapes("PUT", "/files/Station.ttl")
        .send_string(&edited)
        .unwrap();
    assert_eq!(tile(&world), (200, Vec::new()));
    // Its tts:drawOrder puts the stations below the lines.
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    assert_eq!(points(&style), ["Station-point", "Line-point"]);
    assert!(holds(
        &tile(&format!("{base}/kg/tiles/Station/5/16/10.mvt")).1,
        "http://example.com/s1"
    ));
    // A shape of another IRI for the lines replaces their generated shape, with its count;
    // the legend follows sh:order, and lists last a shape for a class not in the data. A
    // plain constraint shape for the stations keeps their generated shape.
    let own = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
               @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
               @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               <urn:my:lines> a sh:NodeShape ; sh:targetClass <http://example.com/Line> ;\n\
                 tts:key \"lines\" ; sh:name \"Lines\" ; sh:order 1 ;\n\
                 tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
                 sh:property [ sh:path <http://example.com/speed> ; tts:facet tts:Facet-Range ;\n\
                   <http://qudt.org/schema/qudt/hasUnit> <http://qudt.org/vocab/unit/KiloM-PER-HR> ;\n\
                   tts:colorClasses ( [ tts:upTo 100 ; rdfs:label \"slow\" ] [ rdfs:label \"fast\" ] ) ] .\n\
               <urn:my:stationrule> a sh:NodeShape ; sh:targetClass <http://example.com/Station> ;\n\
                 sh:property [ sh:path <http://example.com/len> ; sh:minCount 1 ] .\n\
               <urn:my:depots> a sh:NodeShape ; sh:targetClass <http://example.com/Depot> ;\n\
                 tts:key \"depots\" ; sh:name \"Depots\" ; sh:order 0 ;\n\
                 tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n";
    shapes("DELETE", "/files/Line.ttl").call().unwrap();
    shapes("PUT", "/files/mine.ttl").send_string(own).unwrap();
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    let legend: Vec<(String, Value)> = style["metadata"]["tripletrail:collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["id"].as_str().unwrap().to_owned(), c["instances"].clone()))
        .collect();
    assert_eq!(
        legend,
        [
            ("lines".to_owned(), Value::from(1)),
            ("Station".to_owned(), Value::from(1)),
            ("depots".to_owned(), Value::Null),
        ]
    );
    // A range facet's unit and colour classes.
    let speed = get(&format!("{base}/kg/tiles/facets/lines")).2["facets"][0].clone();
    assert_eq!(speed["unit"], "km/h", "{speed}");
    // The same unit in the queryables, as Part 5's `x-ogc-unit` (#1262).
    let queryables = get(&format!("{base}/kg/ogc/collections/lines/queryables")).2;
    assert_eq!(
        queryables["properties"]["speed"]["x-ogc-unit"], "km/h",
        "{queryables}"
    );
    assert_eq!(
        speed["classes"],
        json!([{ "upTo": 100.0, "label": "slow", "count": 0 }, { "upTo": null, "label": "fast", "count": 1 }])
    );
}

/// `tts:validity` in the shapes (#302): `datetime` keeps the features `tt:validAt` and
/// `tt:validDuring` give, with RINF-shaped validities (OWL-Time intervals written as dates or
/// stamps, open ends, two versions on one resource).
#[test]
fn datetime_agrees_with_valid_at() {
    let dir = tripletrail_testdir::tempdir("ogc-validity");
    let ttl = r#"@prefix ex: <http://example.com/> .
@prefix era: <http://data.europa.eu/949/> .
@prefix time: <http://www.w3.org/2006/time#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:sol1 a era:SectionOfLine ; geo:hasGeometry [ geo:asWKT "LINESTRING(1 1,2 2)"^^geo:wktLiteral ] ;
  era:validity [ time:hasBeginning [ time:inXSDDate "2020-01-01"^^xsd:date ] ;
                 time:hasEnd [ time:inXSDDate "2026-11-25"^^xsd:date ] ] .
ex:sol2 a era:SectionOfLine ; geo:hasGeometry [ geo:asWKT "LINESTRING(2 2,3 3)"^^geo:wktLiteral ] ;
  era:validity [ time:hasBeginning [ time:inXSDDateTimeStamp "2026-11-26T00:00:00Z"^^xsd:dateTimeStamp ] ] .
ex:sol3 a era:SectionOfLine ; geo:hasGeometry [ geo:asWKT "LINESTRING(3 3,4 4)"^^geo:wktLiteral ] ;
  era:validity [ time:hasBeginning [ time:inXSDDate "2019-01-01"^^xsd:date ] ;
                 time:hasEnd [ time:inXSDDate "2019-12-31"^^xsd:date ] ] ,
               [ time:hasBeginning [ time:inXSDDate "2026-06-01"^^xsd:date ] ;
                 time:hasEnd [ time:inXSDDate "2026-12-31"^^xsd:date ] ] .
ex:sol4 a era:SectionOfLine ; geo:hasGeometry [ geo:asWKT "LINESTRING(4 4,5 5)"^^geo:wktLiteral ] .
"#;
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let ogc_ids = |datetime: &str| -> Vec<String> {
        let url = format!(
            "{base}/kg/ogc/collections/SectionOfLine/items?datetime={}",
            encode(datetime)
        );
        let (status, _, page) = get(&url);
        assert_eq!(status, 200, "{datetime}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().replace("http://example.com/", ""))
            .collect();
        ids.sort();
        ids
    };
    let sparql_ids = |pattern: &str| -> Vec<String> {
        let query = format!(
            "PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> \
             SELECT ?s WHERE {{ ?s a <http://data.europa.eu/949/SectionOfLine> ; {pattern} }}"
        );
        let r = ureq::get(&format!("{base}/kg/sparql"))
            .query("query", &query)
            .set("Accept", "application/sparql-results+json")
            .call()
            .unwrap();
        let results: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
        let mut ids: Vec<String> = results["results"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| {
                b["s"]["value"]
                    .as_str()
                    .unwrap()
                    .replace("http://example.com/", "")
            })
            .collect();
        ids.sort();
        ids
    };
    // Without a declaration, datetime is ignored.
    assert_eq!(ogc_ids("2026-11-26"), ["sol1", "sol2", "sol3", "sol4"]);
    let shapes = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    shapes("POST", "/customise").call().unwrap();
    shapes("PUT", "/files/validity.ttl")
        .send_string(
            "@prefix era: <http://data.europa.eu/949/> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:example:validity> a sh:NodeShape ; sh:targetClass era:SectionOfLine ;\n\
               tts:validity [ sh:path era:validity ] .\n",
        )
        .unwrap();
    for (datetime, pattern, expected) in [
        (
            "2026-11-26",
            r#"tt:validAt "2026-11-26"^^xsd:date"#,
            vec!["sol2", "sol3"],
        ),
        (
            "2026-11-25",
            r#"tt:validAt "2026-11-25"^^xsd:date"#,
            vec!["sol1", "sol3"],
        ),
        (
            "2026-11-25T23:00:00Z",
            r#"tt:validAt "2026-11-25T23:00:00Z"^^xsd:dateTime"#,
            vec!["sol1", "sol3"],
        ),
        (
            "../2019-06-30",
            r#"tt:validDuring "../2019-06-30"^^tt:period"#,
            vec!["sol3"],
        ),
        (
            "2027-01-01/..",
            r#"tt:validDuring "2027-01-01/.."^^tt:period"#,
            vec!["sol2"],
        ),
    ] {
        assert_eq!(sparql_ids(pattern), expected, "{pattern}");
        // The items keep the feature without a validity too, as Part 1 asks (#1932).
        let items = [&expected[..], &["sol4"]].concat();
        assert_eq!(ogc_ids(datetime), items, "{datetime}");
    }
    // The map's facets (and tiles) read the validity in a FILTER EXISTS that names the class
    // again, so only its declaration is read, for the row at hand.
    let (status, _, facets) = get(&format!(
        "{base}/kg/tiles/facets/SectionOfLine?datetime=2026-11-26"
    ));
    assert_eq!(status, 200, "{facets}");
    assert_eq!(facets["features"], 2, "{facets}");
    let query = facets["query"].as_str().unwrap();
    assert!(
        query.contains(
            "FILTER EXISTS { ?f a <http://data.europa.eu/949/SectionOfLine> . \
             ?f <http://w3id.org/tripletrail/fn#validDuring> \"2026-11-26\"^^<http://www.w3.org/2001/XMLSchema#date> . }"
        ),
        "{query}"
    );
}

/// An own shape that says one thing about a property takes nothing else from it (#2013): with an
/// `sh:order` of any value it stays in the items, their types and the map's filters.
#[test]
fn an_own_shape_joins_the_generated_one_of_its_path() {
    let dir = tripletrail_testdir::tempdir("ogc-own-order");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Section ; ex:kmFrom 1.5 ; ex:lanes 2 ; geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Section ; ex:kmFrom 2.5 ; ex:lanes 4 ; geo:hasGeometry [ geo:asWKT \"POINT(5 50)\"^^geo:wktLiteral ] .\n";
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
    server.spawn();
    let facets = || {
        let (status, _, page) = get(&format!("{base}/kg/tiles/facets/Section"));
        assert_eq!(status, 200, "{page}");
        page["facets"].as_array().unwrap().clone()
    };
    let generated = facets();
    let (_, _, queryables) = get(&format!("{base}/kg/ogc/collections/Section/queryables"));
    let kind = queryables["properties"]["kmFrom"]["type"].clone();
    assert_eq!(kind, "number", "{queryables}");
    for (own, title) in [
        ("sh:order -1", None),
        ("sh:order 1", None),
        ("sh:order 99", None),
        ("sh:order 1 ; sh:name \"Start\"", Some("Start")),
    ] {
        ureq::put(&format!("{base}/$/datasets/kg/shapes/files/own.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(&format!(
                "@prefix ex: <http://example.com/> .\n\
                 @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                 <urn:s> a sh:NodeShape ; sh:targetClass ex:Section ;\n\
                   sh:property [ sh:path ex:kmFrom ; {own} ] .\n"
            ))
            .unwrap();
        let now = facets();
        assert_eq!(now.len(), generated.len(), "{own}: {now:?}");
        let of = |list: &[serde_json::Value]| {
            let at = list.iter().position(|f| f["key"] == "kmFrom").unwrap();
            (at, list[at].clone())
        };
        let ((at, mut facet), (_, mut before)) = (of(&now), of(&generated));
        // The own order is the one that counts.
        match own {
            "sh:order -1" => assert_eq!(at, 0, "{now:?}"),
            "sh:order 99" => assert_eq!(at, 1, "{now:?}"),
            _ => {}
        }
        if let Some(title) = title {
            assert_eq!(facet["title"], title, "{facet}");
            facet["title"] = before["title"].clone();
        }
        facet.as_object_mut().unwrap().remove("names");
        before.as_object_mut().unwrap().remove("names");
        assert_eq!(facet, before, "{own}");
        let (_, _, page) = get(&format!("{base}/kg/ogc/collections/Section/items"));
        assert_eq!(
            page["features"][0]["properties"]["kmFrom"], 1.5,
            "{own}: {page}"
        );
        let (_, _, queryables) = get(&format!("{base}/kg/ogc/collections/Section/queryables"));
        assert_eq!(queryables["properties"]["kmFrom"]["type"], kind, "{own}");
    }
}

#[test]
fn datetime_reads_marks_on_generated_shapes() {
    // tts:time marks on the generated property shapes, by IRI, without customising the
    // shapes: the declared set holds only the marks (as server.md shows them).
    let dir = tripletrail_testdir::tempdir("ogc-generated-marks");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:w1 a ex:Work ; ex:from \"2026-01-01\"^^xsd:date ; ex:to \"2026-03-31\"^^xsd:date ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:w2 a ex:Work ; ex:from \"2026-06-01\"^^xsd:date ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/time.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(
            "@prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             <urn:tripletrail:shape:http%3A%2F%2Fexample.com%2FWork:http%3A%2F%2Fexample.com%2Ffrom> tts:time tts:Time-Start .\n\
             <urn:tripletrail:shape:http%3A%2F%2Fexample.com%2FWork:http%3A%2F%2Fexample.com%2Fto> tts:time tts:Time-End .\n",
        )
        .unwrap();
    for (datetime, expected) in [("2026-02-01", vec!["w1"]), ("2027-01-01", vec!["w2"])] {
        let (status, _, page) = get(&format!(
            "{base}/kg/ogc/collections/Work/items?datetime={datetime}"
        ));
        assert_eq!(status, 200, "{page}");
        let ids: Vec<&str> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
            })
            .collect();
        assert_eq!(ids, expected, "{datetime}");
    }
}

/// With 24 classes on the map, no two layers have one colour (#2255).
#[test]
fn layers_of_many_classes_have_their_own_colours() {
    let mut ttl = "@prefix ex: <http://example.com/> .\n\
                   @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n"
        .to_owned();
    for i in 0..24 {
        ttl += &format!(
            "ex:f{i} a ex:Class{i} ; geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
        );
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options::default(),
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    let colours: std::collections::HashSet<&str> = style["metadata"]["tripletrail:collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["color"].as_str().unwrap())
        .collect();
    assert_eq!(colours.len(), 24, "{style}");
}

/// A feature with an end and no start leaves the beginning of the temporal extent open, and the
/// extent says where the times that are known lie (#2257). The marks count on a shape without
/// a geometry too.
#[test]
fn the_time_extent_is_open_where_a_feature_is() {
    let dir = tripletrail_testdir::tempdir("ogc-time-open");
    let mut ttl = "@prefix ex: <http://example.com/> .\n\
                   @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
                   @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n"
        .to_owned();
    let point = "geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ]";
    for (class, times) in [
        (
            "Closure",
            "ex:from \"2026-12-24T22:00:00+01:00\"^^xsd:dateTime ; ex:to \"2026-12-25T05:00:00+01:00\"^^xsd:dateTime ;",
        ),
        ("Closure", "ex:from \"2026-12-26\"^^xsd:date ;"),
        ("Closure", "ex:to \"2026-12-20\"^^xsd:date ;"),
        ("Closure", ""),
        (
            "Until",
            "ex:from \"2026-12-22\"^^xsd:date ; ex:to \"2026-12-23\"^^xsd:date ;",
        ),
        ("Until", "ex:to \"2026-12-20\"^^xsd:date ;"),
        (
            "Closed",
            "ex:from \"2026-12-22\"^^xsd:date ; ex:to \"2026-12-23\"^^xsd:date ;",
        ),
    ] {
        ttl += &format!("[] a ex:{class} ; {times} {point} .\n");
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
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let mut shapes = "@prefix ex: <http://example.com/> .\n\
                      @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                      @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n"
        .to_owned();
    for class in ["Closure", "Until", "Closed"] {
        shapes += &format!(
            "ex:{class}Times a sh:NodeShape ; sh:targetClass ex:{class} ;\n\
             sh:property [ sh:path ex:from ; tts:time tts:Time-Start ] ,\n\
             [ sh:path ex:to ; tts:time tts:Time-End ] .\n"
        );
    }
    let put = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    put("POST", "/customise").call().unwrap();
    put("PUT", "/files/time.ttl").send_string(&shapes).unwrap();

    let temporal = |class: &str| {
        with_extent(&format!("{base}/kg/ogc/collections/{class}"))["extent"]["temporal"].clone()
    };
    let closure = temporal("Closure");
    assert_eq!(closure["interval"], json!([[null, null]]), "{closure}");
    assert_eq!(
        closure["tripletrail:known"],
        json!(["2026-12-20T00:00:00Z", "2026-12-26T00:00:00Z"])
    );
    assert_eq!(
        temporal("Until")["interval"],
        json!([[null, "2026-12-23T00:00:00Z"]])
    );
    let closed = temporal("Closed");
    assert_eq!(
        closed["interval"],
        json!([["2026-12-22T00:00:00Z", "2026-12-23T00:00:00Z"]])
    );
    assert_eq!(closed.get("tripletrail:known"), None);
}

#[test]
fn datetime_filters_on_the_time_shapes() {
    let dir = tripletrail_testdir::tempdir("ogc-time");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:w1 a ex:Work ; ex:from \"2026-01-01\"^^xsd:date ; ex:to \"2026-03-31\"^^xsd:date ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:w2 a ex:Work ; ex:from \"2026-06-01\"^^xsd:date ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n\
               ex:w3 a ex:Work ; geo:hasGeometry [ geo:asWKT \"POINT(3 3)\"^^geo:wktLiteral ] .\n\
               ex:e1 a ex:Event ; ex:at \"2026-02-01T10:00:00Z\"^^xsd:dateTime ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:e2 a ex:Event ; ex:at \"2026-02-01T12:00:00\"^^xsd:dateTime ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:w4 a ex:Work ; ex:from \"2026-07-01Z\"^^xsd:date ; ex:to \"2026-07-31Z\"^^xsd:date ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(4 4)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let ogc = format!("{base}/kg/ogc");
    let ids = |collection: &str, datetime: &str| -> Vec<String> {
        let url = format!(
            "{ogc}/collections/{collection}/items?datetime={}",
            form_urlencoded::byte_serialize(datetime.as_bytes()).collect::<String>()
        );
        let (status, _, page) = get(&url);
        assert_eq!(status, 200, "{datetime}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().replace("http://example.com/", ""))
            .collect();
        ids.sort();
        ids
    };
    // Without tts:time in the shapes, datetime keeps every feature, as Part 1 asks, and the
    // collection and the answer say so (#1792).
    assert_eq!(ids("Work", "2020-01-01"), ["w1", "w2", "w3", "w4"]);
    let no_time = "No property is marked as the features' time (tts:time), so datetime keeps \
                   all of them.";
    let description = |c: &str| get(&format!("{ogc}/collections/{c}")).2["description"].clone();
    assert_eq!(description("Work"), no_time);
    let ignored = |query: &str| {
        let page = ureq::get(&format!("{ogc}/collections/Work/items?{query}")).call();
        page.unwrap()
            .header("TripleTrail-Ignored")
            .map(str::to_owned)
    };
    assert_eq!(ignored("datetime=2020-01-01").as_deref(), Some("datetime"));
    assert_eq!(ignored("limit=1"), None);

    let shape = |class: &str, property: &str| {
        format!(
            "<urn:tripletrail:shape:http%3A%2F%2Fexample.com%2F{class}:http%3A%2F%2Fexample.com%2F{property}>"
        )
    };
    let time = format!(
        "@prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         {} tts:time tts:Time-Start .\n{} tts:time tts:Time-End .\n{} tts:time tts:Time-Instant .\n",
        shape("Work", "from"),
        shape("Work", "to"),
        shape("Event", "at"),
    );
    let shapes = |method: &str, path: &str| {
        ureq::request(method, &format!("{base}/$/datasets/kg/shapes{path}"))
            .set("Authorization", "Bearer t")
    };
    shapes("POST", "/customise").call().unwrap();
    shapes("PUT", "/files/time.ttl").send_string(&time).unwrap();

    assert_eq!(description("Work"), Value::Null);
    assert_eq!(ignored("datetime=2020-01-01"), None);

    // The time span: the earliest start, and an open end while a work has none.
    let work = with_extent(&format!("{ogc}/collections/Work"));
    assert_eq!(
        work["extent"]["temporal"]["interval"],
        json!([["2026-01-01T00:00:00Z", null]]),
        "{work}"
    );
    let event = with_extent(&format!("{ogc}/collections/Event"));
    assert_eq!(
        event["extent"]["temporal"]["interval"],
        json!([["2026-02-01T10:00:00Z", "2026-02-01T12:00:00Z"]]),
        "{event}"
    );
    // Start and end: the intervals overlap, a date covering its day, no end still open,
    // the work without any time always there, as Part 1 asks (requirement 26 C, #1932).
    assert_eq!(ids("Work", "2026-02-01"), ["w1", "w3"]);
    assert_eq!(ids("Work", "2026-03-31"), ["w1", "w3"]);
    assert_eq!(
        ids("Work", "2026-03-31T22:00:00Z/.."),
        ["w1", "w2", "w3", "w4"]
    );
    assert_eq!(ids("Work", "2026-04-01/.."), ["w2", "w3", "w4"]);
    assert_eq!(ids("Work", "../2025-12-31"), ["w3"]);
    assert_eq!(ids("Work", "/2026-01-01"), ["w1", "w3"]);
    assert_eq!(ids("Work", "2030-01-01"), ["w2", "w3"]);
    // An instant: in the interval; a value without a timezone is read as UTC.
    assert_eq!(ids("Event", "2026-02-01"), ["e1", "e2"]);
    assert_eq!(ids("Event", "2026-02-01T11:00:00Z/.."), ["e2"]);
    assert_eq!(ids("Event", "2026-02-01T10:00:00Z"), ["e1"]);
    // A bound without an offset is read as UTC too.
    assert_eq!(ids("Event", "2026-02-01T10:00:00"), ["e1"]);
    assert_eq!(ids("Event", "2026-02-01T11:00:00/.."), ["e2"]);
    // A date with a timezone also ends at the end of its day.
    assert_eq!(ids("Work", "2026-07-31T20:00:00Z"), ["w2", "w3", "w4"]);
    // Bad values are refused.
    for bad in ["soon", "../..", "2026-13-01", "2026-01-01/2026-02-30"] {
        let url = format!(
            "{ogc}/collections/Work/items?datetime={}",
            form_urlencoded::byte_serialize(bad.as_bytes()).collect::<String>()
        );
        assert_eq!(get(&url).0, 400, "{bad}");
    }

    // The map takes the same datetime for its tiles and counts (#37), and its style says
    // which collections have a time, and the data version to cite.
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    let legend = style["metadata"]["tripletrail:collections"]
        .as_array()
        .unwrap()
        .clone();
    let timed = |id: &str| legend.iter().find(|c| c["id"] == id).unwrap()["time"] == true;
    assert!(timed("Work") && timed("Event"), "{style}");
    assert!(
        style["metadata"]["tripletrail:dataVersion"].is_string(),
        "{style}"
    );
    let counted = |collection: &str, datetime: &str| {
        let url = format!(
            "{base}/kg/tiles/facets/{collection}?datetime={}",
            form_urlencoded::byte_serialize(datetime.as_bytes()).collect::<String>()
        );
        let (status, _, out) = get(&url);
        assert_eq!(status, 200, "{datetime}: {out}");
        out["features"].as_u64().unwrap()
    };
    assert_eq!(counted("Work", "2026-04-01/.."), 2);
    assert_eq!(counted("Work", "2026-02-01"), 1);
    assert_eq!(counted("Event", "2026-02-01T11:00:00Z/.."), 1);
    assert_eq!(counted("Work", ""), 4);
    assert_eq!(
        get(&format!("{base}/kg/tiles/facets/Work?datetime=soon")).0,
        400
    );
    // A tile keeps only the features of the time: w1 (1,1) and w2 (2,2) are in tile 0/0/0
    // either way, so compare its bytes with and without the time.
    let tile = |q: &str| {
        let r = ureq::get(&format!("{base}/kg/tiles/Work/0/0/0.mvt{q}"))
            .call()
            .unwrap();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader(), &mut bytes).unwrap();
        bytes
    };
    let all = tile("");
    let april = tile("?datetime=2026-04-01%2F..");
    assert!(
        !april.is_empty() && april.len() < all.len(),
        "{} {}",
        april.len(),
        all.len()
    );
    assert_eq!(tile("?datetime=..%2F2025-12-31").len(), 0);

    // JSON-FG (#497): the time of each feature, a conformsTo, and with another CRS the
    // geometry in it as place, beside the CRS84 one.
    let fg = |url: &str| -> (u16, String, Value) {
        let r = ureq::get(url)
            .set("Accept", "application/vnd.ogc.fg+json")
            .call()
            .unwrap();
        let kind = r.content_type().to_owned();
        let status = r.status();
        (
            status,
            kind,
            serde_json::from_str(&r.into_string().unwrap()).unwrap(),
        )
    };
    let (status, kind, page) = fg(&format!("{ogc}/collections/Work/items"));
    assert_eq!(
        (status, kind.as_str()),
        (200, "application/vnd.ogc.fg+json")
    );
    assert_eq!(
        page["conformsTo"],
        json!(["http://www.opengis.net/spec/json-fg-1/1.0/conf/core"])
    );
    assert_eq!(page["featureType"], "Work");
    let time = |page: &Value, id: &str| -> Value {
        page["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == format!("http://example.com/{id}"))
            .map(|f| f["time"].clone())
            .unwrap()
    };
    assert_eq!(
        time(&page, "w1"),
        json!({ "interval": ["2026-01-01", "2026-03-31"] })
    );
    assert_eq!(
        time(&page, "w2"),
        json!({ "interval": ["2026-06-01", ".."] })
    );
    assert_eq!(time(&page, "w3"), Value::Null);
    assert_eq!(page["features"][0]["place"], Value::Null);
    let (_, _, events) = fg(&format!(
        "{ogc}/collections/Event/items?f=jsonfg&crs=http%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FEPSG%2F0%2F3857"
    ));
    assert_eq!(
        time(&events, "e1"),
        json!({ "timestamp": "2026-02-01T10:00:00Z" })
    );
    assert_eq!(
        time(&events, "e2"),
        json!({ "timestamp": "2026-02-01T12:00:00Z" })
    );
    assert_eq!(
        events["coordRefSys"],
        "http://www.opengis.net/def/crs/EPSG/0/3857"
    );
    let e = &events["features"][0];
    assert_eq!(e["geometry"]["coordinates"], json!([1, 1]), "{e}");
    assert!(
        e["place"]["coordinates"][0].as_f64().unwrap() > 100_000.0,
        "{e}"
    );
    // One feature, by f=jsonfg; plain GeoJSON is unchanged.
    let (status, kind, one) = get(&format!(
        "{ogc}/collections/Event/items/http%3A%2F%2Fexample.com%2Fe1?f=jsonfg"
    ));
    assert_eq!(
        (status, kind.as_str()),
        (200, "application/vnd.ogc.fg+json")
    );
    assert_eq!(one["time"], json!({ "timestamp": "2026-02-01T10:00:00Z" }));
    assert_eq!(
        one["conformsTo"][0],
        "http://www.opengis.net/spec/json-fg-1/1.0/conf/core"
    );
    let (_, kind, plain) = get(&format!("{ogc}/collections/Event/items"));
    assert_eq!(kind, "application/geo+json");
    assert!(plain.get("conformsTo").is_none() && plain["features"][0].get("time").is_none());
}

#[test]
fn extents_reproject_and_skip_empty_geometries() {
    // The same places in three CRSs, and an empty geometry: the box is in CRS84 and the
    // empty one does not void it.
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:a a ex:Site ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/4326> POINT(60 10)\"^^geo:wktLiteral ] .\n\
         ex:b a ex:Site ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(500000 6651411)\"^^geo:wktLiteral ] .\n\
         ex:c a ex:Site ; geo:hasGeometry [ geo:asWKT \"POINT(11 61)\"^^geo:wktLiteral ] .\n\
         ex:d a ex:Site ; geo:hasGeometry [ geo:asWKT \"POINT EMPTY\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let site = with_extent(&format!("{base}/kg/ogc/collections/Site"));
    let bbox: Vec<f64> = site["extent"]["spatial"]["bbox"][0]
        .as_array()
        .unwrap_or_else(|| panic!("{site}"))
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    // UTM's box is a little wider (#670): padded, and rounded outward to `f32`.
    assert!(bbox[0] < 9.0 && bbox[0] > 9.0 - 1e-5, "{bbox:?}");
    assert!((bbox[1] - 60.0).abs() < 0.01, "{bbox:?}");
    assert_eq!(bbox[2..], [11.0, 61.0], "{bbox:?}");
}

#[test]
fn extents_hold_the_arcs_of_projected_edges() {
    // A straight Lambert 72 edge of 260 km is an arc in longitude and latitude, north of its
    // ends: the extent holds the arc (#670), and a `bbox` of the extent finds the line.
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:l a ex:Line ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> LINESTRING(20000 160000, 280000 160000)\"^^geo:wktLiteral ] .\n\
         ex:m a ex:Mid ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 160000)\"^^geo:wktLiteral ] .\n\
         ex:e a ex:End ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> MULTIPOINT((20000 160000), (280000 160000))\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let bbox = |class: &str| -> Vec<f64> {
        let c = with_extent(&format!("{base}/kg/ogc/collections/{class}"));
        c["extent"]["spatial"]["bbox"][0]
            .as_array()
            .unwrap_or_else(|| panic!("{c}"))
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect()
    };
    let (line, middle, ends) = (bbox("Line"), bbox("Mid"), bbox("End"));
    // The ends' box, as the line's transformed corners gave it, misses the middle.
    assert!(middle[3] > ends[3] + 1e-4, "{middle:?} {ends:?}");
    assert!(line[3] >= middle[3], "{line:?} {middle:?}");
    assert!(line[0] <= ends[0] && line[2] >= ends[2] && line[1] <= ends[1]);
    let b = line
        .iter()
        .map(f64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let (status, _, items) = get(&format!("{base}/kg/ogc/collections/Line/items?bbox={b}"));
    assert_eq!(status, 200);
    assert_eq!(items["features"].as_array().unwrap().len(), 1, "{items}");
}

/// The first load into a dataset that the server started without data shows its classes at once
/// (#2023): the collections made of nothing do not answer after it.
#[test]
fn the_first_load_shows_its_collections_at_once() {
    let engine = Engine::new_tripletrail();
    let base = start(engine.clone());
    let url = format!("{base}/kg/ogc/collections");
    let count = |c: &Value| c["collections"].as_array().unwrap().len();
    // Made, and kept, while there is nothing.
    assert_eq!(count(&get(&url).2), 0);
    assert_eq!(tile(&format!("{base}/kg/tiles/all/0/0/0.mvt")).0, 200);
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:a a ex:Site ; geo:hasGeometry [ geo:asWKT \"POINT(1 2)\"^^geo:wktLiteral ] .\n\
         ex:b a ex:Depot ; geo:hasGeometry [ geo:asWKT \"POINT(3 4)\"^^geo:wktLiteral ] .\n";
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let first = get(&url).2;
    assert_eq!(count(&first), 2, "{first}");
    let (code, _, items) = get(&format!("{url}/Depot/items"));
    assert_eq!(
        (code, items["features"].as_array().unwrap().len()),
        (200, 1)
    );
}

#[test]
fn collections_follow_writes() {
    // After a write the collections made before it answer while new ones are made in the
    // background; a class the write added shows up soon after.
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:a a ex:Site ; geo:hasGeometry [ geo:asWKT \"POINT(1 2)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let url = format!("{base}/kg/ogc/collections");
    let ids = |c: &Value| -> Vec<String> {
        c["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&get(&url).2), ["Site"]);
    engine
        .update(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { ex:d a ex:Depot ; geo:hasGeometry ex:g . \
             ex:g geo:asWKT \"POINT(3 4)\"^^geo:wktLiteral }",
        )
        .unwrap();
    // At once after the write, while the collections may be made again: whatever these
    // answer must not be kept past the rebuild.
    let world = format!("{base}/kg/tiles/all/0/0/0.mvt");
    assert_eq!(tile(&world).0, 200);
    assert_eq!(get(&format!("{url}/Site")).0, 200);
    let mut seen = Vec::new();
    for _ in 0..500 {
        let (status, _, collections) = get(&url);
        assert_eq!(status, 200);
        seen = ids(&collections);
        if seen.len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    seen.sort();
    assert_eq!(seen, ["Depot", "Site"]);
    let (status, _, depot) = get(&format!("{url}/Depot/items"));
    assert_eq!(status, 200);
    assert_eq!(depot["features"].as_array().unwrap().len(), 1, "{depot}");
    // Once the new collections are in, the tile has the new layer and the new class its extent.
    assert!(holds(&tile(&world).1, "http://example.com/d"));
    let depot = with_extent(&format!("{url}/Depot"));
    assert_eq!(
        depot["extent"]["spatial"]["bbox"],
        json!([[3.0, 4.0, 3.0, 4.0]]),
        "{depot}"
    );
}

#[test]
fn cql2_filters_on_the_queryables() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..6 {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:tracks {} ; ex:open {} ;\n\
             geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n",
            i % 3,
            i % 2 == 0,
        ));
        // The last one has no name.
        if i < 5 {
            ttl.push_str(&format!("ex:s{i} ex:name \"S{i}\" .\n"));
        }
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc");

    let (status, kind, queryables) = get(&format!("{ogc}/collections/Station/queryables"));
    assert_eq!((status, kind.as_str()), (200, "application/schema+json"));
    assert_eq!(
        queryables["properties"]["geometry"]["format"],
        "geometry-any"
    );
    assert_eq!(
        queryables["properties"]["tracks"]["type"], "integer",
        "{queryables}"
    );
    assert_eq!(queryables["properties"]["name"]["type"], "string");
    let (_, _, station) = get(&format!("{ogc}/collections/Station"));
    assert!(
        href(
            &station["links"],
            "http://www.opengis.net/def/rel/ogc/1.0/queryables"
        )
        .is_some()
    );
    let (_, _, conformance) = get(&format!("{ogc}/conformance"));
    assert!(conformance.to_string().contains("conf/cql2-text"));
    let (status, kind, html) = page(
        &format!("{ogc}/collections/Station/queryables"),
        "text/html",
    );
    assert_eq!((status, kind.as_str()), (200, "text/html"));
    assert!(html.contains("<code>tracks</code>"), "{html}");

    let ids = |query: &[(&str, &str)]| -> Vec<String> {
        let mut url = format!("{ogc}/collections/Station/items?");
        let mut q = form_urlencoded::Serializer::new(String::new());
        for (k, v) in query {
            q.append_pair(k, v);
        }
        url.push_str(&q.finish());
        let (status, _, page) = get(&url);
        assert_eq!(status, 200, "{query:?}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    let text = |f: &str| ids(&[("filter", f)]);
    assert_eq!(text("tracks = 2"), ["s2", "s5"]);
    assert_eq!(text("tracks > 0 AND open"), ["s2", "s4"]);
    assert_eq!(text("NOT tracks = 2 AND tracks <> 0"), ["s1", "s4"]);
    assert_eq!(
        text("name LIKE 'S_' AND tracks BETWEEN 1 AND 1"),
        ["s1", "s4"]
    );
    assert_eq!(
        text("name IN ('S1', 'S3') OR name IS NULL"),
        ["s1", "s3", "s5"]
    );
    assert_eq!(text("CASEI(name) = CASEI('s3')"), ["s3"]);
    // An IN of strings on its own is a join with a VALUES table.
    assert_eq!(text("name IN ('S1', 'S3', 'S9')"), ["s1", "s3"]);
    assert_eq!(
        text("CASEI(name) IN (CASEI('s2'), CASEI('S4')) AND tracks = 1"),
        ["s4"]
    );
    assert_eq!(text("open = false AND \"tracks\" >= 1"), ["s1", "s5"]);
    assert_eq!(
        text("S_INTERSECTS(geometry, BBOX(1.5, 0, 4.5, 2))"),
        ["s2", "s3", "s4"]
    );
    assert_eq!(text("S_INTERSECTS(geometry, POINT(3 1))"), ["s3"]);
    assert_eq!(
        ids(&[
            ("filter", "S_INTERSECTS(geometry, BBOX(0, 1.5, 2, 4.5))"),
            ("filter-crs", "http://www.opengis.net/def/crs/EPSG/0/4326"),
        ]),
        ["s2", "s3", "s4"]
    );
    assert_eq!(
        ids(&[
            ("filter-lang", "cql2-json"),
            (
                "filter",
                r#"{"op":"and","args":[{"op":"s_intersects","args":[{"property":"geometry"},
                   {"type":"Polygon","coordinates":[[[1.5,0],[4.5,0],[4.5,2],[1.5,2],[1.5,0]]]}]},
                   {"op":"=","args":[{"property":"tracks"},0]}]}"#
            ),
        ]),
        ["s3"]
    );
    // Errors: an unknown property, bad syntax, an unsupported function or language.
    let status = |query: &str| get(&format!("{ogc}/collections/Station/items?{query}")).0;
    assert_eq!(status("filter=height%20%3E%201"), 400);
    assert_eq!(status("filter=tracks%20%3D"), 400);
    assert_eq!(status("filter=T_AFTER(tracks%2C%201)"), 400);
    assert_eq!(status("filter=tracks%3D1&filter-lang=ecql"), 400);
    assert_eq!(status("filter-lang=cql2-text"), 400);
    // A filter that nests deep or has many predicates is refused, and the server lives on.
    let encoded = |f: &str| form_urlencoded::byte_serialize(f.as_bytes()).collect::<String>();
    let parens = format!("{}TRUE{}", "(".repeat(5000), ")".repeat(5000));
    assert_eq!(status(&format!("filter={}", encoded(&parens))), 400);
    let nots = format!("{}TRUE", "NOT ".repeat(1000));
    assert_eq!(status(&format!("filter={}", encoded(&nots))), 400);
    let ands = vec!["TRUE"; 5000].join(" AND ");
    assert_eq!(status(&format!("filter={}", encoded(&ands))), 400);
    assert_eq!(text("tracks = 2"), ["s2", "s5"]);
}

/// A string `IN` matches a value whatever form it comes in (a string, a language-tagged
/// string, an IRI), as text (#497), and other features with that value don't count.
#[test]
fn cql2_string_in_matches_each_form_of_the_values() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:s0 a ex:Station ; ex:name \"A\"@nb .\n\
         ex:s1 a ex:Station ; ex:name \"A\"@en , \"B\" .\n\
         ex:s2 a ex:Station ; ex:name \"B\"@nb .\n\
         ex:s3 a ex:Station ; ex:name \"C\" .\n\
         ex:s4 a ex:Station ; ex:name <http://example.com/c> .\n\
         ex:s5 a ex:Station ; ex:name [ ex:x 1 ] .\n\
         ex:o a ex:Other ; ex:name \"A\" .\n";
    let mut ttl = ttl.to_owned();
    for i in 0..6 {
        ttl.push_str(&format!(
            "ex:s{i} geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let text = |f: &str| -> Vec<String> {
        let q: String = form_urlencoded::byte_serialize(f.as_bytes()).collect();
        let (status, _, page) = get(&format!(
            "{base}/kg/ogc/collections/Station/items?filter={q}"
        ));
        assert_eq!(status, 200, "{f}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(text("name IN ('A', 'zz')"), ["s0", "s1"]);
    assert_eq!(text("name IN ('B')"), ["s1", "s2"]);
    assert_eq!(text("name IN ('http://example.com/c', 'C')"), ["s3", "s4"]);
    assert_eq!(text("name IN ('zz', 'y')"), Vec::<String>::new());
    assert_eq!(text("NOT name IN ('A', 'B')"), ["s3", "s4", "s5"]);
    assert_eq!(text("CASEI(name) IN (CASEI('a'))"), ["s0", "s1"]);
}

/// With values of another datatype, a string `IN` compares their text, as before.
#[test]
fn cql2_string_in_compares_the_text_of_other_datatypes() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
         ex:s0 a ex:Station ; ex:code \"7\"^^xsd:integer .\n\
         ex:s1 a ex:Station ; ex:code \"07\"^^xsd:integer .\n\
         ex:s2 a ex:Station ; ex:code \"7.0\"^^xsd:decimal .\n\
         ex:s3 a ex:Station ; ex:code \"A\"@nb .\n";
    let mut ttl = ttl.to_owned();
    for i in 0..4 {
        ttl.push_str(&format!(
            "ex:s{i} geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let text = |f: &str| -> Vec<String> {
        let q: String = form_urlencoded::byte_serialize(f.as_bytes()).collect();
        let (status, _, page) = get(&format!(
            "{base}/kg/ogc/collections/Station/items?filter={q}"
        ));
        assert_eq!(status, 200, "{f}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(text("code IN ('7', 'A')"), ["s0", "s3"]);
    assert_eq!(text("code IN ('7.0', '07')"), ["s1", "s2"]);
}

/// Filters on an `xsd:gYear` and an `xsd:gYearMonth` (#2012): a year compares with a whole
/// number, with a quoted year, and with a date or a timestamp by its first day.
#[test]
fn cql2_compares_years_with_numbers_and_dates() {
    let years = [1998, 1999, 2000, 2000, 2001, 2005, 2010, 2011];
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for (i, year) in years.iter().enumerate() {
        ttl += &format!(
            "ex:s{i} a ex:Section ; ex:built \"{year}\"^^xsd:gYear ; ex:lanes {i} ; \
             ex:checked \"{year}-06\"^^xsd:gYearMonth ; \
             geo:hasGeometry [ geo:asWKT \"POINT({i} 0)\"^^geo:wktLiteral ] .\n"
        );
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let collection = format!("{base}/kg/ogc/collections/Section");
    let matched = |lang: &str, f: &str| {
        let q: String = form_urlencoded::byte_serialize(f.as_bytes()).collect();
        let (status, _, page) = get(&format!("{collection}/items?filter-lang={lang}&filter={q}"));
        assert_eq!(status, 200, "{f}: {page}");
        page["numberMatched"].as_u64().unwrap()
    };
    let count = |keep: &dyn Fn(i32) -> bool| years.iter().filter(|y| keep(**y)).count() as u64;
    let cases: &[(&str, &dyn Fn(i32) -> bool)] = &[
        ("built > 2000", &|y| y > 2000),
        ("built >= 2000", &|y| y >= 2000),
        ("built < 2000", &|y| y < 2000),
        ("2000 < built", &|y| y > 2000),
        ("built = 2000", &|y| y == 2000),
        ("built <> 2000", &|y| y != 2000),
        ("built BETWEEN 2000 AND 2010", &|y| {
            (2000..=2010).contains(&y)
        }),
        ("built NOT BETWEEN 2000 AND 2010", &|y| {
            !(2000..=2010).contains(&y)
        }),
        ("built IN (2000, 2001)", &|y| y == 2000 || y == 2001),
        ("built IN ('2000', '2001')", &|y| y == 2000 || y == 2001),
        ("built = '2000'", &|y| y == 2000),
        ("built > '2000'", &|y| y > 2000),
        ("built >= DATE('2000-01-01')", &|y| y >= 2000),
        ("built < DATE('2000-01-01')", &|y| y < 2000),
        ("built = DATE('2000-01-01')", &|y| y == 2000),
        ("built > DATE('2000-05-01')", &|y| y > 2000),
        ("built >= TIMESTAMP('2000-01-01T00:00:00Z')", &|y| y >= 2000),
        ("built < TIMESTAMP('2000-01-01T00:00:00Z')", &|y| y < 2000),
        ("checked >= DATE('2000-06-01')", &|y| y >= 2000),
        ("checked > DATE('2000-06-01')", &|y| y > 2000),
        ("checked < TIMESTAMP('2000-06-01T00:00:00Z')", &|y| y < 2000),
        // As an instant, a year covers its days, and a month its own.
        ("T_AFTER(built, DATE('1999-12-31'))", &|y| y >= 2000),
        ("T_BEFORE(built, DATE('2001-01-01'))", &|y| y <= 2000),
        (
            "T_DURING(built, INTERVAL('1999-12-31', '2001-01-01'))",
            &|y| y == 2000,
        ),
        ("T_INTERSECTS(built, DATE('2000-07-01'))", &|y| y == 2000),
        ("T_MEETS(built, DATE('2001-01-01'))", &|y| y == 2000),
        ("T_INTERSECTS(checked, DATE('2000-06-30'))", &|y| y == 2000),
        ("T_INTERSECTS(checked, DATE('2000-07-01'))", &|_| false),
        ("T_MEETS(checked, DATE('2000-07-01'))", &|y| y == 2000),
        ("lanes > 3 AND built > 2005", &|y| y > 2005),
    ];
    for (filter, keep) in cases {
        assert_eq!(matched("cql2-text", filter), count(keep), "{filter}");
    }
    assert_eq!(
        matched(
            "cql2-json",
            r#"{"op":">","args":[{"property":"built"},2000]}"#
        ),
        count(&|y| y > 2000)
    );
    // The items show a year as text, and so do the queryables: both forms work.
    let (_, _, queryables) = get(&format!("{collection}/queryables"));
    assert_eq!(queryables["properties"]["built"]["type"], "string");
    assert_eq!(queryables["properties"]["lanes"]["type"], "integer");
}

#[test]
fn cql2_temporal_functions() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:e0 a ex:Event ; ex:at \"2026-01-01T10:00:00Z\"^^xsd:dateTime ; geo:hasGeometry [ geo:asWKT \"POINT(0 0)\"^^geo:wktLiteral ] .\n\
         ex:e1 a ex:Event ; ex:at \"2026-02-01T10:00:00\"^^xsd:dateTime ; geo:hasGeometry [ geo:asWKT \"POINT(1 0)\"^^geo:wktLiteral ] .\n\
         ex:e2 a ex:Event ; ex:at \"2026-03-01\"^^xsd:date ; geo:hasGeometry [ geo:asWKT \"POINT(2 0)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ids = |query: &[(&str, &str)]| -> Vec<String> {
        let mut q = form_urlencoded::Serializer::new(String::new());
        for (k, v) in query {
            q.append_pair(k, v);
        }
        let (status, _, page) = get(&format!(
            "{base}/kg/ogc/collections/Event/items?{}",
            q.finish()
        ));
        assert_eq!(status, 200, "{query:?}: {page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                f["id"]
                    .as_str()
                    .unwrap()
                    .trim_start_matches("http://example.com/")
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    let text = |f: &str| ids(&[("filter", f)]);
    assert_eq!(
        text("T_AFTER(at, TIMESTAMP('2026-01-15T00:00:00Z'))"),
        ["e1", "e2"]
    );
    // A date covers its day: e1 is on 1 February, so not before it.
    assert_eq!(text("T_BEFORE(at, DATE('2026-02-01'))"), ["e0"]);
    assert_eq!(
        text("T_DURING(at, INTERVAL('2026-01-01', '2026-02-28'))"),
        ["e0", "e1"]
    );
    assert_eq!(
        text("T_INTERSECTS(at, INTERVAL('2026-03-01T12:00:00Z', '..'))"),
        ["e2"]
    );
    assert_eq!(text("T_DISJOINT(at, INTERVAL('..', '2026-02-01'))"), ["e2"]);
    assert_eq!(
        text("NOT T_EQUALS(at, TIMESTAMP('2026-01-01T10:00:00Z'))"),
        ["e1", "e2"]
    );
    assert_eq!(
        ids(&[
            ("filter-lang", "cql2-json"),
            (
                "filter",
                r#"{"op":"t_after","args":[{"property":"at"},{"interval":["2026-01-01","2026-02-15T00:00:00Z"]}]}"#
            ),
        ]),
        ["e2"]
    );
    // Meeting (#497): a day ends where the next begins, at midnight.
    assert_eq!(
        text("T_MEETS(INTERVAL('2026-02-01', '2026-02-28'), at)"),
        ["e2"]
    );
    assert_eq!(text("T_METBY(INTERVAL('2026-03-02', '..'), at)"), ["e2"]);
    assert_eq!(
        text("T_MEETS(at, TIMESTAMP('2026-03-02T00:00:00Z'))"),
        ["e2"]
    );
    assert_eq!(
        text("T_MEETS(INTERVAL('2026-01-01', '2026-01-01T10:00:00Z'), at)"),
        ["e0"]
    );
    assert_eq!(
        text("T_MEETS(at, DATE('2026-03-01'))"),
        Vec::<String>::new()
    );
    let status = |f: &str| {
        let q: String = form_urlencoded::byte_serialize(f.as_bytes()).collect();
        get(&format!("{base}/kg/ogc/collections/Event/items?filter={q}")).0
    };
    assert_eq!(status("T_AFTER(at, '..')"), 400);
    assert_eq!(status("T_AFTER(at, 5)"), 400);
    assert_eq!(status("T_AFTER(at, INTERVAL('2026-13-01', '..'))"), 400);
}

#[test]
fn the_map_finds_features_by_name() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
               ex:a a ex:Station ; rdfs:label \"Brussels Central\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(4.357 50.845)\"^^geo:wktLiteral ] .\n\
               ex:b a ex:Station ; rdfs:label \"Brussels North (main hall)\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(4.36 50.86)\"^^geo:wktLiteral ] .\n\
               ex:c a ex:Station ; rdfs:label \"Antwerp Central\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(4.42 51.21)\"^^geo:wktLiteral ] .\n\
               ex:d a ex:Station ; rdfs:label \"Brussels South\" .\n\
               ex:e a ex:Person ; rdfs:label \"Brussels Fan\" .\n\
               ex:g a ex:Station ; rdfs:label \"Gent Sint Pieters\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(3.71 51.04)\"^^geo:wktLiteral ] .\n";
    let mut ttl = ttl.to_owned();
    // Better matches without a geometry take none of the five places of their class.
    for i in 0..6 {
        ttl.push_str(&format!("ex:g{i} a ex:Station ; rdfs:label \"Gent\" .\n"));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let find = |q: &str| -> Vec<(String, Value)> {
        let url = format!("{base}/kg/tiles/search?q={}", q.replace(' ', "%20"));
        let (status, body, out) = get(&url);
        assert_eq!(status, 200, "{body}");
        out["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["label"].as_str().unwrap().to_owned(), r["bbox"].clone()))
            .collect()
    };
    // All the words, the last as a prefix, whatever the case and accents; the shortest
    // label first; only features the map draws.
    let found = find("BRUSSELS");
    let labels: Vec<&str> = found.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(labels, ["Brussels Central", "Brussels North (main hall)"]);
    assert_eq!(found[0].1, json!([4.357, 50.845, 4.357, 50.845]));
    let labels: Vec<String> = find("brüssels cen").into_iter().map(|(l, _)| l).collect();
    assert_eq!(labels, ["Brussels Central"]);
    assert_eq!(find("central").len(), 2);
    // Nothing to search for, or only the search's and SPARQL's own syntax.
    assert!(find("").is_empty());
    assert!(find("%22%5C%22*").is_empty());
    assert!(find("nowhere").is_empty());
    let labels: Vec<String> = find("gent").into_iter().map(|(l, _)| l).collect();
    assert_eq!(labels, ["Gent Sint Pieters"]);
}

/// With a base IRI, a feature's id is its IRI's local part (#497); the whole IRI still finds
/// it, and an IRI outside the base keeps its whole IRI as its id.
#[test]
fn feature_ids_are_local_under_the_base_iri() {
    let ttl = "@prefix ex: <https://data.example.org/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:s1 a ex:Station ; ex:name \"S1\" ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
         <http://other.example.com/s2> a ex:Station ; ex:name \"S2\" ; \
         geo:hasGeometry [ geo:asWKT \"POINT(2 1)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            base_iris: vec![("https://data.example.org/".to_owned(), "kg".to_owned())],
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let items = format!("{base}/kg/ogc/collections/Station/items");
    let (status, _, page) = get(&format!("{items}?f=json"));
    assert_eq!(status, 200, "{page}");
    let mut ids: Vec<(String, String)> = page["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["id"].as_str().unwrap().to_owned(),
                f["links"][0]["href"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            (
                "http://other.example.com/s2".to_owned(),
                format!("{items}/http%3A%2F%2Fother.example.com%2Fs2")
            ),
            ("s1".to_owned(), format!("{items}/s1")),
        ]
    );
    for url in [
        format!("{items}/s1"),
        format!("{items}/https%3A%2F%2Fdata.example.org%2Fs1"),
    ] {
        let (status, _, feature) = get(&format!("{url}?f=json"));
        assert_eq!(status, 200, "{url}: {feature}");
        assert_eq!(feature["id"], "s1");
        assert_eq!(feature["properties"]["name"], "S1");
    }
    let (status, _, feature) = get(&format!(
        "{items}/http%3A%2F%2Fother.example.com%2Fs2?f=json"
    ));
    assert_eq!(
        (status, feature["id"].as_str()),
        (200, Some("http://other.example.com/s2"))
    );
    assert_eq!(get(&format!("{items}/s9?f=json")).0, 404);
}

fn post(url: &str, kind: &str, body: &str) -> (u16, String) {
    match ureq::post(url).set("Content-Type", kind).send_string(body) {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn proposed_shapes_are_previewed_on_the_map_without_saving_them() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
               ex:s1 a ex:Station ; rdfs:label \"Leuven\" ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.8, 4.4 50.9)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ids = |style: &Value| -> Vec<(String, String)> {
        style["metadata"]["tripletrail:collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["id"].as_str().unwrap().to_owned(),
                    c["color"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                 @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                 @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                 <http://example.com/shapes#Stop> a sh:NodeShape ;\n\
                   sh:targetClass <http://example.com/Station> ;\n\
                   tts:key \"Stop\" ; tts:color \"#000000\" ;\n\
                   sh:property [ sh:path <http://www.w3.org/2000/01/rdf-schema#label> ; sh:name \"Halt\" ] ;\n\
                   tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n";
    // As JSON files, or as one Turtle body.
    let body = json!({"files": [{"name": "stop.ttl", "text": shape}]}).to_string();
    let (status, made) = post(
        &format!("{base}/kg/tiles/preview"),
        "application/json",
        &body,
    );
    assert_eq!(status, 201, "{made}");
    let made: Value = serde_json::from_str(&made).unwrap();
    let id = made["id"].as_str().unwrap();
    assert_eq!(id.len(), 32);
    let preview = format!("{base}/kg/tiles/preview/{id}");
    assert_eq!(made["style"], format!("{preview}/style.json"));
    let (status, _, style) = get(&format!("{preview}/style.json"));
    assert_eq!(status, 200);
    let collections = ids(&style);
    assert!(
        collections.contains(&("Stop".into(), "#000000".into())),
        "{collections:?}"
    );
    assert!(
        !collections.iter().any(|(c, _)| c == "Station"),
        "{collections:?}"
    );
    // Its tiles, search and facets use the proposed collections.
    assert_eq!(
        style["sources"]["tripletrail"]["tiles"][0],
        format!("{preview}/all/{{z}}/{{x}}/{{y}}.mvt")
    );
    let (status, stop) = tile(&format!("{preview}/Stop/0/0/0.mvt"));
    assert_eq!(status, 200);
    assert!(holds(&stop, "Stop") && holds(&stop, "http://example.com/s1"));
    let (_, _, found) = get(&format!("{preview}/search?q=leu"));
    assert_eq!(found["results"][0]["collection"], "Stop", "{found}");
    let (status, _, facets) = get(&format!("{preview}/facets/Stop"));
    assert_eq!((status, facets["features"].clone()), (200, json!(1)));
    // A describe page takes the preview's shapes with preview=; an unknown one is a 404.
    let page = |query: &str| match ureq::get(&format!(
        "{base}/kg/describe?iri=http%3A%2F%2Fexample.com%2Fs1{query}"
    ))
    .set("Accept", "text/html")
    .call()
    {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, _)) => (code, String::new()),
        Err(e) => panic!("{e}"),
    };
    let (status, html) = page(&format!("&preview={id}"));
    assert_eq!(status, 200);
    assert!(html.contains("Halt"), "{html}");
    assert!(!page("").1.contains("Halt"));
    assert_eq!(page(&format!("&preview={}", "0".repeat(32))).0, 404);
    // So do search and the REST API, for reading only.
    let text = |url: &str| match ureq::get(url).call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(e) => panic!("{e}"),
    };
    for path in ["search/classes", "api/v1", "api/openapi.json"] {
        let (status, body) = text(&format!("{base}/kg/{path}?preview={id}"));
        assert_eq!(status, 200, "{path}: {body}");
        assert!(body.contains("Stop"), "{path}: {body}");
        assert!(
            !text(&format!("{base}/kg/{path}")).1.contains("\"Stop"),
            "{path}"
        );
    }
    assert_eq!(
        text(&format!(
            "{base}/kg/search/classes?preview={}",
            "0".repeat(32)
        ))
        .0,
        404
    );
    let write = ureq::post(&format!("{base}/kg/api/v1/Stop?preview={id}"))
        .set("Content-Type", "application/json")
        .send_string("{}");
    assert!(
        matches!(write, Err(ureq::Error::Status(400, _))),
        "{write:?}"
    );
    // The dataset's own map is unchanged.
    let (_, _, own) = get(&format!("{base}/kg/tiles/style.json"));
    let own: Vec<String> = ids(&own).into_iter().map(|(c, _)| c).collect();
    assert_eq!(own, ["Line", "Station"]);
    assert_eq!(get(&format!("{base}/kg/tiles/Stop/0/0/0.mvt")).0, 404);
    // Turtle too; and files that do not load are refused, with what is wrong.
    let (status, _) = post(&format!("{base}/kg/tiles/preview"), "text/turtle", shape);
    assert_eq!(status, 201);
    let (status, said) = post(
        &format!("{base}/kg/tiles/preview"),
        "text/turtle",
        "not turtle",
    );
    assert_eq!(status, 422, "{said}");
    assert!(said.contains("preview.ttl"), "{said}");
    let (status, _) = post(
        &format!("{base}/kg/tiles/preview"),
        "application/json",
        "{}",
    );
    assert_eq!(status, 400);
    // An unknown or another dataset's preview is a 404.
    assert_eq!(
        get(&format!(
            "{base}/kg/tiles/preview/{}/style.json",
            "0".repeat(32)
        ))
        .0,
        404
    );
}

/// A collection whose id is "preview" keeps its tiles: `preview/{z}/{x}/{y}` is not read as a
/// preview's id.
#[test]
fn a_collection_called_preview_keeps_its_tiles() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:p1 a ex:preview ; geo:hasGeometry [ geo:asWKT \"POINT(4.35 50.85)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let (status, _, style) = get(&format!("{base}/kg/tiles/style.json"));
    assert_eq!(status, 200);
    assert!(
        style["metadata"]["tripletrail:collections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "preview"),
        "{style}"
    );
    let (status, world) = tile(&format!("{base}/kg/tiles/preview/0/0/0.mvt"));
    assert_eq!(status, 200);
    assert!(holds(&world, "http://example.com/p1"));
    // A preview id that is not there is still a 404.
    let (status, _) = tile(&format!(
        "{base}/kg/tiles/preview/{}/style.json",
        "0".repeat(32)
    ));
    assert_eq!(status, 404);
}

#[test]
fn a_line_between_two_linked_features() {
    let dir = tripletrail_testdir::tempdir("ogc-line");
    // Two sections between the same stations: the first has no geometry of its own.
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:a a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n\
               ex:b a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral ] .\n\
               ex:straight a ex:Section ; ex:from ex:a ; ex:to ex:b .\n\
               ex:drawn a ex:Section ; ex:from ex:a ; ex:to ex:b ;\n\
                 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.9, 4.5 50.9)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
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
    let items = format!("{base}/kg/ogc/collections/section/items?f=json");
    let (status, _, page) = get(&items);
    assert_eq!(status, 200, "{page}");
    let geometry = |page: &Value, id: &str| -> Value {
        page["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"].as_str().unwrap().ends_with(id))
            .map(|f| f["geometry"].clone())
            .unwrap_or(Value::Null)
    };
    // The section without a geometry is the line between its stations; the other keeps its own.
    assert_eq!(
        geometry(&page, "straight"),
        json!({ "type": "LineString", "coordinates": [[4.3, 50.8], [4.5, 50.8]] }),
        "{page}"
    );
    assert_eq!(
        geometry(&page, "drawn")["coordinates"],
        json!([[4.3, 50.9], [4.5, 50.9]]),
        "{page}"
    );
    // A box between the stations meets only the line between them: first while the lines'
    // boxes are read (the line way is read whole), then from the boxes.
    for _ in 0..2 {
        let (_, _, boxed) = get(&format!("{items}&bbox=4.39,50.79,4.41,50.81"));
        assert_eq!(boxed["features"].as_array().unwrap().len(), 1, "{boxed}");
        assert!(!geometry(&boxed, "straight").is_null(), "{boxed}");
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    // A box that meets no line and no geometry finds nothing.
    let (_, _, none) = get(&format!("{items}&bbox=10,10,11,11"));
    assert_eq!(none["features"].as_array().unwrap().len(), 0, "{none}");
    // A write makes the lines' boxes again: a new section in the box is found.
    ureq::post(&format!("{base}/kg/update"))
        .set("Authorization", "Bearer t")
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { ex:c a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(10.2 10.5)\"^^geo:wktLiteral ] . \
             ex:d a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(10.8 10.5)\"^^geo:wktLiteral ] . \
             ex:later a ex:Section ; ex:from ex:c ; ex:to ex:d . }",
        )
        .unwrap();
    let (_, _, later) = get(&format!("{items}&bbox=10.4,10.4,10.6,10.6"));
    assert_eq!(later["features"].as_array().unwrap().len(), 1, "{later}");
    assert!(!geometry(&later, "later").is_null(), "{later}");
    // The map's tiles draw it, and the REST API's GeoJSON has it.
    assert!(holds(
        &tile(&format!("{base}/kg/tiles/section/0/0/0.mvt")).1,
        "http://example.com/straight"
    ));
    let rest: Value = serde_json::from_str(
        &ureq::get(&format!("{base}/kg/api/v1/section"))
            .query("f", "geojson")
            .query("bbox", "4.39,50.79,4.41,50.81")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(geometry(&rest, "straight")["type"], "LineString", "{rest}");
    assert_eq!(rest["features"].as_array().unwrap().len(), 1, "{rest}");
}

/// Map views (`tts:MapView`) in the map's style: the collections each shows, and the filters
/// and colour it sets on the facets they have; a switched-off view is left out.
#[test]
fn map_views_in_the_style() {
    let dir = tripletrail_testdir::tempdir("ogc-views");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:a a ex:Station ; ex:kind ex:Hub ; ex:tracks 6 ; geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n\
               ex:b a ex:Station ; ex:kind ex:Halt ; ex:tracks 2 ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral ] .\n\
               ex:l a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.3 50.9, 4.5 50.9)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
                  @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:key \"station\" ;\n\
                    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;\n\
                    sh:property [ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ] ,\n\
                      [ sh:path ex:tracks ; tts:key \"tracks\" ; tts:facet tts:Facet-Range ; sh:datatype xsd:integer ] .\n\
                  ex:big a tts:MapView ; tts:key \"big\" ; rdfs:label \"Big stations\" ;\n\
                    rdfs:comment \"Stations with four tracks or more.\" ; sh:order 1 ;\n\
                    tts:showsClass ex:Station, ex:Nowhere ; tts:colorFacet \"kind\" ;\n\
                    tts:listsFacets ( \"tracks\" \"missing\" \"kind\" ) ;\n\
                    tts:filter [ tts:key \"tracks\" ; sh:minInclusive 4 ] , [ tts:key \"kind\" ; sh:in ( ex:Hub ) ] ,\n\
                      [ tts:key \"missing\" ; sh:in ( \"x\" ) ] .\n\
                  ex:off a tts:MapView ; tts:key \"off\" ; sh:deactivated true ; tts:showsClass ex:Station .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Station.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let (status, _, style) = get(&format!("{base}/kg/tiles/style.json"));
    assert_eq!(status, 200, "{style}");
    assert_eq!(
        style["metadata"]["tripletrail:views"],
        json!([{
            "key": "big",
            "title": "Big stations",
            "description": "Stations with four tracks or more.",
            "collections": ["station"],
            "filters": { "station": { "tracks": { "min": "4", "max": "" }, "kind": ["http://example.com/Hub"] } },
            "colors": { "station": "kind" },
            "facets": { "station": ["tracks", "kind"] },
        }]),
        "{style}"
    );
    // The view's filters as the map sends them select the big station.
    let (status, _, facets) = get(&format!(
        "{base}/kg/tiles/facets/station?station.tracks.min=4&station.kind=http%3A%2F%2Fexample.com%2FHub"
    ));
    assert_eq!(status, 200, "{facets}");
    assert_eq!(facets["features"], 1, "{facets}");
}

/// A facet computed from the data (`tts:select`): counted, filtered on and coloured by on the
/// map, and no property of the OGC API's features.
#[test]
fn a_slow_computed_facet_is_not_counted_again_until_a_write() {
    let dir = tripletrail_testdir::tempdir("ogc-slow");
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
            timeout: Some(Duration::from_secs(1)),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Every feature joins all the triples six times over: far longer than a second.
    let shapes = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key "track" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:speed ; tts:key "speed" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:speed ; tts:key "slow" ; tts:facet tts:Facet-Values ;
      tts:select """$this ?p ?o . ?a ?b ?c . ?d ?e ?g . ?h ?i ?j . ?k ?l ?m . ?n ?q ?r .
        BIND(?o AS ?value)""" ] .
"#;
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let facets = || -> (Value, Duration) {
        let started = std::time::Instant::now();
        let (status, _, facets) = get(&format!("{base}/kg/tiles/facets/track"));
        assert_eq!(status, 200, "{facets}");
        let slow = facets["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "slow")
            .unwrap()
            .clone();
        assert_eq!(facets["features"], 10, "{facets}");
        (slow, started.elapsed())
    };
    let (slow, took) = facets();
    assert!(
        slow["error"].as_str().unwrap().contains("timeout"),
        "{slow}"
    );
    assert!(took >= Duration::from_secs(1), "{took:?}");
    // Remembered: answered at once.
    let (again, took) = facets();
    assert_eq!(again, slow);
    assert!(took < Duration::from_millis(900), "{took:?}");
    // A write: counted again (and timed out again), in the background while the counts from
    // before are answered stale (#438), then kept, failure and all (#476).
    let written = std::time::Instant::now();
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string("INSERT DATA { <urn:x> <urn:p> 1 }")
        .unwrap();
    let fresh = loop {
        let (status, _, all) = get(&format!("{base}/kg/tiles/facets/track"));
        assert_eq!(status, 200, "{all}");
        if all["stale"].is_null() {
            break all;
        }
        assert!(written.elapsed() < Duration::from_secs(60), "{all}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(
        written.elapsed() >= Duration::from_secs(1),
        "the write did not count the facet again"
    );
    assert!(
        fresh["facets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["key"] == "slow" && f["error"].is_string()),
        "{fresh}"
    );
    let (again, took) = facets();
    assert!(again["error"].is_string(), "{again}");
    assert!(took < Duration::from_millis(900), "{took:?}");
}

/// A facet that counted before a write and fails after it (#476): the counts of the data
/// before are answered, stale, only until the collection is counted on the new data, failed
/// facet and all, not for as long as the facet fails.
#[test]
fn counts_that_failed_after_a_write_are_not_answered_stale_for_ever() {
    let dir = tripletrail_testdir::tempdir("ogc-stale-failed");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:t0 a ex:Track ; ex:speed 0 ; geo:hasGeometry [ geo:asWKT \"POINT(4 50.8)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            timeout: Some(Duration::from_secs(1)),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Every feature joins all the triples five times over: at once on four triples, far
    // longer than a second on a hundred.
    let shapes = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key "track" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:speed ; tts:key "speed" ; tts:facet tts:Facet-Values ] ,
    [ sh:path ex:speed ; tts:key "slow" ; tts:facet tts:Facet-Values ;
      tts:select """$this ?p ?o . ?a ?b ?c . ?d ?e ?g . ?h ?i ?j . ?k ?l ?m . ?n ?q ?r .
        BIND(?o AS ?value)""" ] .
"#;
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let slow = |facets: &Value| {
        facets["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "slow")
            .unwrap()
            .clone()
    };
    let (status, _, before) = get(&format!("{base}/kg/tiles/facets/track"));
    assert_eq!(status, 200, "{before}");
    assert_eq!(before["features"], 1, "{before}");
    assert!(slow(&before)["error"].is_null(), "{before}");
    let mut more = String::from("INSERT DATA {\n");
    for i in 1..30 {
        more.push_str(&format!(
            "<http://example.com/t{i}> a <http://example.com/Track> ; <http://example.com/speed> {i} ; \
             <http://www.opengis.net/ont/geosparql#hasGeometry> <http://example.com/g{i}> . \
             <http://example.com/g{i}> <http://www.opengis.net/ont/geosparql#asWKT> \
             \"POINT(4.{i} 50.8)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n"
        ));
    }
    more.push('}');
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(&more)
        .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(60);
    let fresh = loop {
        let (status, _, facets) = get(&format!("{base}/kg/tiles/facets/track"));
        assert_eq!(status, 200, "{facets}");
        if facets["stale"].is_null() {
            break facets;
        }
        assert_eq!(facets["features"], 1, "{facets}");
        assert!(
            std::time::Instant::now() < until,
            "still the counts from before the write: {facets}"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(fresh["features"], 30, "{fresh}");
    assert!(slow(&fresh)["error"].is_string(), "{fresh}");
}

#[test]
fn a_filter_on_a_slow_computed_facet_is_capped_too() {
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
    let dir = tripletrail_testdir::tempdir("ogc-slowf");
    // No timeout of the server's own: only the computed facets' cap ends the count.
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key "track" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:speed ; tts:key "slow" ; tts:facet tts:Facet-Values ;
      tts:select """$this ?p ?o . ?a ?b ?c . ?d ?e ?g . ?h ?i ?j . ?k ?l ?m . ?n ?q ?r . ?s ?t ?u .
        BIND(?o AS ?value)""" ] .
"#;
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let started = std::time::Instant::now();
    let (status, _, body) = get(&format!("{base}/kg/tiles/facets/track?slow=1"));
    let took = started.elapsed();
    assert_eq!(status, 503, "{body}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    // A tile coloured by it too.
    let started = std::time::Instant::now();
    let (status, _) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?color.track=slow"));
    let took = started.elapsed();
    assert_eq!(status, 503);
    assert!(took < Duration::from_secs(20), "{took:?}");
}

#[test]
fn a_computed_facet_on_the_map() {
    let dir = tripletrail_testdir::tempdir("ogc-select");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:a a ex:Track ; ex:speed 200 ; geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n\
               ex:b a ex:Track ; ex:speed 100 ; geo:hasGeometry [ geo:asWKT \"POINT(4.4 50.8)\"^^geo:wktLiteral ] .\n\
               ex:c a ex:Track ; geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.8)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = r#"@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix tts: <http://w3id.org/tripletrail/shapes#> .
ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key "track" ;
  tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;
  sh:property [ sh:path ex:speed ; tts:key "speed" ; tts:facet tts:Facet-Range ] ,
    [ sh:path ex:speed ; tts:key "fast" ; tts:facet tts:Facet-Values ;
      tts:select """OPTIONAL { $this <http://example.com/speed> ?s }
        BIND(IF(!BOUND(?s), <http://example.com/NoData>,
          IF(?s >= 160, <http://example.com/Meets>, <http://example.com/DoesNotMeet>)) AS ?value)""" ] .
"#;
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let values = |query: &str| -> Value {
        let (status, _, facets) = get(&format!("{base}/kg/tiles/facets/track{query}"));
        assert_eq!(status, 200, "{facets}");
        facets
    };
    let all = values("");
    let fast = all["facets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "fast")
        .unwrap();
    let mut counted: Vec<(String, i64)> = fast["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["value"].as_str().unwrap().to_owned(),
                v["count"].as_i64().unwrap(),
            )
        })
        .collect();
    counted.sort();
    assert_eq!(
        counted,
        [
            ("http://example.com/DoesNotMeet".to_owned(), 1),
            ("http://example.com/Meets".to_owned(), 1),
            ("http://example.com/NoData".to_owned(), 1),
        ],
        "{all}"
    );
    // Filtered on, with another filter: the variables of the pattern meet nothing outside it.
    let met = values("?track.fast=http%3A%2F%2Fexample.com%2FMeets&track.speed.min=150");
    assert_eq!(met["features"], 1, "{met}");
    let none = values("?track.fast=http%3A%2F%2Fexample.com%2FMeets&track.speed.max=150");
    assert_eq!(none["features"], 0, "{none}");
    // A tile coloured by it.
    let tile = ureq::get(&format!("{base}/kg/tiles/all/0/0/0.mvt?color.track=fast"))
        .call()
        .unwrap();
    assert_eq!(tile.status(), 200);
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut tile.into_reader(), &mut bytes).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("http://example.com/Meets") && text.contains("http://example.com/NoData")
    );
    // The OGC API's features carry it by default, with the map's other facets (#356)...
    let (_, _, items) = get(&format!("{base}/kg/ogc/collections/track/items?f=json"));
    let properties = &items["features"][0]["properties"];
    assert!(properties.get("fast").is_some(), "{items}");
    assert_eq!(properties["speed"], 200, "{items}");
    // ... but it is no property of the shapes: not among all of them, nor a filter there.
    let (_, _, items) = get(&format!(
        "{base}/kg/ogc/collections/track/items?f=json&properties=*"
    ));
    let properties = &items["features"][0]["properties"];
    assert!(properties.get("fast").is_none(), "{items}");
    assert_eq!(properties["speed"], 200, "{items}");
}

/// Facets and tiles narrowed to a map area (`bbox`), to named graphs (`graph`) and to a text
/// (`q`), the same filters for both (#92).
#[test]
fn facets_and_tiles_by_area_graph_and_text() {
    let mut trig = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n",
    );
    // Stations 0-3 in Belgium (lon 4.x) in graph be, 4-5 in Norway (lon 10.x) in graph no.
    for i in 0..6 {
        let (graph, lon, name) = if i < 4 {
            (
                "be",
                4.0,
                [
                    "Bruxelles Midi",
                    "Gent Sint-Pieters",
                    "Brugge",
                    "Bruxelles Nord",
                ][i],
            )
        } else {
            ("no", 10.0, ["Oslo S", "Bergen"][i - 4])
        };
        let status = if i % 2 == 0 { "open" } else { "closed" };
        trig.push_str(&format!(
            "ex:{graph} {{ ex:s{i} a ex:Station ; ex:status ex:{status} ; rdfs:label \"{name}\" ;\n\
             \x20 geo:hasGeometry [ geo:asWKT \"POINT({} 50.8)\"^^geo:wktLiteral ] . }}\n",
            lon + f64::from(i as u32) / 10.0
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.set_union_default_graph(true);
    engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    let base = start(engine);
    let facets = |query: &str| get(&format!("{base}/kg/tiles/facets/Station{query}")).2;
    assert_eq!(facets("")["features"], 6);
    // The map area: Belgium's box keeps 0-3.
    let area = facets("?bbox=3,50,5,51");
    assert_eq!(area["features"], 4, "{area}");
    let status = |out: &Value| -> Vec<u64> {
        out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "status")
            .unwrap()["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["count"].as_u64().unwrap())
            .collect()
    };
    assert_eq!(status(&area), [2, 2]);
    // A named graph, or several.
    assert_eq!(
        facets("?graph=http%3A%2F%2Fexample.com%2Fno")["features"],
        2
    );
    assert_eq!(
        facets("?graph=http%3A%2F%2Fexample.com%2Fno&graph=http%3A%2F%2Fexample.com%2Fbe")["features"],
        6
    );
    assert_eq!(
        get(&format!(
            "{base}/kg/tiles/facets/Station?graph=not%20an%20iri"
        ))
        .0,
        400
    );
    assert_eq!(
        get(&format!("{base}/kg/tiles/facets/Station?bbox=1,2")).0,
        400
    );
    // A text: every word, the last as a prefix, accents and case aside.
    assert_eq!(facets("?q=bruxelles")["features"], 2);
    assert_eq!(facets("?q=BRUXELLES%20mi")["features"], 1);
    assert_eq!(
        facets("?q=bruxelles&status=http%3A%2F%2Fexample.com%2Fopen")["features"],
        1
    );
    // All three together, with a facet.
    assert_eq!(
        facets("?q=bruxelles&bbox=3,50,5,51&graph=http%3A%2F%2Fexample.com%2Fbe")["features"],
        2
    );
    assert_eq!(facets("?q=oslo&bbox=3,50,5,51")["features"], 0);
    // Tiles keep the same features, on the collection's tile and on `all`, each filter kept
    // apart in the cache.
    let (_, every) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt"));
    assert!(holds(&every, "http://example.com/s0") && holds(&every, "http://example.com/s5"));
    let (_, norway) = tile(&format!(
        "{base}/kg/tiles/Station/0/0/0.mvt?graph=http%3A%2F%2Fexample.com%2Fno"
    ));
    assert!(holds(&norway, "http://example.com/s4") && !holds(&norway, "http://example.com/s0"));
    let (_, gent) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?q=gent"));
    assert!(holds(&gent, "http://example.com/s1") && !holds(&gent, "http://example.com/s0"));
    let (_, area) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?bbox=9,50,12,51"));
    assert!(holds(&area, "http://example.com/s5") && !holds(&area, "http://example.com/s3"));
    let (_, again) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt"));
    assert_eq!(again, every);
}

/// Facets of several collections in one request (#92): each one's counts, and the facets they
/// share summed over them, under the same filters.
#[test]
fn facets_of_several_collections_at_once() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n",
    );
    // Four stations and six sections, both with a country and a length; stations a kind.
    for i in 0..4 {
        let country = if i < 3 { "BE" } else { "NL" };
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; ex:country ex:{country} ; ex:length {} ; ex:kind ex:halt ;\n\
             \x20 ex:opened \"2020-0{}-01\"^^xsd:date ;\n\
             \x20 geo:hasGeometry [ geo:asWKT \"POINT(4.{i} 50.8)\"^^geo:wktLiteral ] .\n",
            i * 10,
            i + 2
        ));
    }
    for i in 0..6 {
        let country = if i < 1 { "BE" } else { "NL" };
        ttl.push_str(&format!(
            "ex:l{i} a ex:Section ; ex:country ex:{country} ; ex:length {} ;\n\
             \x20 ex:opened \"2019-0{m}-01\"^^xsd:date ;\n\
             \x20 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.{i} 50.8, 4.{i} 50.9)\"^^geo:wktLiteral ] .\n",
            100 + i * 50,
            m = i + 1
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let facets = |query: &str| get(&format!("{base}/kg/tiles/facets?{query}")).2;
    let both = facets("collection=Station&collection=Section");
    assert_eq!(both["features"], 10, "{both}");
    let ids: Vec<&str> = both["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["collection"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["Station", "Section"]);
    assert_eq!(both["collections"][1]["features"], 6);
    let shared = |out: &Value, key: &str| -> Value {
        out["shared"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // Country: summed, most first.
    let country = shared(&both, "country");
    assert_eq!(
        country["values"],
        json!([
            { "value": "http://example.com/NL", "label": null, "count": 6 },
            { "value": "http://example.com/BE", "label": null, "count": 4 }
        ]),
        "{both}"
    );
    assert_eq!(country["collections"], json!(["Station", "Section"]));
    // Length: one span over both.
    let length = shared(&both, "length");
    assert_eq!(
        (
            length["min"].as_f64(),
            length["max"].as_f64(),
            length["count"].as_u64()
        ),
        (Some(0.0), Some(350.0), Some(10))
    );
    // The features with a number are summed too (#590).
    assert_eq!(length["withValue"], 10, "{both}");
    // Dates: one span over both, compared as dates (stations 2020-02..05, sections 2019-01..06).
    let opened = shared(&both, "opened");
    assert_eq!(
        (
            opened["min"].as_str(),
            opened["max"].as_str(),
            opened["count"].as_u64()
        ),
        (Some("2019-01-01"), Some("2020-05-01"), Some(10)),
        "{both}"
    );
    // A facet of one collection only is in its own answer, not shared.
    assert!(shared(&both, "kind").is_null());
    // A bare filter applies to every collection with that facet.
    let nl = facets("collection=Station&collection=Section&country=http%3A%2F%2Fexample.com%2FNL");
    assert_eq!(nl["features"], 6);
    // One collection's own filter, to it alone.
    let mixed = facets(
        "collection=Station&collection=Section&Section.country=http%3A%2F%2Fexample.com%2FBE",
    );
    assert_eq!(
        (
            mixed["collections"][0]["features"].as_u64(),
            mixed["collections"][1]["features"].as_u64()
        ),
        (Some(4), Some(1))
    );
    // And the scope filters (#92) too.
    assert_eq!(
        facets("collection=Station&collection=Section&bbox=4.05,50,4.15,51")["features"],
        2
    );
    assert_eq!(get(&format!("{base}/kg/tiles/facets")).0, 400);
    assert_eq!(
        get(&format!("{base}/kg/tiles/facets?collection=Nope")).0,
        404
    );
}

/// A set that shows only its own classes on the map (#92): `tts:hidesGenerated` keeps the
/// generated shapes it does not take over from the map, and from no other reader.
#[test]
fn a_set_can_hide_the_generated_shapes_from_the_map() {
    let dir = tripletrail_testdir::tempdir("ogc-hides-generated");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Station ; ex:name \"A\" ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:l1 a ex:Line ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1 1, 2 2)\"^^geo:wktLiteral ] .\n\
               ex:d1 a ex:Depot ; geo:hasGeometry [ geo:asWKT \"POINT(3 3)\"^^geo:wktLiteral ] .\n\
               ex:r1 a ex:Ref ; geo:hasGeometry [ geo:asWKT \"POINT(4 4)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let on_map = || -> Vec<String> {
        let style = get(&format!("{base}/kg/tiles/style.json")).2;
        let mut ids: Vec<String> = style["metadata"]["tripletrail:collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    let in_ogc = || -> Vec<String> {
        let page = get(&format!("{base}/kg/ogc/collections")).2;
        let mut ids: Vec<String> = page["collections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(on_map(), ["Depot", "Line", "Ref", "Station"]);
    // Its own shape for the stations, one refining the generated depots' shape, and the
    // generated lines and references only from the OGC API.
    let own = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
               @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
               <urn:my:stations> a sh:NodeShape ; sh:targetClass <http://example.com/Station> ;\n\
                 tts:key \"stations\" ; tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n\
               <urn:my:depots> a sh:NodeShape ; sh:targetClass <http://example.com/Depot> ;\n\
                 tts:refines true ; tts:color \"#112233\" .\n";
    let put = |text: &str| -> (u16, String) {
        match ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(text)
        {
            Ok(r) => (r.status(), r.into_string().unwrap()),
            Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    assert_eq!(put(own).0, 200);
    assert_eq!(on_map(), ["Depot", "stations"]);
    assert_eq!(in_ogc(), ["Depot", "Line", "Ref", "stations"]);
    // A pack may say it too; the own set is emptied first.
    ureq::delete(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .call()
        .unwrap();
    assert_eq!(on_map(), ["Depot", "Line", "Ref", "Station"]);
    let pack = json!({ "name": "p", "version": "1", "files": {
        "_set.ttl": "@prefix tts: <http://w3id.org/tripletrail/shapes#> . <urn:p> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .",
        "Station.ttl": "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix tts: <http://w3id.org/tripletrail/shapes#> . <urn:p:Station> a sh:NodeShape ; sh:targetClass <http://example.com/Station> ; tts:refines true ; tts:color \"#d62728\" ."
    } });
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/pack"))
        .set("Authorization", "Bearer t")
        .send_string(&pack.to_string())
        .unwrap();
    assert_eq!(r.status(), 200);
    // The map follows the pack at once, the refined stations alone.
    assert_eq!(on_map(), ["Station"]);
    assert_eq!(in_ogc(), ["Depot", "Line", "Ref", "Station"]);
    // Only readers are named.
    let wrong = own.replace("tts:Reader-Map", "tts:Map");
    let (code, body) = put(&wrong);
    assert_eq!(code, 422, "{body}");
    assert!(body.contains("is not a reader"), "{body}");
}

/// A set with `tts:mostSpecificOnly` (#448) files each instance under its most specific
/// collection only, by `rdfs:subClassOf` in the data and the shapes; mutual subclasses and
/// unrelated classes leave nothing out. The map's tiles and facets and the OGC API's items
/// agree on it.
#[test]
fn a_set_files_each_instance_under_its_most_specific_collection() {
    let dir = tripletrail_testdir::tempdir("ogc-most-specific");
    let point = |x: u32| format!("geo:hasGeometry [ geo:asWKT \"POINT({x} 1)\"^^geo:wktLiteral ]");
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         ex:Sub rdfs:subClassOf ex:Mid .\n\
         ex:A rdfs:subClassOf ex:B . ex:B rdfs:subClassOf ex:A .\n\
         ex:t1 a ex:Element, ex:Track ; {} .\n\
         ex:t2 a ex:Element ; {} .\n\
         ex:u1 a ex:Element, ex:Unrelated ; {} .\n\
         ex:s1 a ex:Element, ex:Sub ; {} .\n\
         ex:m1 a ex:A, ex:B ; {} .\n",
        point(1),
        point(2),
        point(3),
        point(4),
        point(5)
    );
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shape = |key: &str, class: &str| {
        format!(
            "<urn:my:{key}> a sh:NodeShape ; sh:targetClass ex:{class} ; tts:key \"{key}\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] .\n"
        )
    };
    let own = |on: bool| {
        let mut text = "@prefix ex: <http://example.com/> .\n\
                        @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                        @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                        @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                        ex:Track rdfs:subClassOf ex:Element .\n\
                        ex:Mid rdfs:subClassOf ex:Element .\n"
            .to_owned();
        text.push_str(&format!(
            "<urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map{} .\n",
            if on {
                " ; tts:mostSpecificOnly true"
            } else {
                ""
            }
        ));
        for (key, class) in [
            ("element", "Element"),
            ("track", "Track"),
            ("sub", "Sub"),
            ("unrelated", "Unrelated"),
            ("a", "A"),
            ("b", "B"),
        ] {
            text.push_str(&shape(key, class));
        }
        let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(&text)
            .unwrap();
        assert_eq!(r.status(), 200);
    };
    let keys = ["element", "track", "sub", "unrelated", "a", "b"];
    // Per collection: the features of its facets, of its OGC items, and those its tile holds.
    let counts = || -> Vec<(u64, u64, Vec<&str>)> {
        keys.iter()
            .map(|key| {
                let (status, _, facets) = get(&format!("{base}/kg/tiles/facets/{key}"));
                assert_eq!(status, 200, "{key}: {facets}");
                let (status, _, items) =
                    get(&format!("{base}/kg/ogc/collections/{key}/items?f=json"));
                assert_eq!(status, 200, "{key}: {items}");
                let (_, tile) = tile(&format!("{base}/kg/tiles/{key}/0/0/0.mvt"));
                let drawn: Vec<&str> = ["t1", "t2", "u1", "s1", "m1"]
                    .into_iter()
                    .filter(|f| holds(&tile, &format!("http://example.com/{f}")))
                    .collect();
                // The feature list (#447) lists what the facets count, and the tile draws.
                let (status, _, list) = get(&format!(
                    "{base}/kg/tiles/features?collection={key}&limit=500"
                ));
                assert_eq!(status, 200, "{key}: {list}");
                assert_eq!(list["total"], facets["features"], "{key}: {list}");
                let listed: Vec<String> = list["features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| {
                        f["iri"]
                            .as_str()
                            .unwrap()
                            .replace("http://example.com/", "")
                    })
                    .collect();
                let mut sorted = drawn.clone();
                sorted.sort_unstable();
                assert_eq!(listed, sorted, "{key}");
                // The REST API, GraphQL and the search builder (the Records page) list the
                // same records (#534).
                let short = |v: &Value| v.as_str().unwrap().replace("http://example.com/", "");
                let sort = |mut v: Vec<String>| {
                    v.sort_unstable();
                    v
                };
                let (status, _, rest) = get(&format!("{base}/kg/api/v1/{key}?limit=100"));
                assert_eq!(status, 200, "{key}: {rest}");
                let rest = sort(rest["@graph"].as_array().unwrap().iter().map(|r| short(&r["id"])).collect());
                assert_eq!(rest, sorted, "REST {key}");
                let many = format!("{key}s");
                let r = ureq::post(&format!("{base}/kg/graphql"))
                    .set("Content-Type", "application/json")
                    .send_string(
                        &json!({ "query": format!("{{ {many}(first: 100) {{ nodes {{ id }} }} }}") })
                            .to_string(),
                    )
                    .unwrap();
                let answer: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
                assert!(answer["errors"].is_null(), "{key}: {answer}");
                let graphql = sort(answer["data"][&many]["nodes"].as_array().unwrap().iter().map(|n| short(&n["id"])).collect());
                assert_eq!(graphql, sorted, "GraphQL {key}");
                let m = json!({ "class": key, "where": [] }).to_string();
                let r = ureq::get(&format!("{base}/kg/search/results")).query("m", &m).call().unwrap();
                let found: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
                let search = sort(found["rows"].as_array().unwrap().iter().map(|r| short(&r["iri"])).collect());
                assert_eq!(search, sorted, "search {key}");
                (
                    facets["features"].as_u64().unwrap(),
                    items["numberMatched"].as_u64().unwrap(),
                    drawn,
                )
            })
            .collect()
    };
    // Without it, every instance of a class is in its collection.
    own(false);
    let off = counts();
    assert_eq!(
        off,
        [
            (4, 4, vec!["t1", "t2", "u1", "s1"]),
            (1, 1, vec!["t1"]),
            (1, 1, vec!["s1"]),
            (1, 1, vec!["u1"]),
            (1, 1, vec!["m1"]),
            (1, 1, vec!["m1"]),
        ]
    );
    let element_item = format!(
        "{base}/kg/ogc/collections/element/items/{}?f=json",
        "http%3A%2F%2Fexample.com%2Ft1"
    );
    assert_eq!(get(&element_item).0, 200);
    let element_record = format!("{base}/kg/api/v1/element/http%3A%2F%2Fexample.com%2Ft1");
    assert_eq!(get(&element_record).0, 200);
    // With it, a track is in `track` only, and so is an instance of a class below one through
    // a class with no collection (ex:Sub in the data, ex:Mid in the shapes); the instance of
    // two unrelated classes and that of mutual subclasses stay in both.
    own(true);
    assert_eq!(
        counts(),
        [
            (2, 2, vec!["t2", "u1"]),
            (1, 1, vec!["t1"]),
            (1, 1, vec!["s1"]),
            (1, 1, vec!["u1"]),
            (1, 1, vec!["m1"]),
            (1, 1, vec!["m1"]),
        ]
    );
    assert_eq!(get(&element_item).0, 404);
    assert_eq!(get(&element_record).0, 404);
    // Nor written through it: POST and PUT would write onto the track's record (#534).
    let write = |method: &str, url: &str| -> (u16, String) {
        match ureq::request(method, url)
            .set("Content-Type", "application/json")
            .send_string(r#"{"id": "http://example.com/t1"}"#)
        {
            Ok(r) => (r.status(), r.into_string().unwrap()),
            Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    };
    let (status, body) = write("POST", &format!("{base}/kg/api/v1/element"));
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("is a record of track"), "{body}");
    assert_eq!(write("PUT", &element_record).0, 409);
    assert_eq!(write("PATCH", &element_record).0, 404);
    assert_eq!(write("DELETE", &element_record).0, 404);
    let all = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt")).1;
    assert!(holds(&all, "http://example.com/t1") && holds(&all, "http://example.com/s1"));
    // Off again: every answer as before.
    own(false);
    assert_eq!(counts(), off);
    // Only on the set.
    let wrong = "@prefix ex: <http://example.com/> .\n\
                 @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                 @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                 <urn:my:x> a sh:NodeShape ; sh:targetClass ex:Element ; tts:mostSpecificOnly true .\n";
    match ureq::put(&format!("{base}/$/datasets/kg/shapes/files/wrong.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(wrong)
    {
        Err(ureq::Error::Status(422, r)) => {
            let body = r.into_string().unwrap();
            assert!(body.contains("goes on the tts:ShapeSet"), "{body}");
        }
        other => panic!("expected a 422, got {other:?}"),
    }
}

/// The legend of a map coloured by a range (#92): each colour class with the features drawn
/// in it under the filters, by each feature's highest number, as the tiles colour them.
#[test]
fn legend_counts_of_a_map_coloured_by_a_range() {
    let dir = tripletrail_testdir::tempdir("ogc-legend");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:l1 a ex:Line ; ex:speed 50 ; ex:len 10 ; geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n\
               ex:l2 a ex:Line ; ex:speed 100 ; ex:len 120 ; geo:hasGeometry [ geo:asWKT \"POINT(2 2)\"^^geo:wktLiteral ] .\n\
               ex:l3 a ex:Line ; ex:speed 120 ; ex:len 250 ; geo:hasGeometry [ geo:asWKT \"POINT(3 3)\"^^geo:wktLiteral ] .\n\
               ex:l4 a ex:Line ; ex:speed 200 ; ex:len 350 ; geo:hasGeometry [ geo:asWKT \"POINT(4 4)\"^^geo:wktLiteral ] .\n\
               ex:l5 a ex:Line ; ex:speed 80, 150 ; ex:len 200 ; geo:hasGeometry [ geo:asWKT \"POINT(5 5)\"^^geo:wktLiteral ] .\n\
               ex:l6 a ex:Line ; ex:len 0 ; geo:hasGeometry [ geo:asWKT \"POINT(6 6)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:LineShape a sh:NodeShape ; sh:targetClass ex:Line ; tts:key \"line\" ;\n\
                    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
                    sh:property [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ;\n\
                        tts:colorClasses ( [ tts:upTo 100 ; rdfs:label \"slow\" ] [ rdfs:label \"fast\" ] ) ] ,\n\
                      [ sh:path ex:len ; tts:key \"len\" ; tts:facet tts:Facet-Range ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Line.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let facet = |query: &str, key: &str| -> Value {
        let (status, _, out) = get(&format!("{base}/kg/tiles/facets/line?{query}"));
        assert_eq!(status, 200, "{query}: {out}");
        out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .cloned()
            .unwrap()
    };
    // Not coloured by it: the shape's classes, with the features in each under the other
    // facets' filters (#590).
    assert_eq!(
        facet("", "speed")["classes"],
        json!([{ "upTo": 100.0, "label": "slow", "count": 2 }, { "upTo": null, "label": "fast", "count": 3 }])
    );
    // Coloured by it: l5 is fast by its 150; l6, with no speed, is in no class.
    assert_eq!(
        facet("color=speed", "speed")["classes"],
        json!([
            { "upTo": 100.0, "label": "slow", "count": 2 },
            { "upTo": null, "label": "fast", "count": 3 },
        ])
    );
    // Under the filters, its own too.
    assert_eq!(
        facet("color=speed&speed.min=110", "speed")["classes"],
        json!([
            { "upTo": 100.0, "label": "slow", "count": 0 },
            { "upTo": null, "label": "fast", "count": 3 },
        ])
    );
    assert_eq!(
        facet("color=speed&len.max=150", "speed")["classes"],
        json!([
            { "upTo": 100.0, "label": "slow", "count": 2 },
            { "upTo": null, "label": "fast", "count": 0 },
        ])
    );
    // Without classes in its shape, five of one round width over its values, as the map
    // draws them: 0 to 350 in steps of 100.
    assert_eq!(
        facet("color=len", "len")["classes"],
        json!([
            { "upTo": 100.0, "label": null, "count": 2 },
            { "upTo": 200.0, "label": null, "count": 2 },
            { "upTo": 300.0, "label": null, "count": 1 },
            { "upTo": null, "label": null, "count": 1 },
        ])
    );
}

/// The map's spatial filter (#33): `area` (WKT or the IRI of a resource with a geometry),
/// `rel` and `dist`, the same for the facets, the tiles and the OGC API's items.
#[test]
fn facets_tiles_and_items_by_a_spatial_relation_to_an_area() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:zone a ex:Zone ; geo:hasGeometry [ geo:asWKT \
           \"POLYGON((3.95 50.7, 4.15 50.7, 4.15 50.9, 3.95 50.9, 3.95 50.7))\"^^geo:wktLiteral ] .\n\
         ex:nowhere a ex:Zone .\n",
    );
    // Stations 0-3 at longitudes 4.0 to 4.3 (0.1° is about 7 km there), 4-5 in Norway.
    for (i, lon) in [4.0, 4.1, 4.2, 4.3, 10.4, 10.5].iter().enumerate() {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; \
             geo:hasGeometry [ geo:asWKT \"POINT({lon} 50.8)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let zone = "POLYGON((3.95%2050.7,%204.15%2050.7,%204.15%2050.9,%203.95%2050.9,%203.95%2050.7))";
    let count = |query: &str| {
        let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Station?{query}"));
        assert_eq!(code, 200, "{query}: {out}");
        out["features"].as_u64().unwrap()
    };
    assert_eq!(count(""), 6);
    assert_eq!(count(&format!("area={zone}")), 2);
    assert_eq!(count(&format!("area={zone}&rel=intersects")), 2);
    assert_eq!(count(&format!("area={zone}&rel=within")), 2);
    assert_eq!(count(&format!("area={zone}&rel=contains")), 0);
    assert_eq!(count(&format!("area={zone}&rel=touches")), 0);
    assert_eq!(count(&format!("area={zone}&rel=disjoint")), 4);
    // The zone by its IRI: its geometry, read through geo:hasGeometry.
    assert_eq!(count("area=http%3A%2F%2Fexample.com%2Fzone&rel=within"), 2);
    // Within a distance of a point: s1 is about 7 km from s0, s2 about 14 km.
    let point = "POINT(4.0%2050.8)";
    assert_eq!(count(&format!("area={point}&rel=dwithin&dist=5000")), 1);
    assert_eq!(count(&format!("area={point}&rel=dwithin&dist=8000")), 2);
    assert_eq!(count(&format!("area={point}&rel=dwithin&dist=15000")), 3);
    // A CRS of its own, as a wktLiteral names it: EPSG:4326 is latitude first.
    let epsg =
        "%3Chttp%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FEPSG%2F0%2F4326%3E%20POINT(50.8%204.0)";
    assert_eq!(count(&format!("area={epsg}&rel=dwithin&dist=5000")), 1);
    // With another filter: the area and the box together.
    assert_eq!(
        count(&format!("area={zone}&rel=disjoint&bbox=3,50,5,51")),
        2
    );
    // Mistakes are 400s, with the reason.
    for (query, reason) in [
        (format!("area={zone}&rel=near"), "rel=near"),
        (format!("area={zone}&dist=10"), "only with rel=dwithin"),
        (format!("area={point}&rel=dwithin"), "needs a dist"),
        (format!("area={point}&rel=dwithin&dist=-1"), "metres"),
        ("area=POLYGON((1%202".to_owned(), "not a WKT geometry"),
        ("rel=within".to_owned(), "need an area"),
        (
            "area=http%3A%2F%2Fexample.com%2Fnowhere".to_owned(),
            "no geometry",
        ),
    ] {
        let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Station?{query}"));
        assert_eq!(code, 400, "{query}");
        assert!(out.as_str().unwrap().contains(reason), "{query}: {out}");
    }
    // A tile with the filter draws only what it keeps.
    let (code, all) = tile(&format!("{base}/kg/tiles/Station/0/0/0.mvt"));
    assert_eq!(code, 200);
    let (code, near) = tile(&format!(
        "{base}/kg/tiles/Station/0/0/0.mvt?area={point}&rel=dwithin&dist=8000"
    ));
    assert_eq!(code, 200);
    assert!(holds(&all, "http://example.com/s5"));
    assert!(holds(&near, "http://example.com/s1"));
    assert!(!holds(&near, "http://example.com/s2"));
    // The OGC API's items take the same parameters.
    let (code, _, page) = get(&format!(
        "{base}/kg/ogc/collections/Station/items?area={zone}&rel=disjoint"
    ));
    assert_eq!(code, 200, "{page}");
    assert_eq!(page["numberReturned"], 4);
}

/// A box over most of the world, as a zoomed-out map draws it, holds everything in it, also for
/// a distance to it, where the same polygon in a query goes the short way round (#2348).
#[test]
fn boxes_over_most_of_the_world_are_as_drawn() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for (i, lon) in [-175, -60, 4, 100, 175].iter().enumerate() {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; \
             geo:hasGeometry [ geo:asWKT \"POINT({lon} 50.8)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    for (west, east, inside) in [(-170, 170, 3), (-180, 180, 5)] {
        let bbox = format!("bbox={west},-85,{east},85");
        let area = format!(
            "area=POLYGON(({west}%20-85,{east}%20-85,{east}%2085,{west}%2085,{west}%20-85))"
        );
        for (query, expected) in [
            (bbox, inside),
            (area.clone(), inside),
            (format!("{area}&rel=within"), inside),
            (format!("{area}&rel=disjoint"), 5 - inside),
            (format!("{area}&rel=dwithin&dist=0"), inside),
            (format!("{area}&rel=dwithin&dist=1000"), inside),
        ] {
            let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Station?{query}"));
            assert_eq!(code, 200, "{query}: {out}");
            assert_eq!(out["features"], expected, "facets, {query}");
            let (code, _, out) = get(&format!("{base}/kg/ogc/collections/Station/items?{query}"));
            assert_eq!(code, 200, "{query}: {out}");
            assert_eq!(out["numberReturned"], expected, "items, {query}");
            let (code, all) = tile(&format!("{base}/kg/tiles/Station/0/0/0.mvt?{query}"));
            assert_eq!(code, 200, "{query}");
            if !query.starts_with("bbox") {
                let drawn = (0..5).filter(|i| holds(&all, &format!("http://example.com/s{i}")));
                assert_eq!(drawn.count(), expected, "tile, {query}");
            }
        }
        for rel in ["within", "intersects"] {
            let model = serde_json::json!({
                "class": "Station",
                "area": { "geometry": [west, -85, east, 85], "rel": rel },
            });
            let model: String = model
                .to_string()
                .bytes()
                .map(|b| format!("%{b:02X}"))
                .collect();
            let (code, _, out) = get(&format!("{base}/kg/search/results?m={model}"));
            assert_eq!(code, 200, "{out}");
            assert_eq!(out["count"], inside, "search, {rel}: {out}");
        }
    }
}

/// Select by location (#33): `area=layer:{id}`, the features of another collection, with that
/// collection's own filters, as the area.
#[test]
fn select_by_location_takes_another_layers_features() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:west a ex:Zone ; ex:kind \"west\" ; geo:hasGeometry [ geo:asWKT \
           \"POLYGON((3.95 50.7, 4.15 50.7, 4.15 50.9, 3.95 50.9, 3.95 50.7))\"^^geo:wktLiteral ] .\n\
         ex:north a ex:Zone ; ex:kind \"north\" ; geo:hasGeometry [ geo:asWKT \
           \"POLYGON((10 50, 11 50, 11 51, 10 51, 10 50))\"^^geo:wktLiteral ] .\n",
    );
    // Stations 0-3 at longitudes 4.0 to 4.3 (0.1° is about 7 km there), 4-5 further east.
    for (i, lon) in [4.0, 4.1, 4.2, 4.3, 10.4, 10.5].iter().enumerate() {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; \
             geo:hasGeometry [ geo:asWKT \"POINT({lon} 50.8)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let count = |query: &str| {
        let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Station?{query}"));
        assert_eq!(code, 200, "{query}: {out}");
        out["features"].as_u64().unwrap()
    };
    assert_eq!(count("area=layer:Zone"), 4);
    // The zones as their own filters keep them; a bare filter is the stations' own.
    assert_eq!(count("area=layer:Zone&Zone.kind.text=west"), 2);
    assert_eq!(count("area=layer:Zone&Zone.kind.text=north"), 2);
    assert_eq!(count("area=layer:Zone&Zone.kind.text=west&rel=disjoint"), 4);
    // A layer as its own area: the other features, never a feature itself.
    assert_eq!(count("area=layer:Station&rel=dwithin&dist=5000"), 0);
    assert_eq!(count("area=layer:Station&rel=dwithin&dist=8000"), 6);
    let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Station?area=layer:Nope"));
    assert_eq!(code, 400);
    assert!(out.as_str().unwrap().contains("no such layer"), "{out}");
    // A tile, and the OGC API's items, which take the other layer's filters too.
    let (code, north) = tile(&format!(
        "{base}/kg/tiles/Station/0/0/0.mvt?area=layer:Zone&Zone.kind.text=north"
    ));
    assert_eq!(code, 200);
    assert!(holds(&north, "http://example.com/s5"));
    assert!(!holds(&north, "http://example.com/s0"));
    let (code, _, page) = get(&format!(
        "{base}/kg/ogc/collections/Station/items?area=layer:Zone&Zone.kind.text=west"
    ));
    assert_eq!(code, 200, "{page}");
    assert_eq!(page["numberReturned"], 2);
    let (code, _, _) = get(&format!(
        "{base}/kg/ogc/collections/Station/items?area=layer:Zone&Zone.nope=1"
    ));
    assert_eq!(code, 400);
}

/// `area=layer:{id}` over thousands of features on each side (#877): answered by joining the
/// two layers' boxes, not by testing every pair of geometries (3,600 × 1,800 pairs here, which
/// took minutes), with the count the distances give.
#[test]
fn select_by_location_joins_large_layers_by_their_boxes() {
    let dir = tripletrail_testdir::tempdir("ogc-layer-join");
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    // Sites on a grid 0.01° apart (about 700 m east-west and 1.1 km north-south at 50° N),
    // and a mast 0.001° (111 m) north of every other site: within 500 m of that site only.
    // Half of each reach their geometry through a reference, as RINF's do.
    let mut near = 0;
    for i in 0..60 {
        for j in 0..60 {
            let (lon, lat) = (4.0 + 0.01 * f64::from(i), 50.0 + 0.01 * f64::from(j));
            let (via, end) = if j % 2 == 0 {
                ("ex:netReference [ geo:hasGeometry", "]")
            } else {
                ("geo:hasGeometry", "")
            };
            ttl.push_str(&format!(
                "ex:s{i}_{j} a ex:Site ; {via} [ geo:asWKT \"POINT({lon} {lat})\"^^geo:wktLiteral ] {end} .\n"
            ));
            if (i + j) % 2 == 0 {
                near += 1;
                ttl.push_str(&format!(
                    "ex:m{i}_{j} a ex:Mast ; {via} [ geo:asWKT \"POINT({lon} {})\"^^geo:wktLiteral ] {end} .\n",
                    lat + 0.001
                ));
            }
        }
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
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Geometry paths with alternatives, as a shape pack writes them.
    for class in ["Site", "Mast"] {
        let shape = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:{class}Shape a sh:NodeShape ; sh:targetClass ex:{class} ; tts:key \"{class}\" ;\n\
               tts:geometry [ sh:order 0 ; sh:path [ sh:alternativePath (\n\
                 ( ex:netReference geo:hasGeometry geo:asWKT ) ( geo:hasGeometry geo:asWKT ) ) ] ] .\n"
        );
        ureq::put(&format!("{base}/$/datasets/kg/shapes/files/{class}.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(&shape)
            .unwrap();
    }
    let count = |query: &str| {
        let started = std::time::Instant::now();
        let (code, _, out) = get(&format!("{base}/kg/tiles/facets/Site?{query}"));
        assert_eq!(code, 200, "{query}: {out}");
        (out["features"].as_u64().unwrap(), started.elapsed())
    };
    assert_eq!(count("").0, 3600);
    let (n, took) = count("area=layer:Mast&rel=dwithin&dist=500");
    assert_eq!(n, near);
    // Testing every pair took minutes in a debug build; the join takes about a second.
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    assert_eq!(count("area=layer:Mast&rel=dwithin&dist=50").0, 0);
    assert_eq!(count("area=layer:Mast&rel=disjoint").0, 3600);
    // The same join again is kept, for the store's version.
    assert_eq!(count("area=layer:Mast&rel=dwithin&dist=500").0, near);
    // From the other side: each mast is within 500 m of its site.
    let (code, _, out) = get(&format!(
        "{base}/kg/tiles/facets/Mast?area=layer:Site&rel=dwithin&dist=500"
    ));
    assert_eq!(code, 200, "{out}");
    assert_eq!(out["features"].as_u64().unwrap(), near);
}

/// A join of layers whose boxes all meet, while their features do not, ends at the request's
/// timeout with `503`, as the SPARQL join did: long parallel features, such as tracks beside
/// tracks, test every pair.
#[test]
fn select_by_location_join_ends_at_the_timeout() {
    let dir = tripletrail_testdir::tempdir("ogc-layer-join-timeout");
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    // Diagonal lines half a degree long, side by side: each box meets every other box.
    for i in 0..4000 {
        let x = 4.0 + 0.00001 * f64::from(i);
        for (class, dx) in [("Site", 0.0), ("Mast", 0.000005)] {
            let x = x + dx;
            ttl.push_str(&format!(
                "ex:{class}{i} a ex:{class} ; geo:hasGeometry [ geo:asWKT \"LINESTRING({x} 50, {} 50.5)\"^^geo:wktLiteral ] .\n",
                x + 0.5
            ));
        }
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            location: Some(dir.join("data")),
            timeout: Some(Duration::from_secs(2)),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let started = std::time::Instant::now();
    let (code, _, out) = get(&format!(
        "{base}/kg/tiles/facets/Site?area=layer:Mast&rel=intersects"
    ));
    let took = started.elapsed();
    assert_eq!(code, 503, "{out}");
    // 16 million exact tests take minutes; the deadline is looked at every thousand.
    assert!(took < Duration::from_secs(30), "{took:?}");
}

/// A tile with `area=layer:{id}` gives each feature the same answer as the items, in every
/// tile it crosses: a road a degree long crosses a link drawn between two points
/// (`tts:lineBetween`) in one place only, far outside most of the tiles that draw the road.
#[test]
fn select_by_location_answers_a_long_feature_alike_in_every_tile() {
    let dir = tripletrail_testdir::tempdir("ogc-layer-long");
    let ttl = "@prefix ex: <http://example.org/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:p1 a ex:Point ; geo:asWKT \"POINT(10.5 50.0)\"^^geo:wktLiteral .\n\
               ex:p2 a ex:Point ; geo:asWKT \"POINT(10.5 50.1)\"^^geo:wktLiteral .\n\
               ex:link1 a ex:Link ; ex:from ex:p1 ; ex:to ex:p2 .\n\
               ex:road1 a ex:Road ; geo:asWKT \"LINESTRING(10.0 50.05, 11.0 50.05)\"^^geo:wktLiteral .\n\
               ex:road2 a ex:Road ; geo:asWKT \"LINESTRING(10.0 50.3, 11.0 50.3)\"^^geo:wktLiteral .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let link = "@prefix ex: <http://example.org/> .\n\
                @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                ex:LinkShape a sh:NodeShape ; sh:targetClass ex:Link ; tts:key \"link\" ;\n\
                  tts:geometry [ sh:order 0 ; sh:path ( geo:hasGeometry geo:asWKT ) ] ,\n\
                    [ sh:order 1 ; tts:lineBetween ( ( ex:from geo:asWKT ) ( ex:to geo:asWKT ) ) ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Link.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(link)
        .unwrap();
    let (code, _, page) = get(&format!(
        "{base}/kg/ogc/collections/Road/items?area=layer:link&f=json"
    ));
    assert_eq!(code, 200, "{page}");
    assert_eq!(page["numberReturned"], 1, "{page}");
    assert!(
        page["features"][0]["id"]
            .as_str()
            .unwrap()
            .ends_with("road1")
    );
    // The tiles along road1, from its west end to its east end, at two zooms.
    for z in [12u32, 14] {
        let n = f64::from(1u32 << z);
        let y =
            ((1.0 - 50.05f64.to_radians().tan().asinh() / std::f64::consts::PI) / 2.0 * n) as u32;
        for lon in [10.1, 10.3, 10.5, 10.7, 10.95] {
            let x = ((lon + 180.0) / 360.0 * n) as u32;
            let at = format!("{base}/kg/tiles/Road/{z}/{x}/{y}.mvt?area=layer:link");
            let (code, near) = tile(&at);
            assert_eq!(code, 200, "{at}");
            assert!(holds(&near, "http://example.org/road1"), "{at}");
            let (code, outside) = tile(&format!("{at}&rel=disjoint"));
            assert_eq!(code, 200, "{at}&rel=disjoint");
            assert!(
                !holds(&outside, "http://example.org/road1"),
                "{at}&rel=disjoint"
            );
        }
    }
}

/// `area=layer:{id}&rel=disjoint` works out the matching features once, not once per feature
/// of a tile or a page: on 2,500 stations and 400 zones a tile and a page of items answer well
/// inside the server's timeout (per feature, they took minutes).
#[test]
fn select_by_location_outside_a_layer_is_one_join() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..50 {
        for j in 0..50 {
            let (lon, lat) = (4.0 + f64::from(i) * 0.01, 50.0 + f64::from(j) * 0.01);
            ttl.push_str(&format!(
                "ex:s{i}_{j} a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT({lon} {lat})\"^^geo:wktLiteral ] .\n"
            ));
        }
    }
    for i in 0..20 {
        for j in 0..20 {
            // Around station s{2i}_{2j}.
            let (lon, lat) = (4.0 + f64::from(i) * 0.02, 50.0 + f64::from(j) * 0.02);
            let (w, s, e, n) = (lon - 0.002, lat - 0.002, lon + 0.002, lat + 0.002);
            ttl.push_str(&format!(
                "ex:z{i}_{j} a ex:Zone ; geo:hasGeometry [ geo:asWKT \
                 \"POLYGON(({w} {s}, {e} {s}, {e} {n}, {w} {n}, {w} {s}))\"^^geo:wktLiteral ] .\n"
            ));
        }
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            timeout: Some(Duration::from_secs(20)),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Each zone holds one station.
    let (code, _, counts) = get(&format!(
        "{base}/kg/tiles/facets/Station?area=layer:Zone&rel=disjoint"
    ));
    assert_eq!(code, 200, "{counts}");
    assert_eq!(counts["features"], 2500 - 400);
    let (code, outside) = tile(&format!(
        "{base}/kg/tiles/Station/8/130/86.mvt?area=layer:Zone&rel=disjoint"
    ));
    assert_eq!(code, 200);
    assert!(!shows(&outside, "http://example.com/s0_0"));
    assert!(shows(&outside, "http://example.com/s1_0"));
    let (code, _, page) = get(&format!(
        "{base}/kg/ogc/collections/Station/items?area=layer:Zone&rel=disjoint&limit=1000"
    ));
    assert_eq!(code, 200, "{page}");
    assert_eq!(page["numberReturned"], 1000);
}

/// Facets of parts rolled up to their parent (#248): a section of line matches, counts and is
/// coloured by its tracks' facets that it lacks, through `tts:rollsUpTo` on the tracks' shape.
#[test]
fn part_facets_roll_up_to_the_parent() {
    let dir = tripletrail_testdir::tempdir("ogc-rollup");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Section ; ex:name \"S1\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1 1, 2 2)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Section ; ex:name \"S2\" ; geo:hasGeometry [ geo:asWKT \"LINESTRING(3 3, 4 4)\"^^geo:wktLiteral ] .\n\
               ex:t1 a ex:Track ; ex:isPartOf ex:s1 ; ex:etcs \"2\" ; ex:speed 160 ; ex:name \"T1\" .\n\
               ex:t2 a ex:Track ; ex:isPartOf ex:s1 ; ex:etcs \"1\" ; ex:speed 100 ; ex:name \"T2\" .\n\
               ex:t3 a ex:Track ; ex:isPartOf ex:s2 ; ex:etcs \"1\" ; ex:speed 80 ; ex:name \"T3\" .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:SectionShape a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"section\" ;\n\
                    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
                    sh:property [ sh:path ex:name ; tts:key \"name\" ; tts:facet tts:Facet-Text ] .\n\
                  ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
                    tts:geometry [ sh:path ( ex:isPartOf geo:hasGeometry geo:asWKT ) ] ;\n\
                    tts:rollsUpTo [ sh:path ex:isPartOf ; sh:class ex:Section ] ;\n\
                    sh:property [ sh:path ex:etcs ; tts:key \"etcs\" ; tts:facet tts:Facet-Values ] ,\n\
                      [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] ,\n\
                      [ sh:path ex:name ; tts:key \"name\" ; tts:facet tts:Facet-Text ] .\n";
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rail.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    assert_eq!(r.status(), 200);
    let facets = |query: &str| {
        let (status, _, out) = get(&format!("{base}/kg/tiles/facets/section{query}"));
        assert_eq!(status, 200, "{query}: {out}");
        out
    };
    let facet = |out: &Value, key: &str| -> Value {
        out["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let all = facets("");
    assert_eq!(all["features"], 2, "{all}");
    // Each section counts once per value of its tracks: s1 has "1" and "2", s2 "1".
    let counts: Vec<(String, u64)> = facet(&all, "etcs")["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["value"].as_str().unwrap().to_owned(),
                v["count"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(counts, [("1".to_owned(), 2), ("2".to_owned(), 1)], "{all}");
    // Its own facet of the same key stays its own: the section's name, not its tracks'.
    assert_eq!(facets("?name.text=t1")["features"], 0);
    assert_eq!(facets("?name.text=s1")["features"], 1);
    // A plain filter keeps the sections with a matching track.
    assert_eq!(facets("?etcs=2")["features"], 1);
    assert_eq!(facets("?speed.min=90")["features"], 1);
    let (_, tile2) = tile(&format!("{base}/kg/tiles/section/0/0/0.mvt?etcs=2"));
    assert!(holds(&tile2, "http://example.com/s1") && !holds(&tile2, "http://example.com/s2"));
    // A filter scoped to the tracks leaves the sections alone.
    let scoped = get(&format!(
        "{base}/kg/tiles/facets?collection=section&collection=track&track.etcs=2"
    ))
    .2;
    assert_eq!(scoped["collections"][0]["features"], 2, "{scoped}");
    assert_eq!(scoped["collections"][1]["features"], 1, "{scoped}");
    // Coloured by speed: each section by its fastest track (s1 160, s2 80).
    let speed = facet(&facets("?color=speed"), "speed");
    let total: u64 = speed["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["count"].as_u64().unwrap())
        .sum();
    assert_eq!(total, 2, "{speed}");
    assert_eq!(
        (speed["min"].as_f64(), speed["max"].as_f64()),
        (Some(80.0), Some(160.0)),
        "{speed}"
    );
    // Only the map reads it: the OGC API's sections have no etcs.
    let queryables = get(&format!("{base}/kg/ogc/collections/section/queryables")).2;
    assert!(
        queryables["properties"].get("etcs").is_none(),
        "{queryables}"
    );
    // The term needs a path and a class.
    let wrong = shapes.replace(
        "tts:rollsUpTo [ sh:path ex:isPartOf ; sh:class ex:Section ]",
        "tts:rollsUpTo ex:Section",
    );
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rail.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&wrong);
    match r {
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap();
            assert_eq!(code, 422, "{body}");
            assert!(body.contains("tts:rollsUpTo"), "{body}");
        }
        other => panic!("{other:?}"),
    }
}

/// The map's labels (#260): a facet value's label in the reader's language (`lang`, else the
/// browser's `Accept-Language`), else English, else one without a language, else any; and
/// without what the shapes' `tts:labelStrip` matches, in facets and search alike.
#[test]
fn map_labels_follow_the_language_and_the_label_strip() {
    let dir = tripletrail_testdir::tempdir("ogc-labels");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
               @prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n\
               ex:DEU skos:prefLabel \"ألمانيا\"@ar , \"Germany\"@en , \"Allemagne\"@fr , \"Deutschland\"@de .\n\
               ex:BEL skos:prefLabel \"بلجيكا\"@ar , \"Belgien\"@de .\n\
               ex:LUX skos:prefLabel \"Luxembourg\" , \"لوكسمبورغ\"@ar .\n\
               ex:s1 a ex:Station ; ex:country ex:DEU ; rdfs:label \"Köln Hbf (from 2022-12-11 until 2078-12-31)\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(6.95 50.94)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; ex:country ex:BEL ; rdfs:label \"Bruxelles-Ouest | Brussel-West (from 2022-12-11 until 2078-12-31)\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(4.32 50.85)\"^^geo:wktLiteral ] .\n\
               ex:s3 a ex:Station ; ex:country ex:LUX ; rdfs:label \"Luxembourg\" ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(6.13 49.6)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let own = format!(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <urn:my:stations> a sh:NodeShape ; sh:targetClass <http://example.com/Station> ;\n\
           tts:key \"station\" ; tts:labelStrip {:?} ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path <http://example.com/country> ; tts:key \"country\" ;\n\
             tts:facet tts:Facet-Values ] .\n",
        tripletrail::shapes::VALIDITY
    );
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&own)
        .unwrap();
    let countries = |query: &str, accept: Option<&str>| -> Vec<(String, String)> {
        let mut request = ureq::get(&format!("{base}/kg/tiles/facets/station{query}"));
        if let Some(accept) = accept {
            request = request.set("Accept-Language", accept);
        }
        let out: Value =
            serde_json::from_str(&request.call().unwrap().into_string().unwrap()).unwrap();
        let mut values: Vec<(String, String)> = out["facets"][0]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["value"]
                        .as_str()
                        .unwrap()
                        .replace("http://example.com/", ""),
                    v["label"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        values.sort();
        values
    };
    let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
        p.iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    };
    // English by default; a label without a language before another language.
    assert_eq!(
        countries("", None),
        pairs(&[
            ("BEL", "Belgien"),
            ("DEU", "Germany"),
            ("LUX", "Luxembourg")
        ])
    );
    // The browser's language, then English; `lang` before the browser's.
    assert_eq!(
        countries("", Some("fr-BE,fr;q=0.9,en;q=0.8")),
        pairs(&[
            ("BEL", "Belgien"),
            ("DEU", "Allemagne"),
            ("LUX", "Luxembourg")
        ])
    );
    assert_eq!(
        countries("?lang=de", Some("fr")),
        pairs(&[
            ("BEL", "Belgien"),
            ("DEU", "Deutschland"),
            ("LUX", "Luxembourg")
        ])
    );
    // The labels kept for the data version follow a write (and a language asked again).
    assert_eq!(
        countries("?lang=nl", None)[1],
        ("DEU".to_owned(), "Germany".to_owned())
    );
    ureq::post(&format!("{base}/kg/update"))
        .set("Authorization", "Bearer t")
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "INSERT DATA { <http://example.com/DEU> \
             <http://www.w3.org/2004/02/skos/core#prefLabel> \"Duitsland\"@nl }",
        )
        .unwrap();
    // Until the counts are made again the answer is stale, with labels of the data they were
    // counted on (#502); then fresh, with the new label.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let fresh: Value = loop {
        let out: Value = serde_json::from_str(
            &ureq::get(&format!("{base}/kg/tiles/facets/station?lang=nl"))
                .call()
                .unwrap()
                .into_string()
                .unwrap(),
        )
        .unwrap();
        if out["stale"].is_null() {
            break out;
        }
        assert!(
            std::time::Instant::now() < until,
            "not fresh within 30 s: {out}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(fresh.to_string().contains("\"Duitsland\""), "{fresh}");
    assert_eq!(
        countries("?lang=nl", None)[1],
        ("DEU".to_owned(), "Duitsland".to_owned())
    );
    // The same labels when several collections are asked at once.
    let both = get(&format!("{base}/kg/tiles/facets?collection=station")).2;
    assert!(both.to_string().contains("\"Germany\""), "{both}");
    // Search shows the labels without RINF's validity period.
    // The full-text index follows the write in the background: until it is there, 503.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let found = loop {
        let (status, _, found) = get(&format!("{base}/kg/tiles/search?q=brussel"));
        if status != 503 {
            break found;
        }
        assert!(
            std::time::Instant::now() < until,
            "no text index within 30 s: {found}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(
        found["results"][0]["label"], "Bruxelles-Ouest | Brussel-West",
        "{found}"
    );
    // The map page strips the labels it looks up itself with the same pattern.
    let style = get(&format!("{base}/kg/tiles/style.json")).2;
    assert_eq!(
        style["metadata"]["tripletrail:labelStrip"],
        format!("(?:{})", tripletrail::shapes::VALIDITY),
        "{style}"
    );
}

/// Facets of the same `sh:order` (or none) in the order of their keys, whatever labels the
/// blank nodes of their shapes get when the shapes are read (#257: the map listed RINF's
/// facets in another order after each start).
#[test]
fn facets_of_blank_shapes_keep_their_order() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:a a ex:Station ; ex:kind ex:Hub ; ex:tracks 6 ; ex:zone 1 ; geo:hasGeometry [ geo:asWKT \"POINT(4.3 50.8)\"^^geo:wktLiteral ] .\n";
    let mut orders = Vec::new();
    for round in 0..3 {
        let dir = tripletrail_testdir::tempdir("ogc-facet-order");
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
        server.spawn();
        // The property shapes written in another order each round.
        let mut properties = [
            "[ sh:path ex:zone ; tts:key \"zone\" ; tts:facet tts:Facet-Values ]",
            "[ sh:path ex:kind ; tts:key \"kind\" ; tts:facet tts:Facet-Values ]",
            "[ sh:path ex:tracks ; tts:key \"tracks\" ; tts:facet tts:Facet-Values ]",
            "[ sh:path ex:kind ; tts:key \"first\" ; tts:facet tts:Facet-Values ; sh:order -1 ]",
        ];
        properties.rotate_left(round);
        let shapes = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:key \"station\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property {} .\n",
            properties.join(" , ")
        );
        ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Station.ttl"))
            .set("Authorization", "Bearer t")
            .send_string(&shapes)
            .unwrap();
        let (status, _, facets) = get(&format!("{base}/kg/tiles/facets/station"));
        assert_eq!(status, 200, "{facets}");
        let keys: Vec<String> = facets["facets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["key"].as_str().unwrap().to_owned())
            .collect();
        orders.push(keys);
    }
    assert_eq!(orders[0], ["first", "kind", "tracks", "zone"]);
    assert!(orders.iter().all(|o| *o == orders[0]), "{orders:?}");
}

/// A feature's geometry in the items and the tiles (#316): of the alternatives of the shape's
/// path, the first that gives one, so a track with a line of its own is drawn with it and not
/// with the longer line of the section it is part of; and longitudes and latitudes to 7
/// decimals.
#[test]
fn a_feature_takes_its_own_geometry_before_its_parents() {
    let dir = tripletrail_testdir::tempdir("ogc-own-geometry");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:s1 a ex:Section ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1 1, 2 2, 30 30, 60 50)\"^^geo:wktLiteral ] .\n\
               ex:t1 a ex:Track ; ex:isPartOf ex:s1 ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1.123456789 1, 1.5 1.5)\"^^geo:wktLiteral ] .\n\
               ex:t2 a ex:Track ; ex:isPartOf ex:s1 .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine.clone())],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ;\n\
                    tts:geometry [ sh:path [ sh:alternativePath (\n\
                      ( geo:hasGeometry geo:asWKT ) ( ex:isPartOf geo:hasGeometry geo:asWKT ) ) ] ] .\n";
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rail.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    assert_eq!(r.status(), 200);
    let (status, _, items) = get(&format!("{base}/kg/ogc/collections/track/items"));
    assert_eq!(status, 200, "{items}");
    let geometry = |iri: &str| -> Value {
        items["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"].as_str().is_some_and(|id| id.ends_with(iri)))
            .map(|f| f["geometry"]["coordinates"].clone())
            .unwrap_or(Value::Null)
    };
    assert_eq!(
        geometry("t1"),
        json!([[1.1234568, 1], [1.5, 1.5]]),
        "{items}"
    );
    assert_eq!(
        geometry("t2"),
        json!([[1, 1], [2, 2], [30, 30], [60, 50]]),
        "{items}"
    );
    // With all of them, t1 has both lines.
    let (_, _, all) = get(&format!(
        "{base}/kg/ogc/collections/track/items?geometries=all"
    ));
    let t1 = all["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"].as_str().is_some_and(|id| id.ends_with("t1")))
        .unwrap();
    assert_eq!(t1["geometry"]["type"], "GeometryCollection", "{t1}");
    // Before any tile: a tile of a collection without a facet index has one made in the
    // background (#643), which these facets would then be counted in, with no query.
    // The facets of a box (#436) count a feature with a geometry in it on any alternative, as
    // filters do: both near t1's own line, both on the section's far from it, none away from
    // both. The box is tested beside each alternative, so that the spatial index answers it
    // rather than a test of every geometry in the store after their union.
    let features = |bbox: &str| {
        get(&format!("{base}/kg/tiles/facets/track?bbox={bbox}")).2["features"].clone()
    };
    assert_eq!(features("1.2,1.2,1.4,1.4"), 2);
    assert_eq!(engine.last_spatial_stats().filters, 2);
    assert_eq!(features("39,36,41,37"), 2);
    assert_eq!(features("-10,-10,-9,-9"), 0);
    // A tile the section's line crosses far from t1's own: t2 alone.
    let (status, far) = tile(&format!("{base}/kg/tiles/track/3/5/2.mvt"));
    assert_eq!(status, 200);
    assert!(holds(&far, "http://example.com/t2"));
    assert!(!holds(&far, "http://example.com/t1"));
}

/// A tile of classes whose geometry path has alternatives (#603): each alternative reads the
/// tile's classes beside the window, so the geometries of other classes in the window are
/// not read, and each feature still takes its first alternative's geometry.
#[test]
fn a_tile_reads_the_classes_beside_each_alternative_of_the_geometry_path() {
    let dir = tripletrail_testdir::tempdir("ogc-classes-in-alternatives");
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:s1 a ex:Section ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1 1, 2 2, 30 30, 60 50)\"^^geo:wktLiteral ] .\n\
         ex:t1 a ex:Track ; ex:isPartOf ex:s1 ; geo:hasGeometry [ geo:asWKT \"LINESTRING(1.1 1, 1.5 1.5)\"^^geo:wktLiteral ] .\n\
         ex:t2 a ex:Track ; ex:isPartOf ex:s1 .\n\
         ex:d1 a ex:Depot ; geo:hasGeometry [ geo:asWKT \"POINT(1.2 1.2)\"^^geo:wktLiteral ] .\n\
         ex:d2 a ex:Depot ; ex:isPartOf ex:s1 .\n",
    );
    // Buildings everywhere, on both alternatives, in no collection of the tile.
    for i in 0..2_000 {
        let (x, y) = (f64::from(i % 50), f64::from(i / 50));
        ttl += &format!(
            "ex:b{i} a ex:Building ; ex:isPartOf ex:s1 ; geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n"
        );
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
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let geometry = "tts:geometry [ sh:path [ sh:alternativePath (\n\
                      ( geo:hasGeometry geo:asWKT ) ( ex:isPartOf geo:hasGeometry geo:asWKT ) ) ] ]";
    let shapes = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"track\" ; {geometry} .\n\
         ex:DepotShape a sh:NodeShape ; sh:targetClass ex:Depot ; tts:key \"depot\" ; {geometry} .\n"
    );
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/rail.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&shapes)
        .unwrap();
    assert_eq!(r.status(), 200);
    let both = "collection=track&collection=depot";
    // The whole world: every track and depot, on its own line or its section's, no building.
    let (status, world) = tile(&format!("{base}/kg/tiles/all/0/0/0.mvt?{both}"));
    assert_eq!(status, 200);
    for f in ["t1", "t2", "d1", "d2"] {
        assert!(holds(&world, &format!("http://example.com/{f}")), "{f}");
    }
    assert!(!holds(&world, "http://example.com/b"));
    // Where the section's line runs far from t1 and d1: those on the section's line alone.
    let (_, far) = tile(&format!("{base}/kg/tiles/all/3/5/2.mvt?{both}"));
    assert!(holds(&far, "http://example.com/t2") && holds(&far, "http://example.com/d2"));
    assert!(!holds(&far, "http://example.com/t1") && !holds(&far, "http://example.com/d1"));
    assert!(!holds(&far, "http://example.com/b"));
}

/// The items' properties (#356): by default the collection's facets, each IRI value as its
/// label in the reader's language, as a map client reads them; `properties=*` every property
/// of the shapes, with IRIs as IRIs; `properties=a,b` those (OGC API Features Part 6).
#[test]
fn items_carry_the_facets_as_labels_unless_asked_for_properties() {
    let dir = tripletrail_testdir::tempdir("ogc-properties");
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               @prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n\
               ex:DEU skos:prefLabel \"Germany\"@en , \"Deutschland\"@de , \"Allemagne\"@fr .\n\
               ex:s1 a ex:Station ; ex:country ex:DEU ; ex:name \"Köln Hbf\" ; ex:tracks 12 ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(6.95 50.94)\"^^geo:wktLiteral ] .\n\
               ex:s2 a ex:Station ; ex:country ex:NLD ; ex:name \"Venlo\" ; ex:tracks 5 ;\n\
                 geo:hasGeometry [ geo:asWKT \"POINT(6.17 51.36)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let own = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <urn:my:stations> a sh:NodeShape ; sh:targetClass <http://example.com/Station> ;\n\
           tts:key \"station\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path <http://example.com/country> ; tts:key \"country\" ; sh:order 1 ;\n\
             tts:facet tts:Facet-Values ] ,\n\
             [ sh:path <http://example.com/tracks> ; tts:key \"tracks\" ; sh:order 2 ;\n\
             tts:facet tts:Facet-Range ] ,\n\
             [ sh:path <http://example.com/name> ; tts:key \"name\" ; sh:order 3 ] .\n";
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(own)
        .unwrap();
    let items = format!("{base}/kg/ogc/collections/station/items");
    let properties = |query: &str, accept: Option<&str>| -> Vec<Value> {
        let mut request = ureq::get(&format!("{items}?f=json{query}"));
        if let Some(accept) = accept {
            request = request.set("Accept-Language", accept);
        }
        let out: Value =
            serde_json::from_str(&request.call().unwrap().into_string().unwrap()).unwrap();
        out["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["properties"].clone())
            .collect()
    };
    // The facets, in the shapes' order, an IRI as its label (in English by default); a value
    // without a label stays its IRI.
    assert_eq!(
        properties("", None),
        vec![
            json!({ "country": "Germany", "tracks": 12 }),
            json!({ "country": "http://example.com/NLD", "tracks": 5 }),
        ]
    );
    // The reader's language: `lang`, else the browser's.
    assert_eq!(properties("&lang=de", None)[0]["country"], "Deutschland");
    assert_eq!(
        properties("", Some("fr-BE,fr;q=0.9"))[0]["country"],
        "Allemagne"
    );
    // Every property of the shapes, IRIs as IRIs.
    assert_eq!(
        properties("&properties=*", None)[0],
        json!({ "country": "http://example.com/DEU", "tracks": 12, "name": "Köln Hbf" })
    );
    // Those asked for, by key.
    assert_eq!(
        properties("&properties=name,country", None)[0],
        json!({ "country": "http://example.com/DEU", "name": "Köln Hbf" })
    );
    let (status, _, body) = get(&format!("{items}?f=json&properties=nope"));
    assert_eq!(status, 400, "{body}");
    assert!(body.to_string().contains("nope"), "{body}");
    // One feature alike.
    let id = "http%3A%2F%2Fexample.com%2Fs1";
    let (_, _, one) = get(&format!("{items}/{id}?f=json"));
    assert_eq!(
        one["properties"],
        json!({ "country": "Germany", "tracks": 12 }),
        "{one}"
    );
    let (_, _, all) = get(&format!("{items}/{id}?f=json&properties=*"));
    assert_eq!(all["properties"]["name"], "Köln Hbf", "{all}");
    // A value as the items show it filters (#368): the label, in the reader's language, as
    // well as the IRI; a value without a label by its IRI.
    let matched = |query: &str| get(&format!("{items}?f=json{query}")).2["numberMatched"].clone();
    assert_eq!(matched("&country=Germany"), 1);
    assert_eq!(matched("&country=http%3A%2F%2Fexample.com%2FDEU"), 1);
    assert_eq!(matched("&country=Deutschland&lang=de"), 1);
    assert_eq!(matched("&country=Deutschland"), 0);
    assert_eq!(matched("&country=http%3A%2F%2Fexample.com%2FNLD"), 1);
    assert_eq!(matched("&country=Atlantis"), 0);
    // Shapes without a facet: the features keep all their properties, not none.
    let plain = own
        .replace("tts:facet tts:Facet-Values ", "")
        .replace("tts:facet tts:Facet-Range ", "");
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&plain)
        .unwrap();
    assert_eq!(
        properties("", None)[0],
        json!({ "country": "http://example.com/DEU", "tracks": 12, "name": "Köln Hbf" })
    );
    let (_, _, one) = get(&format!("{items}/{id}?f=json"));
    assert_eq!(one["properties"]["name"], "Köln Hbf", "{one}");
}

#[test]
fn a_box_finds_features_stored_only_in_a_projected_crs() {
    // Sites whose only geometry is in Belgian Lambert 72 (EPSG:31370) or UTM 32N (EPSG:25832)
    // (#521): a CRS84 box around them, on the OGC API and on the map, finds them as it finds
    // one in CRS84, and the collection's extent covers them all.
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:brussels a ex:Site ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)\"^^geo:wktLiteral ] .\n\
         ex:oslo a ex:Site ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(500000 6651411)\"^^geo:wktLiteral ] .\n\
         ex:ghent a ex:Site ; geo:hasGeometry [ geo:asWKT \"POINT(3.72 51.05)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc");
    let site = with_extent(&format!("{ogc}/collections/Site"));
    let extent = site["extent"]["spatial"]["bbox"][0].clone();
    let ids = |bbox: &str| -> Vec<String> {
        let (status, _, page) = get(&format!("{ogc}/collections/Site/items?bbox={bbox}"));
        assert_eq!(status, 200, "{page}");
        let mut ids: Vec<String> = page["features"]
            .as_array()
            .unwrap_or_else(|| panic!("{page}"))
            .iter()
            .map(|f| f["id"].as_str().unwrap_or_default().to_owned())
            .collect();
        ids.sort();
        ids
    };
    let has = |ids: &[String], name: &str| ids.iter().any(|i| i.ends_with(name));
    // Around Brussels only, around Belgium, around Oslo only, and the whole extent.
    let brussels = ids("4.2,50.7,4.5,51.0");
    assert!(
        has(&brussels, "brussels") && brussels.len() == 1,
        "{brussels:?}"
    );
    let belgium = ids("2.5,49.5,6.4,51.5");
    assert!(
        has(&belgium, "brussels") && has(&belgium, "ghent") && belgium.len() == 2,
        "{belgium:?}"
    );
    let oslo = ids("8.5,59.5,9.5,60.5");
    assert!(has(&oslo, "oslo") && oslo.len() == 1, "{oslo:?}");
    let e: Vec<f64> = extent
        .as_array()
        .unwrap_or_else(|| panic!("{site}"))
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let all = ids(&format!("{},{},{},{}", e[0], e[1], e[2], e[3]));
    assert_eq!(all.len(), 3, "extent {e:?}: {all:?}");
    // The tiles that cover them, at z10, and the facets of a box.
    assert!(shows(
        &tile(&format!("{base}/kg/tiles/Site/10/524/343.mvt")).1,
        "http://example.com/brussels"
    ));
    assert!(shows(
        &tile(&format!("{base}/kg/tiles/Site/10/537/297.mvt")).1,
        "http://example.com/oslo"
    ));
    let (_, _, facets) = get(&format!(
        "{base}/kg/tiles/facets/Site?bbox=4.2,50.7,4.5,51.0"
    ));
    assert_eq!(facets["features"], 1, "{facets}");
}

/// Paging the items of a box with `offset` returns every feature in it once, as paging
/// without a box does (#592): the pages of a box keep one order from request to request.
#[test]
fn pages_of_a_box_return_every_feature_once() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    let n = 3000;
    for i in 0..n {
        let (x, y) = (f64::from(i % 60) * 0.1, f64::from(i / 60) * 0.1);
        ttl.push_str(&format!(
            "ex:t{i} a ex:Track ; ex:name \"T{i}\" ;\n\
             geo:hasGeometry [ geo:asWKT \"LINESTRING({x} {y}, {} {})\"^^geo:wktLiteral ] .\n",
            x + 0.05,
            y + 0.05
        ));
    }
    // A few tracks have a second geometry.
    for i in (0..n).step_by(97) {
        ttl.push_str(&format!(
            "ex:t{i} geo:hasGeometry [ geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let items = format!("{base}/kg/ogc/collections/Track/items");
    let all = |query: &str| {
        let (mut ids, mut offset) = (Vec::new(), 0);
        loop {
            let (status, _, page) = get(&format!("{items}?limit=250&offset={offset}{query}"));
            assert_eq!(status, 200, "{page}");
            let features = page["features"].as_array().unwrap();
            ids.extend(features.iter().map(|f| f["id"].to_string()));
            if features.len() < 250 {
                return ids;
            }
            offset += 250;
        }
    };
    for query in [
        "",
        "&bbox=-1,-1,7,6",
        "&bbox=0.5,0.5,4,3",
        "&bbox=-1,-1,7,6&name=T7",
    ] {
        let ids = all(query);
        let distinct: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(distinct.len(), ids.len(), "{query}: a feature came twice");
        // The same pages again: the same order.
        assert_eq!(all(query), ids, "{query}: another order the second time");
        if !query.is_empty() {
            let mut sorted = ids.clone();
            sorted.sort();
            assert_eq!(sorted, ids, "{query}: not in the order of the IRIs");
        }
        if query.is_empty() || query == "&bbox=-1,-1,7,6" {
            assert_eq!(ids.len(), n as usize, "{query}");
        }
    }
}

/// A range facet's answer counts its features in each of its colour classes and says how many
/// have a number (#590), each by its highest number as the tiles colour it; `bins=N` gives
/// even classes with counts to a range facet without colour classes. The facet index answers
/// the same as the queries.
#[test]
fn a_range_facet_counts_its_features_per_class() {
    let dir = tripletrail_testdir::tempdir("ogc-range-classes");
    let track = |i: u32, speeds: &str| {
        format!(
            "ex:t{i} a ex:Track ; ex:length {i} ;{speeds} geo:hasGeometry [ geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral ] .\n"
        )
    };
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         {}{}{}{}{}{}{}",
        track(1, " ex:speed 30 ;"),
        track(2, " ex:speed 80 ;"),
        track(3, " ex:speed 120 ;"),
        track(4, " ex:speed 300 ;"),
        // Two numbers: coloured, and counted, by the highest.
        track(5, " ex:speed 40, 200 ;"),
        // A value that is no number: in `count`, in no class.
        track(6, " ex:speed \"unknown\" ;"),
        track(7, ""),
    );
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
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
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
         <urn:my:tracks> a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"tracks\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ;\n\
             tts:colorClasses ( [ tts:upTo 40 ; rdfs:label \"slow\" ] [ tts:upTo 160 ; rdfs:label \"fast\" ]\n\
                                [ rdfs:label \"high speed\" ] ) ] ;\n\
           sh:property [ sh:path ex:length ; tts:key \"length\" ; tts:facet tts:Facet-Range ] .\n";
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    assert_eq!(r.status(), 200);
    let facet = |query: &str, key: &str| -> Value {
        let (status, _, answer) = get(&format!("{base}/kg/tiles/facets/tracks?{query}"));
        assert_eq!(status, 200, "{answer}");
        answer["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .unwrap_or_else(|| panic!("{key}: {answer}"))
            .clone()
    };
    // "unknown" is no value: the least number is `min` (#2582).
    let speed = json!({
        "min": 30.0, "max": 300.0, "count": 6, "withValue": 5,
        "classes": [
            { "upTo": 40.0, "label": "slow", "count": 1 },
            { "upTo": 160.0, "label": "fast", "count": 2 },
            { "upTo": null, "label": "high speed", "count": 2 },
        ],
    });
    let length = json!({
        "min": 1.0, "max": 7.0, "count": 7, "withValue": 7,
        "classes": [
            { "upTo": 2.5, "label": null, "count": 2 },
            { "upTo": 4.0, "label": null, "count": 2 },
            { "upTo": 5.5, "label": null, "count": 1 },
            { "upTo": null, "label": null, "count": 2 },
        ],
    });
    let picked = |f: Value| -> Value {
        json!({
            "min": f["min"], "max": f["max"], "count": f["count"], "withValue": f["withValue"],
            "classes": f["classes"],
        })
    };
    let bbox = "bbox=0,0,10,2&bins=4";
    // Counted by queries, then from the facet index the warm-up makes.
    for counted in ["queries", "index"] {
        assert_eq!(picked(facet(bbox, "speed")), speed, "{counted}");
        assert_eq!(picked(facet(bbox, "length")), length, "{counted}");
        if counted == "queries" {
            let done = handle.warm_map("kg").unwrap();
            assert!(!done.contains("failed"), "{done}");
        }
    }
    // Without `bins`, a facet without colour classes has none; unfiltered too.
    let plain = facet("", "length");
    assert!(plain["classes"].is_null(), "{plain}");
    assert_eq!(plain["withValue"], 7);
    assert_eq!(picked(facet("", "speed")), speed);
    // The other facets' filters narrow the counts, as `min` and `max`; the facet's own does not.
    let fast = picked(facet("tracks.length.max=3&tracks.speed.min=100", "speed"));
    assert_eq!(fast["withValue"], 3, "{fast}");
    let counts: Vec<&Value> = fast["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| &c["count"])
        .collect();
    assert_eq!(counts, [1, 2, 0], "{fast}");
    for bad in ["bins=1", "bins=51", "bins=many"] {
        let (status, _, answer) = get(&format!("{base}/kg/tiles/facets/tracks?{bad}"));
        assert_eq!(status, 400, "{bad}: {answer}");
    }
}

/// `measure=length` (#591): each facet value's kilometres, the geodesic length of the lines of
/// the features counted, as PostGIS's `ST_Length(geom::geography)` gives it; `missing`, the
/// features without a value; and `{key}.missing=true`, which keeps those.
#[test]
fn facets_measure_kilometres_and_features_without_a_value() {
    let dir = tripletrail_testdir::tempdir("ogc-measure");
    let section = |i: &str, wkt: Option<&str>, rest: &str| {
        let geometry = wkt.map_or(String::new(), |w| {
            format!(" geo:hasGeometry [ geo:asWKT \"{w}\"^^geo:wktLiteral ] ;")
        });
        format!("ex:{i} a ex:Section ;{geometry}{rest} ex:n 1 .\n")
    };
    // ST_Length(geom::geography) of each, PostGIS 3.4.2: s1 7169.574827595785,
    // s2 14700.34919372005, s3 3035.0108980427603, s4 132115.09014678045 (a segment of over a
    // degree), s8 1112.3878212884574 (the line of a collection); s5 (a point) and s6 (a
    // polygon) 0.
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         {}{}{}{}{}{}{}{}\
         ex:l1 a ex:Line ; ex:corridor ex:A ; geo:hasGeometry [ geo:asWKT \"LINESTRING(4.0 50.0, 4.1 50.0)\"^^geo:wktLiteral ] .\n\
         ex:p1 a ex:Site ; ex:corridor ex:A ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)\"^^geo:wktLiteral ] .\n\
         ex:p2 a ex:Site ; geo:hasGeometry [ geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(150000 170000)\"^^geo:wktLiteral ] .\n",
        section(
            "s1",
            Some("LINESTRING(4.0 50.0, 4.1 50.0)"),
            " ex:corridor ex:A ; ex:check \"ok\" ; ex:speed 100 ;"
        ),
        section(
            "s2",
            Some("LINESTRING(4.0 50.0, 4.0 50.1, 4.05 50.1)"),
            " ex:corridor ex:A, ex:B ; ex:check \"no\" ; ex:speed 160 ;"
        ),
        section(
            "s3",
            Some("MULTILINESTRING((3.0 51.0, 3.01 51.02), (3.02 51.0, 3.03 51.0))"),
            " ex:check \"ok\" ;"
        ),
        section(
            "s4",
            Some("LINESTRING(5.0 50.0, 6.0 51.0, 6.002 51.001)"),
            " ex:corridor ex:B ;"
        ),
        section(
            "s5",
            Some("POINT(4.2 50.2)"),
            " ex:corridor ex:A ; ex:check \"ok\" ;"
        ),
        section(
            "s6",
            Some("POLYGON((4.3 50.3, 4.4 50.3, 4.4 50.4, 4.3 50.3))"),
            " ex:corridor ex:B ; ex:check \"no\" ;"
        ),
        section(
            "s8",
            Some("GEOMETRYCOLLECTION(POINT(4.5 50.5), LINESTRING(4.5 50.5, 4.5 50.51))"),
            ""
        ),
        // Not drawn: in no count.
        section("s7", None, " ex:corridor ex:A ; ex:check \"ok\" ;"),
    );
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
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
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <urn:my:set> a tts:ShapeSet ; tts:hidesGenerated tts:Reader-Map .\n\
         <urn:my:sections> a sh:NodeShape ; sh:targetClass ex:Section ; tts:key \"sections\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path ex:corridor ; tts:key \"corridor\" ; tts:facet tts:Facet-Values ] ;\n\
           sh:property [ sh:path ex:check ; tts:key \"check\" ; tts:facet tts:Facet-Values ] ;\n\
           sh:property [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] .\n\
         <urn:my:lines> a sh:NodeShape ; sh:targetClass ex:Line ; tts:key \"lines\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path ex:corridor ; tts:key \"corridor\" ; tts:facet tts:Facet-Values ] .\n\
         <urn:my:sites> a sh:NodeShape ; sh:targetClass ex:Site ; tts:key \"sites\" ;\n\
           tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
           sh:property [ sh:path ex:corridor ; tts:key \"corridor\" ; tts:facet tts:Facet-Values ] .\n";
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    assert_eq!(r.status(), 200);
    let answer = |query: &str| -> Value {
        let (status, _, answer) = get(&format!("{base}/kg/tiles/facets/sections?{query}"));
        assert_eq!(status, 200, "{query}: {answer}");
        answer
    };
    let facet = |answer: &Value, key: &str| -> Value {
        answer["facets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == key)
            .unwrap_or_else(|| panic!("{key}: {answer}"))
            .clone()
    };
    // (value, count, km) of a values facet, values by their text.
    let values = |f: &Value| -> Vec<(String, u64, Option<f64>)> {
        let mut out: Vec<(String, u64, Option<f64>)> = f["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                (
                    v["value"]
                        .as_str()
                        .unwrap()
                        .replace("http://example.com/", ""),
                    v["count"].as_u64().unwrap(),
                    v["km"].as_f64(),
                )
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    // Within 0.1 % of PostGIS, and to the metre.
    let close = |got: Option<f64>, metres: f64, what: &str| {
        let got = got.unwrap_or_else(|| panic!("{what}: no km"));
        assert!(
            (got * 1000.0 - metres).abs() <= (metres * 0.001).max(1.0),
            "{what}: {got} km, PostGIS {metres} m"
        );
    };
    let (s1, s2, s3, s4, s8) = (
        7169.574827595785,
        14700.34919372005,
        3035.0108980427603,
        132115.09014678045,
        1112.3878212884574,
    );
    // Without `measure` the answer is as before: no `missing`, no `km`.
    let before = answer("");
    assert!(before.get("km").is_none(), "{before}");
    for f in before["facets"].as_array().unwrap() {
        assert!(f.get("missing").is_none(), "{f}");
        assert!(f.to_string().find("\"km\"").is_none(), "{f}");
    }
    // Geometries outside CRS84 have no facet index: `missing` is counted by a query of its
    // own, and there are no lengths.
    let (status, _, sites) = get(&format!(
        "{base}/kg/tiles/facets/sites?measure=length&missing=true"
    ));
    assert_eq!(status, 200, "{sites}");
    assert!(sites["km"].is_null(), "{sites}");
    let corridor = facet(&sites, "corridor");
    assert_eq!(
        corridor["missing"],
        json!({ "count": 1, "km": null }),
        "{corridor}"
    );
    assert_eq!(values(&corridor), [("A".to_owned(), 1, None)], "{corridor}");
    // Before the warm-up made the facet index, the first request makes it; the warm-up then
    // finds it made.
    for made in ["by the request", "by the warm-up"] {
        let all = answer("measure=length&missing=true");
        close(all["km"].as_f64(), s1 + s2 + s3 + s4 + s8, made);
        if made == "by the request" {
            let done = handle.warm_map("kg").unwrap();
            assert!(!done.contains("failed"), "{done}");
        }
    }
    let all = answer("measure=length&missing=true");
    assert_eq!(all["features"], 7, "{all}");
    close(all["km"].as_f64(), s1 + s2 + s3 + s4 + s8, "all");
    let corridor = facet(&all, "corridor");
    let v = values(&corridor);
    assert_eq!(
        (v[0].0.as_str(), v[0].1, v[1].0.as_str(), v[1].1),
        ("A", 3, "B", 3),
        "{corridor}"
    );
    close(v[0].2, s1 + s2, "corridor A");
    close(v[1].2, s2 + s4, "corridor B");
    assert_eq!(corridor["missing"]["count"], 2, "{corridor}");
    close(corridor["missing"]["km"].as_f64(), s3 + s8, "no corridor");
    let check = facet(&all, "check");
    let v = values(&check);
    assert_eq!(
        (v[0].0.as_str(), v[0].1, v[1].0.as_str(), v[1].1),
        ("no", 2, "ok", 3),
        "{check}"
    );
    close(v[0].2, s2, "check no");
    close(v[1].2, s1 + s3, "check ok");
    close(check["missing"]["km"].as_f64(), s4 + s8, "no check");
    let speed = facet(&all, "speed");
    assert_eq!(speed["missing"]["count"], 5, "{speed}");
    assert!(speed.get("values").is_none(), "{speed}");
    close(speed["missing"]["km"].as_f64(), s3 + s4 + s8, "no speed");
    // `missing=true` alone: no lengths; `measure=length` alone: no `missing`.
    let lengths = answer("measure=length");
    assert!(
        facet(&lengths, "corridor").get("missing").is_none(),
        "{lengths}"
    );
    close(
        values(&facet(&lengths, "corridor"))[0].2,
        s1 + s2,
        "corridor A, lengths alone",
    );
    let counted = answer("missing=true");
    assert_eq!(
        facet(&counted, "corridor")["missing"],
        json!({ "count": 2 })
    );
    assert!(counted.get("km").is_none(), "{counted}");
    // Under a filter: the other facets count over the features it keeps, its own does not.
    let a = answer("corridor=http%3A%2F%2Fexample.com%2FA&measure=length&missing=true");
    assert_eq!(a["features"], 3, "{a}");
    close(a["km"].as_f64(), s1 + s2, "on A");
    let check = facet(&a, "check");
    let v = values(&check);
    assert_eq!((v[0].1, v[1].1), (1, 2), "{check}");
    close(v[0].2, s2, "on A, check no");
    close(v[1].2, s1, "on A, check ok");
    assert_eq!(
        check["missing"],
        json!({ "count": 0, "km": 0.0 }),
        "{check}"
    );
    assert_eq!(facet(&a, "corridor")["missing"]["count"], 2);
    // `{key}.missing=true`: the features without a value, alone or beside values.
    let none = answer("corridor.missing=true&measure=length&missing=true");
    assert_eq!(none["features"], 2, "{none}");
    close(none["km"].as_f64(), s3 + s8, "on no corridor");
    let check = facet(&none, "check");
    let v = values(&check);
    assert_eq!((v.len(), v[0].0.as_str(), v[0].1), (1, "ok", 1), "{check}");
    close(v[0].2, s3, "on no corridor, check ok");
    let either = answer("corridor=http%3A%2F%2Fexample.com%2FB&corridor.missing=true");
    assert_eq!(either["features"], 5, "{either}");
    let speedless = answer("speed.missing=true");
    assert_eq!(speedless["features"], 5, "{speedless}");
    assert_eq!(answer("speed.min=150&speed.missing=true")["features"], 6);
    // In a box, from the boxes.
    let boxed = answer("bbox=3.9,49.9,4.15,50.05&measure=length&missing=true");
    assert_eq!(boxed["features"], 2, "{boxed}");
    close(boxed["km"].as_f64(), s1 + s2, "in the box");
    // The feature list and the tiles keep the same features.
    let (status, _, list) = get(&format!(
        "{base}/kg/tiles/features?collection=sections&corridor.missing=true"
    ));
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["total"], 2, "{list}");
    let held = |query: &str| -> Vec<&str> {
        let (_, tile) = tile(&format!("{base}/kg/tiles/sections/5/16/10.mvt?{query}"));
        ["s1", "s2", "s3", "s4", "s5", "s6", "s8"]
            .into_iter()
            .filter(|f| holds(&tile, &format!("http://example.com/{f}")))
            .collect()
    };
    assert_eq!(held("corridor.missing=true"), ["s3", "s8"]);
    // Several collections: the kilometres summed, as the counts are.
    let (status, _, both) = get(&format!(
        "{base}/kg/tiles/facets?collection=sections&collection=lines&measure=length&missing=true"
    ));
    assert_eq!(status, 200, "{both}");
    close(both["km"].as_f64(), 2.0 * s1 + s2 + s3 + s4 + s8, "both");
    let shared = both["shared"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["key"] == "corridor")
        .unwrap();
    let v = values(shared);
    assert_eq!((v[0].0.as_str(), v[0].1), ("A", 4), "{shared}");
    close(v[0].2, 2.0 * s1 + s2, "both, corridor A");
    assert_eq!(shared["missing"]["count"], 2, "{shared}");
    for bad in [
        "measure=area",
        "measure=length,count",
        "measure=count",
        "missing=yes",
        "corridor.missing=yes",
    ] {
        let (status, _, answer) = get(&format!("{base}/kg/tiles/facets/sections?{bad}"));
        assert_eq!(status, 400, "{bad}: {answer}");
    }
}

/// Status, content type and body of a GET, whatever its status.
fn raw(url: &str) -> (u16, String, String) {
    match ureq::get(url).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (
            r.status(),
            r.content_type().to_owned(),
            r.into_string().unwrap(),
        ),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn errors_are_problem_details_and_every_status_is_documented() {
    let engine = Engine::new_tripletrail();
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:s1 a ex:Station ; ex:name \"S1\" ;\n\
         geo:hasGeometry [ geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral ] .\n\
         ex:s2 a ex:Station ; ex:name \"S2\" ;\n\
         geo:hasGeometry [ geo:asWKT \"POINT(5 51)\"^^geo:wktLiteral ] .\n";
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let ogc = format!("{base}/kg/ogc");

    // A missing collection, a missing feature, a bad parameter (#659).
    for (url, status, detail) in [
        (
            format!("{ogc}/collections/Nope/items"),
            404,
            "No collection Nope",
        ),
        (
            format!("{ogc}/collections/Station/items/nope"),
            404,
            "No feature nope",
        ),
        (format!("{ogc}/collections/Station/items?limit=0"), 400, ""),
    ] {
        let (code, kind, body) = raw(&url);
        assert_eq!(code, status, "{url}: {body}");
        assert_eq!(kind, "application/problem+json", "{url}");
        let problem: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(problem["status"], status, "{body}");
        assert_eq!(problem["type"], "about:blank", "{body}");
        assert!(problem["title"].is_string(), "{body}");
        assert!(
            problem["detail"].as_str().unwrap().starts_with(detail),
            "{body}"
        );
    }

    // Each GET path, with a feature that is there and one that is not, answers only statuses
    // its definition lists.
    let openapi: Value = serde_json::from_str(&raw(&format!("{ogc}/api")).2).unwrap();
    let mut walked = 0;
    for (path, item) in openapi["paths"].as_object().unwrap() {
        let Some(responses) = item["get"]["responses"].as_object() else {
            continue;
        };
        for id in ["http%3A%2F%2Fexample.com%2Fs1", "nope"] {
            // A format the resource has not answers 406 (#1429).
            for query in ["", "?f=xml"] {
                let url = format!("{ogc}{}{query}", path.replace("{featureId}", id));
                assert!(
                    !url.contains('{'),
                    "{path}: a parameter the walk does not fill"
                );
                let (status, _, body) = raw(&url);
                assert!(
                    responses.contains_key(&status.to_string()),
                    "GET {path}{query} answers {status}, which it does not list: {body}"
                );
                walked += 1;
            }
        }
    }
    assert!(walked > 8, "{walked}");

    // The Part 4 writes (#1429): each path has the methods `OPTIONS` allows, each write the
    // parameters its 400 says it takes, and a dry run of each answers a status it lists.
    let station = &openapi["paths"]["/collections/Station/items"];
    assert!(station["post"].is_object(), "{station}");
    let new = json!({ "type": "Feature", "geometry": { "type": "Point", "coordinates": [4.4, 50.8] }, "properties": {} });
    let mut writes = 0;
    let mut dry_deletes = 0;
    for (path, item) in openapi["paths"].as_object().unwrap() {
        let Some(ops) = item.as_object() else {
            continue;
        };
        for id in [
            "http%3A%2F%2Fexample.com%2Fs1",
            "nope",
            "http%3A%2F%2Fexample.com%2Fnope",
        ] {
            let url = format!("{ogc}{}", path.replace("{featureId}", id));
            let (_, allow, _) = send("OPTIONS", &url, &[], None, &["Allow"]);
            let mut listed: Vec<String> = ops.keys().map(|m| m.to_ascii_uppercase()).collect();
            listed.extend(["HEAD".to_owned(), "OPTIONS".to_owned()]);
            listed.sort();
            let mut allowed: Vec<String> = allow[0]
                .as_deref()
                .unwrap_or("GET, HEAD, OPTIONS")
                .split(", ")
                .map(str::to_owned)
                .collect();
            allowed.sort();
            assert_eq!(listed, allowed, "{path}");
            for (method, op) in ops {
                if method == "get" {
                    continue;
                }
                let method = method.to_ascii_uppercase();
                let body = (method != "DELETE").then_some(&new);
                let responses = op["responses"].as_object().unwrap();
                let (status, _, answer) = send(&method, &format!("{url}?dry=true"), &[], body, &[]);
                assert!(
                    responses.contains_key(&status.to_string()),
                    "{method} {path} ({id}) answers {status}, which it does not list: {answer}"
                );
                // A dry-run DELETE counts the links it leaves, as its schema says.
                if method == "DELETE" && status == 200 {
                    let answer: Value = serde_json::from_str(&answer).unwrap();
                    assert!(answer["referencedBy"].is_u64(), "{answer}");
                    assert_eq!(
                        responses["200"]["content"]["application/json"]["schema"]["properties"]["referencedBy"]
                            ["type"],
                        "integer"
                    );
                    dry_deletes += 1;
                }
                let (status, _, refused) =
                    send(&method, &format!("{url}?colour=red"), &[], body, &[]);
                assert_eq!(status, 400, "{refused}");
                assert!(responses.contains_key("400"), "{method} {path}");
                let problem: Value = serde_json::from_str(&refused).unwrap();
                let mut taken: Vec<&str> = problem["detail"]
                    .as_str()
                    .unwrap()
                    .split("takes ")
                    .nth(1)
                    .unwrap()
                    .trim()
                    .split(", ")
                    .collect();
                taken.sort_unstable();
                let mut documented: Vec<&str> = op["parameters"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|p| p["in"] == "query")
                    .map(|p| p["name"].as_str().unwrap())
                    .collect();
                documented.sort_unstable();
                assert_eq!(taken, documented, "{method} {path}");
                writes += 1;
            }
        }
    }
    // POST on the items, PUT, PATCH and DELETE on a feature.
    assert!(writes >= 12, "{writes}");
    assert!(dry_deletes > 0, "{dry_deletes}");

    // A write's 404 names the feature as GET's does: decoded (#1429).
    let nope = format!("{ogc}/collections/Station/items/http%3A%2F%2Fexample.com%2Fnope");
    let detail = |status: u16, body: &str| {
        let problem: Value = serde_json::from_str(body).unwrap_or_else(|_| panic!("{body}"));
        assert_eq!(problem["status"], status, "{body}");
        problem["detail"].as_str().unwrap().to_owned()
    };
    let (_, _, read) = raw(&nope);
    let read = detail(404, &read);
    assert_eq!(read, "No feature http://example.com/nope in Station");
    for method in ["DELETE", "PATCH", "PUT"] {
        let body = (method != "DELETE").then_some(&new);
        let (status, _, answer) = send(method, &nope, &[], body, &[]);
        assert_eq!(status, 404, "{method}: {answer}");
        assert_eq!(detail(404, &answer), read, "{method}");
    }
}

/// The ids of a collection's items, following `next` links from `url`.
fn all_items(url: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut next = Some(url.to_owned());
    while let Some(url) = next {
        let (status, _, page) = get(&url);
        assert_eq!(status, 200, "{url}: {page}");
        for f in page["features"].as_array().unwrap() {
            ids.push(f["id"].as_str().unwrap().to_owned());
        }
        next = href(&page["links"], "next");
    }
    ids
}

/// #882: pages deep in a collection come from its features' order, kept for the data version,
/// rather than skipping to their offset; following `next` links gives every feature once, also
/// after a write adds one.
#[test]
fn following_next_links_gives_every_feature_once() {
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..1234 {
        ttl.push_str(&format!(
            "ex:s{i} a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT({} {})\"^^geo:wktLiteral ] .\n",
            i % 100,
            i / 100
        ));
    }
    // Members that are blank nodes take a place in the order but are no item (#916 review):
    // shallow and deep pages count them alike.
    for i in 0..30 {
        ttl.push_str(&format!(
            "[] a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT({i} 70)\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine);
    let items = format!("{base}/kg/ogc/collections/Station/items?f=json&limit=100");
    let check = |n: usize| {
        let ids = all_items(&items);
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!((ids.len(), unique.len()), (n, n));
        // A shallow page and a deep one, from the kept order, count the members alike.
        let (_, _, shallow) = get(&format!("{items}&offset=100"));
        let (_, _, deep) = get(&format!("{items}&offset=1100"));
        assert_eq!(shallow["numberMatched"], n + 30, "{shallow}");
        assert_eq!(deep["numberMatched"], n + 30, "{deep}");
        ids
    };
    let before = check(1234);
    ureq::post(&format!("{base}/kg/update"))
        .set("Content-Type", "application/sparql-update")
        .send_string(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { ex:new a ex:Station ; geo:hasGeometry [ geo:asWKT \"POINT(50 50)\"^^geo:wktLiteral ] }",
        )
        .unwrap();
    let after = check(1235);
    assert!(after.iter().any(|f| f == "http://example.com/new"));
    assert!(before.iter().all(|f| after.contains(f)));
}

/// A request with a JSON body (or none): status, the named headers' values, and the body.
fn send(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&Value>,
    read: &[&str],
) -> (u16, Vec<Option<String>>, String) {
    let mut request = ureq::request(method, url);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    let answer = match body {
        Some(body) => request
            .set("Content-Type", "application/geo+json")
            .send_string(&body.to_string()),
        None => request.call(),
    };
    let r = match answer {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let status = r.status();
    let values = read
        .iter()
        .map(|h| r.header(h).map(str::to_owned))
        .collect();
    (status, values, r.into_string().unwrap_or_default())
}

#[test]
fn part_4_edits_features() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:p1 a ex:Platform ; ex:name \"Platform 1\" ; ex:length 120 ; ex:note \"kept\"@en ;\n\
           geo:hasGeometry ex:g1 .\n\
         ex:g1 geo:asWKT \"<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(500000 5600000)\"^^geo:wktLiteral .\n\
         ex:p2 a ex:Platform ; ex:name \"Platform 2\" ; ex:length 80 ; ex:note \"two\"@en ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let items = format!("{base}/kg/ogc/collections/Platform/items");
    let item = |iri: &str| format!("{items}/{}", iri.replace(':', "%3A").replace('/', "%2F"));
    let ask = |q: &str| -> bool {
        let q = format!(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> {q}"
        );
        matches!(
            engine.query(&q).unwrap(),
            tripletrail::oxigraph::sparql::QueryResults::Boolean(true)
        )
    };

    // The conformance classes, and the methods a writer may use.
    let (_, _, conformance) = get(&format!("{base}/kg/ogc/conformance"));
    assert!(
        conformance
            .to_string()
            .contains("ogcapi-features-4/1.0/conf/create-replace-delete")
    );
    let (status, allow, _) = send("OPTIONS", &items, &[], None, &["Allow"]);
    assert_eq!(status, 204);
    assert_eq!(allow[0].as_deref(), Some("GET, HEAD, OPTIONS, POST"));
    let p2 = item("http://example.com/p2");
    let (_, allow, _) = send("OPTIONS", &p2, &[], None, &["Allow"]);
    assert_eq!(
        allow[0].as_deref(),
        Some("GET, HEAD, OPTIONS, PUT, PATCH, DELETE")
    );

    // A feature read has an ETag; a PUT of it with one property changed changes that one only:
    // the language of the note is kept, the geometry is not written again.
    let (status, tag, body) = send("GET", &format!("{p2}?properties=*"), &[], None, &["ETag"]);
    assert_eq!(status, 200, "{body}");
    let tag = tag[0].clone().expect("an ETag");
    let mut feature: Value = serde_json::from_str(&body).unwrap();
    feature["properties"]["length"] = json!(85);
    let (status, after, body) = send("PUT", &p2, &[("If-Match", &tag)], Some(&feature), &["ETag"]);
    assert_eq!(status, 200, "{body}");
    assert_ne!(after[0].as_deref(), Some(tag.as_str()));
    assert!(ask(
        "ASK { ex:p2 ex:length 85 ; ex:note \"two\"@en ; ex:name \"Platform 2\" }"
    ));
    assert!(!ask("ASK { ex:p2 ex:length 80 }"));
    // The same PUT again, with the older tag: refused.
    let (status, _, _) = send("PUT", &p2, &[("If-Match", &tag)], Some(&feature), &[]);
    assert_eq!(status, 412);

    // PATCH: a changed text keeps its language; a moved point is written in its node.
    let (status, _, body) = send(
        "PATCH",
        &p2,
        &[],
        Some(
            &json!({ "properties": { "note": "zwei" }, "geometry": { "type": "Point", "coordinates": [4.6, 50.6] } }),
        ),
        &[],
    );
    assert_eq!(status, 200, "{body}");
    assert!(ask("ASK { ex:p2 ex:note \"zwei\"@en ; ex:length 85 }"));
    assert!(ask(
        "ASK { ex:p2 geo:hasGeometry/geo:asWKT ?w FILTER(STR(?w) = \"POINT(4.6 50.6)\") }"
    ));
    assert!(!ask(
        "ASK { ?g geo:asWKT ?w FILTER(STR(?w) = \"POINT(4.5 50.5)\") }"
    ));

    // A PUT that leaves a property out removes its values.
    let (_, _, body) = send("GET", &format!("{p2}?properties=*"), &[], None, &[]);
    let mut feature: Value = serde_json::from_str(&body).unwrap();
    feature["properties"]
        .as_object_mut()
        .unwrap()
        .remove("note");
    let (status, _, body) = send("PUT", &p2, &[], Some(&feature), &[]);
    assert_eq!(status, 200, "{body}");
    assert!(!ask("ASK { ex:p2 ex:note ?n }"));

    // A geometry kept in a projected CRS stays in it; the node keeps its IRI.
    let p1 = item("http://example.com/p1");
    let (status, _, body) = send(
        "PATCH",
        &p1,
        &[(
            "Content-Crs",
            "<http://www.opengis.net/def/crs/EPSG/0/3857>",
        )],
        Some(&json!({ "geometry": { "type": "Point", "coordinates": [1000000.0, 6500000.0] } })),
        &[],
    );
    assert_eq!(status, 200, "{body}");
    assert!(ask(
        "ASK { ex:g1 geo:asWKT ?w FILTER(STRSTARTS(STR(?w), \"<http://www.opengis.net/def/crs/EPSG/0/25832> POINT(\")) }"
    ));
    assert!(!ask(
        "ASK { ex:g1 geo:asWKT ?w FILTER(CONTAINS(STR(?w), \"5600000\")) }"
    ));

    // POST: a new feature with a new geometry node; a dry run writes nothing.
    let new = json!({
        "type": "Feature",
        "geometry": { "type": "Point", "coordinates": [5.0, 51.0] },
        "properties": { "name": "Platform 3", "length": 60 }
    });
    let (status, _, body) = send("POST", &format!("{items}?dry=true"), &[], Some(&new), &[]);
    assert_eq!(status, 200, "{body}");
    assert!(!ask("ASK { ?p ex:name \"Platform 3\" }"));
    let (status, place, body) = send("POST", &items, &[], Some(&new), &["Location"]);
    assert_eq!(status, 201, "{body}");
    let location = place[0].clone().expect("a Location");
    assert!(location.starts_with(&items), "{location}");
    assert!(ask(
        "ASK { ?p a ex:Platform ; ex:name \"Platform 3\" ; ex:length 60 ; geo:hasGeometry/geo:asWKT ?w \
         FILTER(STR(?w) = \"POINT(5 51)\") }"
    ));
    let (status, _, _) = send("GET", &location, &[], None, &[]);
    assert_eq!(status, 200);

    // Metres without their CRS (#2646), or any position that is nowhere: refused, with the value
    // and the way out, and nothing is written.
    let metres = json!({
        "type": "Feature",
        "geometry": { "type": "Point", "coordinates": [484000, 6591000] },
        "properties": { "name": "Metres" }
    });
    let count = || {
        let all = "SELECT * { ?s ?p ?o }";
        match engine.query(all).unwrap() {
            tripletrail::oxigraph::sparql::QueryResults::Solutions(s) => s.count(),
            _ => unreachable!(),
        }
    };
    let before = count();
    for (method, url) in [("POST", &items), ("PUT", &p2), ("PATCH", &p2)] {
        for query in ["", "?dry=true"] {
            let url = format!("{url}{query}");
            let (status, _, body) = send(method, &url, &[], Some(&metres), &[]);
            assert_eq!(status, 422, "{method} {url}: {body}");
            assert!(body.contains("longitude 484000"), "{body}");
            assert!(body.contains("Content-Crs"), "{body}");
        }
    }
    let crs = |code: &str| format!("<http://www.opengis.net/def/crs/EPSG/0/{code}>");
    let point = |x: f64, y: f64| json!({ "type": "Point", "coordinates": [x, y] });
    let patch = |geometry: &Value, crs: Option<&str>| {
        let headers: Vec<(&str, &str)> = crs.iter().map(|c| ("Content-Crs", *c)).collect();
        let body = json!({ "geometry": geometry });
        let (status, _, body) = send("PATCH", &p2, &headers, Some(&body), &[]);
        (status, body)
    };
    for (geometry, crs, why) in [
        (point(4.0, 950.0), None, "latitude 950"),
        (point(4.0, -90.5), None, "latitude -90.5"),
        (
            json!({ "type": "LineString", "coordinates": [[4, 50], [400, 50]] }),
            None,
            "longitude 400",
        ),
        (
            json!({ "type": "GeometryCollection", "geometries": [point(4.0, 50.0), point(-181.0, 50.0)] }),
            None,
            "longitude -181",
        ),
        (point(95.0, 4.0), Some(crs("4326")), "latitude 95"),
        (point(50.0, 190.0), Some(crs("4326")), "longitude 190"),
        (point(3e7, 0.0), Some(crs("3857")), "x 30000000"),
    ] {
        let (status, body) = patch(&geometry, crs.as_deref());
        assert_eq!(status, 422, "{geometry}: {body}");
        assert!(body.contains(why), "{body}");
    }
    assert_eq!(count(), before);
    // The edges of the world are in it, and the metres are written with their CRS.
    let edge = 20037508.342789244;
    for (geometry, crs) in [
        (point(-180.0, 90.0), None),
        (point(90.0, 180.0), Some(crs("4326"))),
        (point(-edge, edge), Some(crs("3857"))),
        (point(edge, -edge), Some(crs("3857"))),
    ] {
        let (status, body) = patch(&geometry, crs.as_deref());
        assert_eq!(status, 200, "{geometry}: {body}");
    }
    let mercator = crs("3857");
    let headers = [("Content-Crs", mercator.as_str())];
    let (status, place, body) = send("POST", &items, &headers, Some(&metres), &["Location"]);
    assert_eq!(status, 201, "{body}");
    assert!(ask(
        "ASK { ?p ex:name \"Metres\" ; geo:hasGeometry/geo:asWKT ?w \
         FILTER(STRSTARTS(STR(?w), \"POINT(4.34\")) }"
    ));
    let metres = place[0].clone().expect("a Location");
    assert_eq!(send("DELETE", &metres, &[], None, &[]).0, 204);
    // One that is in the data already stays as it is while another property changes.
    engine
        .update(
            "PREFIX ex: <http://example.com/> PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
             INSERT DATA { ex:far a ex:Platform ; ex:name \"Far\" ; \
             geo:hasGeometry [ geo:asWKT \"POINT(484000 6591000)\"^^geo:wktLiteral ] }",
        )
        .unwrap();
    let far = item("http://example.com/far");
    let (_, _, body) = send("GET", &format!("{far}?properties=*"), &[], None, &[]);
    let mut feature: Value = serde_json::from_str(&body).unwrap();
    feature["properties"]["name"] = json!("Far away");
    let (status, _, body) = send("PUT", &far, &[], Some(&feature), &[]);
    assert_eq!(status, 200, "{body}");
    assert!(ask("ASK { ex:far ex:name \"Far away\" }"));

    // An unknown property is refused, and nothing is written.
    let (status, _, body) = send(
        "PATCH",
        &p1,
        &[],
        Some(&json!({ "properties": { "colour": "red" } })),
        &[],
    );
    assert_eq!(status, 422, "{body}");

    // DELETE.
    let (status, _, _) = send("DELETE", &location, &[], None, &[]);
    assert_eq!(status, 204);
    assert_eq!(send("GET", &location, &[], None, &[]).0, 404);
}

/// #1097: the queryables mark `readOnly` the properties a Part 4 write refuses (a path of more
/// than one step), so that QGIS neither offers them for editing nor sends them; one predicate
/// and an inverse one stay writable.
#[test]
fn part_4_queryables_mark_the_read_only_properties() {
    let dir = tripletrail_testdir::tempdir("ogc-read-only");
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:p1 a ex:Platform ; ex:name \"Platform 1\" ; ex:onLine ex:l1 ;\n\
               geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n\
             ex:l1 ex:name \"Line 1\" .\n\
             ex:s1 ex:hasPlatform ex:p1 .\n"
                .as_bytes(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Platform.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
             @prefix ex: <http://example.com/> .\n\
             @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
             ex:PlatformShape a sh:NodeShape ; sh:targetClass ex:Platform ; tts:key \"Platform\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:name ; tts:key \"name\" ; sh:datatype xsd:string ] ,\n\
                 [ sh:path [ sh:inversePath ex:hasPlatform ] ; tts:key \"station\" ; sh:nodeKind sh:IRI ] ,\n\
                 [ sh:path ( ex:onLine ex:name ) ; tts:key \"lineName\" ; sh:datatype xsd:string ] .\n",
        )
        .unwrap();
    let (status, _, queryables) = get(&format!("{base}/kg/ogc/collections/Platform/queryables"));
    assert_eq!(status, 200, "{queryables}");
    let read_only = |key: &str| {
        let p = &queryables["properties"][key];
        assert!(p.is_object(), "{key} in {queryables}");
        p["readOnly"] == json!(true)
    };
    assert!(read_only("lineName"), "{queryables}");
    assert!(!read_only("name"), "{queryables}");
    assert!(!read_only("station"), "{queryables}");
    // The property marked readOnly is the one a write refuses.
    let item = format!(
        "{base}/kg/ogc/collections/Platform/items/{}",
        "http://example.com/p1"
            .replace(':', "%3A")
            .replace('/', "%2F")
    );
    let (status, _, body) = send(
        "PATCH",
        &item,
        &[],
        Some(&json!({ "properties": { "lineName": "Line 2" } })),
        &[],
    );
    assert_eq!(status, 422, "{body}");
    let (status, _, body) = send(
        "PATCH",
        &item,
        &[],
        Some(&json!({ "properties": { "name": "Platform 1a" } })),
        &[],
    );
    assert_eq!(status, 200, "{body}");
}

/// #2220: a feature kept in a national grid is read and written in it, digit for digit.
#[test]
fn a_feature_is_read_and_written_in_the_crs_it_is_stored_in() {
    const GRID: &str = "http://www.opengis.net/def/crs/EPSG/0/31370";
    const ETRS: &str = "http://www.opengis.net/def/crs/EPSG/0/4258";
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:q1 a ex:Quay ; ex:name \"Quay 1\" ; geo:hasGeometry ex:g1 .\n\
         ex:g1 geo:asWKT \"<{GRID}> POINT(148105.50 219012.003)\"^^geo:wktLiteral .\n\
         ex:q2 a ex:Quay ; ex:name \"Quay 2\" ; geo:hasGeometry ex:g2 .\n\
         ex:g2 geo:asWKT \"<{ETRS}> POINT(51.123456789 4.5)\"^^geo:wktLiteral .\n\
         ex:q3 a ex:Quay ; ex:name \"Quay 3\" ; geo:hasGeometry ex:g3 .\n\
         ex:g3 geo:asWKT \"POINT(4.5 51.1)\"^^geo:wktLiteral .\n"
    );
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let item =
        |q: &str| format!("{base}/kg/ogc/collections/Quay/items/http%3A%2F%2Fexample.com%2F{q}");
    let wkt = |g: &str| -> String {
        let q = format!(
            "SELECT ?w {{ <http://example.com/{g}> <http://www.opengis.net/ont/geosparql#asWKT> ?w }}"
        );
        let tripletrail::oxigraph::sparql::QueryResults::Solutions(rows) =
            engine.query(&q).unwrap()
        else {
            unreachable!()
        };
        let all: Vec<String> = rows
            .map(|r| match r.unwrap().get(0) {
                Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
                other => panic!("{other:?}"),
            })
            .collect();
        all.join(" | ")
    };
    let read = ["TripleTrail-Stored-Crs", "Content-Crs"];
    let (status, headers, body) = send("GET", &item("q1"), &[], None, &read);
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers[0].as_deref(), Some(format!("<{GRID}>").as_str()));
    let own = format!("{}?crs={GRID}", item("q1"));
    let (status, headers, body) = send("GET", &own, &[], None, &read);
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers[1].as_deref(), Some(format!("<{GRID}>").as_str()));
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["geometry"],
        json!({ "type": "Point", "coordinates": [148105.5, 219012.003] })
    );
    // JSON-FG: the place is in that CRS, the geometry in CRS84.
    let (_, _, body) = send("GET", &format!("{own}&f=jsonfg"), &[], None, &[]);
    let fg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(fg["coordRefSys"], GRID, "{body}");
    assert_eq!(fg["place"]["coordinates"], json!([148105.5, 219012.003]));
    assert!(fg["geometry"]["coordinates"][0].as_f64().unwrap() < 5.0);

    // Written as given: a change of half a millimetre too. What is sent back as it was read
    // is not written again.
    let patch = |q: &str, crs: &str, coordinates: Value| {
        send(
            "PATCH",
            &item(q),
            &[("Content-Crs", &format!("<{crs}>"))],
            Some(&json!({ "geometry": { "type": "Point", "coordinates": coordinates } })),
            &["Content-Crs"],
        )
    };
    let (status, _, body) = patch("q1", GRID, json!([148105.5, 219012.003]));
    assert_eq!(status, 200, "{body}");
    assert_eq!(wkt("g1"), format!("<{GRID}> POINT(148105.50 219012.003)"));
    let (status, headers, body) = patch("q1", GRID, json!([148105.5005, 219010.12345678]));
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers[0].as_deref(), Some(format!("<{GRID}>").as_str()));
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["geometry"]["coordinates"],
        json!([148105.5005, 219010.12345678])
    );
    assert_eq!(
        wkt("g1"),
        format!("<{GRID}> POINT(148105.5005 219010.12345678)")
    );

    // Longitude and latitude are no coordinates of that grid.
    let (status, _, body) = patch("q1", GRID, json!([4.33, 51.281]));
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("outside the area of EPSG:31370"), "{body}");

    // Latitude first, as the CRS defines it.
    let own = format!("{}?crs={ETRS}", item("q2"));
    let (_, _, body) = send("GET", &own, &[], None, &[]);
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["geometry"]["coordinates"],
        json!([51.123456789, 4.5])
    );
    let (status, _, body) = patch("q2", ETRS, json!([51.2, 4.600000001]));
    assert_eq!(status, 200, "{body}");
    assert_eq!(wkt("g2"), format!("<{ETRS}> POINT(51.2 4.600000001)"));

    // Any other CRS is refused with those that are taken; a feature in CRS84 has no other.
    let (status, _, body) = patch("q1", ETRS, json!([51.2, 4.6]));
    assert_eq!(status, 400, "{body}");
    assert!(
        body.contains(GRID) && body.contains("as it is stored"),
        "{body}"
    );
    let (status, headers, _) = send("GET", &item("q3"), &[], None, &read);
    assert_eq!((status, headers[0].as_deref()), (200, None));
    let (status, _, body) = send("GET", &format!("{}?crs={GRID}", item("q3")), &[], None, &[]);
    assert_eq!(status, 400, "{body}");
    assert!(!body.contains("as it is stored"), "{body}");
}

/// #2517: a class kept in a national grid takes a new geometry in it, digit for digit: of a new
/// feature, and of one without a geometry. A class in several systems, or in none, does not.
#[test]
fn a_new_geometry_is_given_in_the_crs_of_its_class() {
    const GRID: &str = "http://www.opengis.net/def/crs/EPSG/0/31370";
    let ttl = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:q1 a ex:Quay ; ex:name \"Quay 1\" ; geo:hasGeometry ex:g1 .\n\
         ex:g1 geo:asWKT \"<{GRID}> POINT(148105.50 219012.003)\"^^geo:wktLiteral .\n\
         ex:q2 a ex:Quay ; ex:name \"Quay 2\" .\n\
         ex:s1 a ex:Ship ; ex:name \"Ship 1\" ; geo:hasGeometry ex:h1 .\n\
         ex:h1 geo:asWKT \"<{GRID}> POINT(148105.50 219012.003)\"^^geo:wktLiteral .\n\
         ex:s2 a ex:Ship ; ex:name \"Ship 2\" ; geo:hasGeometry ex:h2 .\n\
         ex:h2 geo:asWKT \"POINT(4.5 51.1)\"^^geo:wktLiteral .\n\
         ex:s3 a ex:Ship ; ex:name \"Ship 3\" .\n"
    );
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let items = |c: &str| format!("{base}/kg/ogc/collections/{c}/items");
    let item = |c: &str, f: &str| format!("{}/http%3A%2F%2Fexample.com%2F{f}", items(c));
    let wkt = |f: &str| -> Vec<String> {
        let q = format!(
            "PREFIX geo: <http://www.opengis.net/ont/geosparql#>\n\
             SELECT ?w {{ <http://example.com/{f}> geo:hasGeometry/geo:asWKT ?w }}"
        );
        let tripletrail::oxigraph::sparql::QueryResults::Solutions(rows) =
            engine.query(&q).unwrap()
        else {
            unreachable!()
        };
        rows.map(|r| match r.unwrap().get(0) {
            Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect()
    };
    let grid = format!("<{GRID}>");
    let stored = ["TripleTrail-Stored-Crs"];
    let point = |x: f64, y: f64| json!({ "type": "Point", "coordinates": [x, y] });

    // A form reads the class's CRS from `OPTIONS`; a browser's preflight does not ask it.
    let (status, headers, _) = send("OPTIONS", &items("Quay"), &[], None, &stored);
    assert_eq!((status, headers[0].as_deref()), (204, Some(grid.as_str())));
    let preflight = [("Access-Control-Request-Method", "POST")];
    let (_, headers, _) = send("OPTIONS", &items("Quay"), &preflight, None, &stored);
    assert_eq!(headers[0], None);
    let (_, headers, _) = send("OPTIONS", &items("Ship"), &[], None, &stored);
    assert_eq!(headers[0], None, "in two systems");

    // A new feature.
    let new = |c: &str, f: &str, geometry: &Value, query: &str| {
        send(
            "POST",
            &format!("{}{query}", items(c)),
            &[("Content-Crs", &grid)],
            Some(&json!({
                "type": "Feature", "id": format!("http://example.com/{f}"),
                "properties": { "name": f }, "geometry": geometry,
            })),
            &["Content-Crs"],
        )
    };
    // Longitude and latitude are no coordinates of the grid, also said by a dry run.
    for query in ["?dry=true", ""] {
        let (status, _, body) = new("Quay", "q9", &point(4.33, 51.281), query);
        assert_eq!(status, 422, "{body}");
        assert!(body.contains("outside the area of EPSG:31370"), "{body}");
    }
    let (status, headers, body) = new("Quay", "q3", &point(147_500.0, 219_010.0), "");
    assert_eq!(status, 201, "{body}");
    assert_eq!(headers[0].as_deref(), Some(grid.as_str()));
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["geometry"],
        json!({ "type": "Point", "coordinates": [147_500, 219_010] })
    );
    assert_eq!(wkt("q3"), [format!("{grid} POINT(147500 219010)")]);

    // A feature without a geometry: read in that CRS it has none, and it is given one.
    let (status, headers, body) = send("GET", &item("Quay", "q2"), &[], None, &stored);
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers[0].as_deref(), Some(grid.as_str()));
    let own = format!("{}?crs={GRID}", item("Quay", "q2"));
    let (status, _, body) = send("GET", &own, &[], None, &[]);
    assert_eq!(status, 200, "{body}");
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(feature["geometry"], Value::Null);
    let patch = |c: &str, f: &str| {
        send(
            "PATCH",
            &item(c, f),
            &[("Content-Crs", &grid)],
            Some(&json!({ "geometry": point(147_500.123_456, 219_010.000_1) })),
            &[],
        )
    };
    let (status, _, body) = patch("Quay", "q2");
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        wkt("q2"),
        [format!("{grid} POINT(147500.123456 219010.0001)")]
    );

    // In several systems: as before.
    let (status, headers, _) = send("GET", &item("Ship", "s3"), &[], None, &stored);
    assert_eq!((status, headers[0].as_deref()), (200, None));
    let (status, _, body) = patch("Ship", "s3");
    assert_eq!(status, 400, "{body}");
    let (status, _, body) = new("Ship", "s9", &point(147_500.0, 219_010.0), "");
    assert_eq!(status, 400, "{body}");
    // And in none: the last geometries gone, the class has no system of its own.
    for f in ["q1", "q2", "q3"] {
        let (status, _, body) = send("DELETE", &item("Quay", f), &[], None, &[]);
        assert_eq!(status, 204, "{body}");
    }
    let (_, headers, _) = send("OPTIONS", &items("Quay"), &[], None, &stored);
    assert_eq!(headers[0], None);
}

#[test]
fn part_4_needs_the_right_to_write() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:p1 a ex:Platform ; ex:name \"Platform 1\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine)],
        Options {
            threads: 4,
            update_token: Some("writer".to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let items = format!("{base}/kg/ogc/collections/Platform/items");
    // A reader gets a read-only layer; the writer may add features.
    let (_, allow, _) = send("OPTIONS", &items, &[], None, &["Allow"]);
    assert_eq!(allow[0].as_deref(), Some("GET, HEAD, OPTIONS"));
    let auth = [("Authorization", "Bearer writer")];
    let (_, allow, _) = send("OPTIONS", &items, &auth, None, &["Allow"]);
    assert_eq!(allow[0].as_deref(), Some("GET, HEAD, OPTIONS, POST"));
    let new = json!({ "type": "Feature", "geometry": null, "properties": { "name": "P2" } });
    assert_eq!(send("POST", &items, &[], Some(&new), &[]).0, 401);
    assert_eq!(send("POST", &items, &auth, Some(&new), &[]).0, 201);
    // The OpenAPI definition describes the writes to the writer only, as `OPTIONS` does (#1429).
    let api = format!("{base}/kg/ogc/api");
    let (_, _, read) = send("GET", &api, &[], None, &[]);
    let read: Value = serde_json::from_str(&read).unwrap();
    let paths = read["paths"].as_object().unwrap();
    assert!(
        paths
            .values()
            .all(|item| item.as_object().unwrap().keys().all(|m| m == "get")),
        "{read}"
    );
    let (_, _, written) = send("GET", &api, &auth, None, &[]);
    let written: Value = serde_json::from_str(&written).unwrap();
    let methods = |path: &str| -> Vec<String> {
        written["paths"][path]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect()
    };
    assert_eq!(methods("/collections/Platform/items"), ["get", "post"]);
    assert_eq!(
        methods("/collections/Platform/items/{featureId}"),
        ["delete", "get", "patch", "put"]
    );
    // So do the conformance classes (#2199).
    let part_4 = |headers: &[(&str, &str)]| -> usize {
        let (status, _, body) = send(
            "GET",
            &format!("{base}/kg/ogc/conformance"),
            headers,
            None,
            &[],
        );
        assert_eq!(status, 200, "{body}");
        body.matches("ogcapi-features-4/1.0/conf/").count()
    };
    assert_eq!(part_4(&[]), 0);
    assert_eq!(part_4(&[("Authorization", "Bearer other")]), 0);
    assert_eq!(part_4(&auth), 2);
}

/// #2199: a read-only dataset names no writes, whether its store is opened read-only
/// (`--read-only`, `:ro`) or the server takes none for it (a replica's).
#[test]
fn part_4_is_not_named_for_a_read_only_dataset() {
    let dir = tripletrail_testdir::tempdir("ogc-part-4-read-only");
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:p1 a ex:Platform ; ex:name \"Platform 1\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let load = |engine: &Engine| engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let stored = Engine::open_tripletrail(dir.join("ro")).unwrap();
    load(&stored);
    drop(stored);
    let (open, replica) = (Engine::new_tripletrail(), Engine::new_tripletrail());
    load(&open);
    load(&replica);
    let server = Server::bind(
        "127.0.0.1:0",
        vec![
            ("kg".to_owned(), open),
            (
                "ro".to_owned(),
                Engine::open_read_only(dir.join("ro")).unwrap(),
            ),
        ],
        Options {
            threads: 4,
            ..Options::default()
        },
    )
    .unwrap();
    server
        .handle()
        .attach_as("replica", replica, None, Mode::ReadOnly);
    let base = format!("http://{}", server.address());
    server.spawn();
    for (name, writes) in [("kg", true), ("ro", false), ("replica", false)] {
        let ogc = format!("{base}/{name}/ogc");
        let (status, _, conformance) = get(&format!("{ogc}/conformance"));
        assert_eq!(status, 200, "{name}: {conformance}");
        let classes = conformance.to_string();
        assert!(classes.contains("ogcapi-features-1/1.0/conf/core"));
        assert_eq!(classes.contains("ogcapi-features-4"), writes, "{name}");
        let (_, _, api) = get(&format!("{ogc}/api"));
        let post = &api["paths"]["/collections/Platform/items"]["post"];
        assert_eq!(post.is_object(), writes, "{name}: {api}");
        let items = format!("{ogc}/collections/Platform/items");
        let (_, allow, _) = send("OPTIONS", &items, &[], None, &["Allow"]);
        assert_eq!(allow[0].as_deref().unwrap().contains("POST"), writes);
    }
}

#[test]
fn part_4_put_of_the_facets_keeps_the_other_properties() {
    let dir = tripletrail_testdir::tempdir("ogc-part-4-facets");
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:o1 a ex:Operator ; rdfs:label \"Operator One\" .\n\
         ex:p1 a ex:Platform ; ex:operator ex:o1 ; ex:length 120 ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine.clone())],
        Options {
            threads: 4,
            admin_token: Some("t".to_owned()),
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shape = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
        @prefix ex: <http://example.com/> .\n\
        @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
        ex:PlatformShape a sh:NodeShape ; sh:targetClass ex:Platform ; tts:key \"Platform\" ;\n\
          tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
          sh:property [ sh:path ex:operator ; sh:nodeKind sh:IRI ; tts:facet tts:Facet-Values ] ,\n\
            [ sh:path ex:length ; sh:datatype <http://www.w3.org/2001/XMLSchema#integer> ] .\n";
    let saved = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/Platform.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shape);
    assert!(saved.is_ok(), "{saved:?}");
    let p1 = format!("{base}/kg/ogc/collections/Platform/items/http%3A%2F%2Fexample.com%2Fp1");
    // Without `properties`, the facets, with the operator as its label.
    let (status, _, body) = send("GET", &p1, &[], None, &[]);
    assert_eq!(status, 200, "{body}");
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["properties"],
        json!({ "operator": "Operator One" }),
        "{body}"
    );
    // Sent back as read: nothing changes, and the length stays.
    let (status, _, body) = send("PUT", &p1, &[], Some(&feature), &[]);
    assert_eq!(status, 200, "{body}");
    let ask = |q: &str| {
        matches!(
            engine
                .query(&format!("PREFIX ex: <http://example.com/> {q}"))
                .unwrap(),
            tripletrail::oxigraph::sparql::QueryResults::Boolean(true)
        )
    };
    assert!(ask("ASK { ex:p1 ex:operator ex:o1 ; ex:length 120 }"));
}

#[test]
fn part_4_keeps_the_languages_of_texts() {
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:p1 a ex:Platform ; ex:note \"Station\"@en , \"Gare\"@fr ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let p1 = format!("{base}/kg/ogc/collections/Platform/items/http%3A%2F%2Fexample.com%2Fp1");
    let ask = |q: &str| {
        matches!(
            engine
                .query(&format!("PREFIX ex: <http://example.com/> {q}"))
                .unwrap(),
            tripletrail::oxigraph::sparql::QueryResults::Boolean(true)
        )
    };
    let both = "ASK { ex:p1 ex:note \"Station\"@en , \"Gare\"@fr }";
    // Sent back as read: nothing changes.
    let (_, _, body) = send("GET", &format!("{p1}?properties=*"), &[], None, &[]);
    let feature: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        feature["properties"]["note"],
        json!(["Gare", "Station"]),
        "{body}"
    );
    assert_eq!(send("PUT", &p1, &[], Some(&feature), &[]).0, 200);
    assert!(ask(both));
    // A new text, with texts in two languages: which language is unknown, so it is refused.
    let patch = json!({ "properties": { "note": ["Gare", "Station 1"] } });
    let (status, _, body) = send("PATCH", &p1, &[], Some(&patch), &[]);
    assert_eq!(status, 422, "{body}");
    assert!(ask(both));
    // One text left out: the other keeps its language.
    let patch = json!({ "properties": { "note": ["Gare"] } });
    assert_eq!(send("PATCH", &p1, &[], Some(&patch), &[]).0, 200);
    assert!(ask("ASK { ex:p1 ex:note \"Gare\"@fr }"));
    assert!(!ask("ASK { ex:p1 ex:note \"Station\"@en }"));
    // Now one language: a new text takes it.
    let patch = json!({ "properties": { "note": "Gare du Midi" } });
    assert_eq!(send("PATCH", &p1, &[], Some(&patch), &[]).0, 200);
    assert!(ask("ASK { ex:p1 ex:note \"Gare du Midi\"@fr }"));
}

#[test]
fn part_4_takes_the_ids_as_qgis_puts_them_in_the_url() {
    // QGIS appends a feature's id to the items' URL as it is: an IRI with a fragment must not
    // lose it there, nor an `http://` IRI its `//`.
    let ttl = "@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         <http://example.com/rail#p1> a <http://example.com/rail#Platform> ;\n\
           <http://example.com/rail#name> \"P1\" ;\n\
           geo:hasGeometry [ geo:asWKT \"POINT(4.5 50.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let items = format!("{base}/kg/ogc/collections/Platform/items");
    let (_, _, page) = get(&format!("{items}?f=json"));
    let id = page["features"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(id, "http://example.com/rail%23p1");
    let url = format!("{items}/{id}");
    let (_, allow, _) = send("OPTIONS", &url, &[], None, &["Allow"]);
    assert_eq!(
        allow[0].as_deref(),
        Some("GET, HEAD, OPTIONS, PUT, PATCH, DELETE")
    );
    assert_eq!(send("GET", &url, &[], None, &[]).0, 200);
    let patch = json!({ "geometry": { "type": "Point", "coordinates": [4.6, 50.6] } });
    let (status, _, body) = send("PATCH", &url, &[], Some(&patch), &[]);
    assert_eq!(status, 200, "{body}");
    assert!(matches!(
        engine
            .query(
                "ASK { <http://example.com/rail#p1> <http://www.opengis.net/ont/geosparql#hasGeometry>/<http://www.opengis.net/ont/geosparql#asWKT> ?w FILTER(STR(?w) = \"POINT(4.6 50.6)\") }"
            )
            .unwrap(),
        tripletrail::oxigraph::sparql::QueryResults::Boolean(true)
    ));
    // The percent-encoded id, as the features' own links give it, names the same feature.
    let (_, _, feature) = get(&format!("{url}?f=json"));
    let own = href(&feature["links"], "self").unwrap();
    assert!(
        own.contains("http%3A%2F%2Fexample.com%2Frail%2523p1"),
        "{own}"
    );
    assert_eq!(get(&own).0, 200);
    // A new feature's Location ends in its id, which QGIS reads back.
    let new = json!({ "type": "Feature", "id": "http://example.com/rail#p2", "geometry": null, "properties": { "name": "P2" } });
    let (status, place, body) = send("POST", &items, &[], Some(&new), &["Location"]);
    assert_eq!(status, 201, "{body}");
    let location = place[0].clone().unwrap();
    let created = &location[location.rfind("/items/").unwrap() + 7..];
    assert_eq!(
        send("GET", &format!("{items}/{created}"), &[], None, &[]).0,
        200
    );
}

/// #1747: a new geometry is written in the coordinate system the class's geometries are in, so
/// that a layer kept in Lambert 72 does not get features in WGS 84; in WGS 84 when they are in
/// several. Read from the geometries here, and from the spatial index in the next test.
#[test]
fn a_new_geometry_takes_the_coordinate_system_of_its_class() {
    const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0";
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:elsewhere geo:hasGeometry [ geo:asWKT \"POINT(4.4 50.9)\"^^geo:wktLiteral ] .\n",
    );
    for (class, geometry) in [
        ("Platform", format!("<{EPSG}/31370> POINT(149000 170000)")),
        ("Platform", format!("<{EPSG}/31370> POINT(150000 171000)")),
        ("Stop", "POINT(4.35 50.85)".to_owned()),
        ("Sign", format!("<{EPSG}/4326> POINT(50.85 4.35)")),
        (
            "Plan",
            "<http://example.com/local-grid> POINT(1 2)".to_owned(),
        ),
    ] {
        ttl.push_str(&format!(
            "[] a ex:{class} ; geo:hasGeometry [ geo:asWKT \"{geometry}\"^^geo:wktLiteral ] .\n"
        ));
    }
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let collections = format!("{base}/kg/ogc/collections");
    let mut n = 0;
    // Adds a feature and gives the WKT written for it, or the refusal.
    let mut add = |class: &str, at: [f64; 2]| -> Result<String, (u16, String)> {
        n += 1;
        let feature = json!({ "type": "Feature", "id": format!("http://example.com/new{n}"),
            "geometry": { "type": "Point", "coordinates": at }, "properties": {} });
        let items = format!("{collections}/{class}/items");
        let (status, place, body) = send("POST", &items, &[], Some(&feature), &["Location"]);
        if status != 201 {
            return Err((status, body));
        }
        let location = place[0].clone().expect("a Location");
        let id = location.rsplit('/').next().unwrap();
        let iri = id.replace("%3A", ":").replace("%2F", "/");
        Ok(wkt_of(&engine, &iri))
    };
    let update = |text: &str| {
        engine
            .update(&format!(
                "PREFIX ex: <http://example.com/> \
                 PREFIX geo: <http://www.opengis.net/ont/geosparql#> {text}"
            ))
            .unwrap();
    };
    let lambert = |wkt: &str| wkt.starts_with(&format!("<{EPSG}/31370> POINT(14"));
    let brussels = [4.35, 50.85];

    for _ in 0..2 {
        let wkt = add("Platform", brussels).unwrap();
        assert!(lambert(&wkt), "{wkt}");
    }
    assert_eq!(add("Stop", brussels).unwrap(), "POINT(4.35 50.85)");
    // The axis order of EPSG:4326 is latitude, longitude.
    assert_eq!(
        add("Sign", brussels).unwrap(),
        format!("<{EPSG}/4326> POINT(50.85 4.35)")
    );

    // Refused, with the system's name and why: a point outside what it can hold, and a system
    // that cannot be converted to.
    let (status, why) = add("Platform", [4.35, -90.0]).unwrap_err();
    assert_eq!(status, 422, "{why}");
    assert!(
        why.contains("EPSG:31370 (BD72 / Belgian Lambert 72)") && why.contains("lies outside"),
        "{why}"
    );
    let (status, why) = add("Plan", brussels).unwrap_err();
    assert_eq!(status, 422, "{why}");
    assert!(
        why.contains("<http://example.com/local-grid>") && why.contains("cannot convert"),
        "{why}"
    );

    // A feature that comes to the class in another system, whichever of its triples is the one
    // written, makes it several: WGS 84. Without it, it is one again.
    for (link, unlink) in [
        (
            "INSERT DATA { ex:x a ex:Platform ; geo:hasGeometry ex:xg . ex:xg geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral }",
            "DELETE DATA { ex:x a ex:Platform }",
        ),
        (
            "INSERT DATA { ex:x a ex:Platform }",
            "DELETE DATA { ex:x geo:hasGeometry ex:xg }",
        ),
        (
            "INSERT DATA { ex:x geo:hasGeometry ex:xg }",
            "DELETE DATA { ex:xg geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral }",
        ),
        (
            "INSERT DATA { ex:xg geo:asWKT \"POINT(4 50)\"^^geo:wktLiteral }",
            "DELETE WHERE { ex:x ?p ?o }",
        ),
    ] {
        update(link);
        assert_eq!(
            add("Platform", brussels).unwrap(),
            "POINT(4.35 50.85)",
            "{link}"
        );
        // Those just added in WGS 84 go too.
        update(&format!(
            "DELETE {{ ?f a ex:Platform }} WHERE {{ ?f a ex:Platform ; geo:hasGeometry/geo:asWKT ?w \
             FILTER(STR(?w) = \"POINT(4.35 50.85)\") }} ; {unlink}"
        ));
        let wkt = add("Platform", brussels).unwrap();
        assert!(lambert(&wkt), "{unlink}: {wkt}");
    }
}

/// #2281: a feature is given and written with its heights, in every coordinate system, and a
/// client that knows none and sends the geometry back in 2-D does not remove them.
#[test]
fn features_keep_their_heights() {
    const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0";
    let ttl = "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:a a ex:Stop ; geo:hasGeometry [ geo:asWKT \"POINT Z(4.35 50.85 12.5)\"^^geo:wktLiteral ] .\n";
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
    let base = start(engine.clone());
    let items = format!("{base}/kg/ogc/collections/Stop/items");
    let item = format!("{items}/http%3A%2F%2Fexample.com%2Fa");
    assert_eq!(
        get(&item).2["geometry"]["coordinates"],
        json!([4.35, 50.85, 12.5])
    );
    assert_eq!(
        get(&format!("{item}?crs={EPSG}/4326")).2["geometry"]["coordinates"],
        json!([50.85, 4.35, 12.5])
    );
    for (sent, stored) in [
        (json!([4.35, 50.85]), "POINT Z(4.35 50.85 12.5)"),
        (json!([4.36, 50.85, 13]), "POINT Z(4.36 50.85 13)"),
        (json!([4.37, 50.85]), "POINT(4.37 50.85)"),
    ] {
        let change = json!({ "geometry": { "type": "Point", "coordinates": sent } });
        let (status, _, body) = send("PATCH", &item, &[], Some(&change), &[]);
        assert!((200..300).contains(&status), "{status} {body}");
        assert_eq!(wkt_of(&engine, "http://example.com/a"), stored);
    }
}

/// #1747: `storageCrs` names the system the data is in when it is one that `crs` offers (Part 2
/// allows no other), and is left out else.
#[test]
fn storage_crs_is_what_the_geometries_are_in() {
    const EPSG: &str = "http://www.opengis.net/def/crs/EPSG/0";
    for (geometries, stored) in [
        (
            vec!["POINT(4 50)".to_owned()],
            Some("http://www.opengis.net/def/crs/OGC/1.3/CRS84".to_owned()),
        ),
        (
            vec![format!("<{EPSG}/3857> POINT(500000 6500000)")],
            Some(format!("{EPSG}/3857")),
        ),
        (vec![format!("<{EPSG}/31370> POINT(149000 170000)")], None),
        (
            vec![
                "POINT(4 50)".to_owned(),
                format!("<{EPSG}/4326> POINT(50 4)"),
            ],
            None,
        ),
    ] {
        let mut ttl = String::from(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
        );
        for g in &geometries {
            ttl.push_str(&format!(
                "[] a ex:Site ; geo:hasGeometry [ geo:asWKT \"{g}\"^^geo:wktLiteral ] .\n"
            ));
        }
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        // With the index built, a class in one system is told from one geometry.
        engine.spatial_index().unwrap();
        let base = start(engine.clone());
        let url = format!("{base}/kg/ogc/collections/Site");
        let site = with_extent(&url);
        assert_eq!(site["storageCrs"].as_str(), stored.as_deref(), "{site}");
        let new = json!({ "type": "Feature", "id": "http://example.com/new",
            "geometry": { "type": "Point", "coordinates": [4.35, 50.85] }, "properties": {} });
        let (status, _, body) = send("POST", &format!("{url}/items"), &[], Some(&new), &[]);
        assert_eq!(status, 201, "{body}");
        let wkt = wkt_of(&engine, "http://example.com/new");
        let system = |wkt: &str| wkt.split_once('>').map(|(iri, _)| iri.to_owned());
        let expected = match geometries.as_slice() {
            [one] => system(one),
            _ => None,
        };
        assert_eq!(system(&wkt), expected, "{wkt}");
    }
}

/// #1747: a class that lost all its geometries gets WGS 84 again, whether or not the system it
/// was in was looked up before.
#[test]
fn an_emptied_class_does_not_keep_its_coordinate_system() {
    const LAMBERT: &str = "<http://www.opengis.net/def/crs/EPSG/0/31370>";
    for indexed in [false, true] {
        let ttl = format!(
            "@prefix ex: <http://example.com/> .\n\
             @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
             ex:a a ex:Site ; geo:hasGeometry [ geo:asWKT \"{LAMBERT} POINT(149000 170000)\"^^geo:wktLiteral ] .\n\
             ex:b a ex:Site ; geo:hasGeometry [ geo:asWKT \"{LAMBERT} POINT(150000 171000)\"^^geo:wktLiteral ] .\n"
        );
        let engine = Engine::new_tripletrail();
        engine.load(RdfFormat::Turtle, ttl.as_bytes()).unwrap();
        if indexed {
            engine.spatial_index().unwrap();
        }
        let dir = tripletrail_testdir::tempdir("ogc-emptied-class");
        let server = Server::bind(
            "127.0.0.1:0",
            vec![("kg".to_owned(), engine.clone())],
            Options {
                threads: 4,
                admin_token: Some("t".to_owned()),
                location: Some(dir.join("data")),
                ..Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        // Shapes of its own, so that the class stays a collection without features.
        ureq::post(&format!("{base}/$/datasets/kg/shapes/customise"))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap();
        let items = format!("{base}/kg/ogc/collections/Site/items");
        let add = |name: &str| -> String {
            let iri = format!("http://example.com/{name}");
            let new = json!({ "type": "Feature", "id": iri,
                "geometry": { "type": "Point", "coordinates": [4.35, 50.85] }, "properties": {} });
            let (status, _, body) = send("POST", &items, &[], Some(&new), &[]);
            assert_eq!(status, 201, "{body}");
            wkt_of(&engine, &iri)
        };
        assert!(add("new1").starts_with(LAMBERT));
        for name in ["a", "b", "new1"] {
            let one = format!("{items}/http%3A%2F%2Fexample.com%2F{name}");
            assert_eq!(send("DELETE", &one, &[], None, &[]).0, 204, "{name}");
        }
        assert_eq!(add("new2"), "POINT(4.35 50.85)", "indexed: {indexed}");
    }
}

/// The WKT of a resource's geometry.
fn wkt_of(engine: &Engine, iri: &str) -> String {
    let query = format!(
        "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
         SELECT (STR(?w) AS ?t) WHERE {{ <{iri}> geo:hasGeometry/geo:asWKT ?w }}"
    );
    let tripletrail::oxigraph::sparql::QueryResults::Solutions(rows) =
        engine.query(&query).unwrap()
    else {
        panic!("no solutions")
    };
    let texts: Vec<String> = rows
        .map(|r| match r.unwrap().get("t") {
            Some(tripletrail::oxigraph::model::Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(texts.len(), 1, "{iri}: {texts:?}");
    texts[0].clone()
}
