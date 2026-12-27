//! More than one facet value per feature in a vector tile (#589): `prop.{collection}={key}`,
//! and the value a tile gives a feature with several values of a facet.

use std::collections::HashMap;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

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

/// Each feature of a tile's layers by its `iri` property, with its other properties (all
/// strings here).
fn features(tile: &[u8]) -> HashMap<String, HashMap<String, String>> {
    let mut out = HashMap::new();
    for (f, _, layer) in fields(tile) {
        if f != 3 {
            continue;
        }
        let layer = fields(layer);
        let keys: Vec<String> = layer
            .iter()
            .filter(|x| x.0 == 3)
            .map(|x| String::from_utf8(x.2.to_vec()).unwrap())
            .collect();
        let values: Vec<String> = layer
            .iter()
            .filter(|x| x.0 == 4)
            .map(|x| {
                let string = fields(x.2).into_iter().find(|v| v.0 == 1).unwrap().2;
                String::from_utf8(string.to_vec()).unwrap()
            })
            .collect();
        for (lf, _, feature) in &layer {
            if *lf != 2 {
                continue;
            }
            let tags = fields(feature).into_iter().find(|x| x.0 == 2).unwrap().2;
            let (mut i, mut ids) = (0, Vec::new());
            while i < tags.len() {
                ids.push(usize::try_from(varint(tags, &mut i)).unwrap());
            }
            let mut properties: HashMap<String, String> = ids
                .chunks(2)
                .map(|kv| (keys[kv[0]].clone(), values[kv[1]].clone()))
                .collect();
            let iri = properties.remove("iri").unwrap();
            out.insert(iri, properties);
        }
    }
    out
}

fn tile(url: &str) -> Vec<u8> {
    let r = ureq::get(url).call().unwrap();
    assert_eq!(r.status(), 200);
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
    body
}

#[test]
fn a_tile_carries_several_facets_and_marks_a_feature_with_several_values() {
    // Track 0 has two gauges and two speeds, track 1 one of each, track 2 none.
    let ttl = "@prefix ex: <http://example.com/> .\n\
               @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
               ex:t0 a ex:Track ; ex:gauge ex:standard , ex:broad ; ex:speed 80 , 120 ;\n\
               \x20 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.30 50.80, 4.32 50.81)\"^^geo:wktLiteral ] .\n\
               ex:t1 a ex:Track ; ex:gauge ex:standard ; ex:speed 160 ;\n\
               \x20 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.33 50.80, 4.35 50.81)\"^^geo:wktLiteral ] .\n\
               ex:t2 a ex:Track ;\n\
               \x20 geo:hasGeometry [ geo:asWKT \"LINESTRING(4.36 50.80, 4.38 50.81)\"^^geo:wktLiteral ] .\n";
    let dir = tripletrail_testdir::tempdir("tile-props");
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
    let root = format!("http://{}", server.address());
    let base = format!("{root}/kg/tiles");
    server.spawn();
    let shapes = "@prefix ex: <http://example.com/> .\n\
                  @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
                  @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
                  @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n\
                  ex:TrackShape a sh:NodeShape ; sh:targetClass ex:Track ; tts:key \"Track\" ;\n\
                    tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ; sh:order 0 ] ;\n\
                    sh:property [ sh:path ex:gauge ; tts:key \"gauge\" ; tts:facet tts:Facet-Values ] ,\n\
                      [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] .\n";
    ureq::put(&format!("{root}/$/datasets/kg/shapes/files/Track.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(shapes)
        .unwrap();
    let (t0, t1, t2) = (
        "http://example.com/t0",
        "http://example.com/t1",
        "http://example.com/t2",
    );
    // The tile of zoom `z` that holds the tracks.
    let at = |z: u32| {
        let n = f64::from(1u32 << z);
        let x = ((4.31 + 180.0) / 360.0 * n) as u32;
        let lat = 50.805f64.to_radians();
        let y =
            ((1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n) as u32;
        format!("{z}/{x}/{y}")
    };
    let z10 = at(10);
    let plain = tile(&format!("{base}/all/{z10}.mvt"));
    let drawn = features(&plain);
    assert_eq!(drawn.len(), 3);
    assert!(drawn.values().all(HashMap::is_empty), "{drawn:?}");
    // Coloured by speed, with the gauge too: each one a property, the gauge named after its
    // key; track 0's two gauges are `__mixed__`, its speed the highest.
    let both = features(&tile(&format!(
        "{base}/all/{z10}.mvt?color.Track=speed&prop.Track=gauge"
    )));
    let props = |f: &HashMap<String, HashMap<String, String>>, iri: &str| {
        let mut p: Vec<(String, String)> = f[iri].clone().into_iter().collect();
        p.sort();
        p
    };
    let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
    assert_eq!(
        props(&both, t0),
        [pair("gauge", "__mixed__"), pair("value", "120")]
    );
    assert_eq!(
        props(&both, t1),
        [
            pair("gauge", "http://example.com/standard"),
            pair("value", "160")
        ]
    );
    assert!(both[t2].is_empty());
    // `prop.` repeated, without a colour; a range facet's value is its highest number.
    let two = features(&tile(&format!(
        "{base}/all/{z10}.mvt?prop.Track=speed&prop.Track=gauge"
    )));
    assert_eq!(
        props(&two, t0),
        [pair("gauge", "__mixed__"), pair("speed", "120")]
    );
    // The colour by a values facet marks track 0 the same way, at every zoom.
    for z in [9, 10, 14] {
        let coloured = features(&tile(&format!(
            "{base}/all/{}.mvt?color.Track=gauge&prop.Track=gauge",
            at(z)
        )));
        assert_eq!(
            props(&coloured, t0),
            [pair("gauge", "__mixed__"), pair("value", "__mixed__")],
            "z{z}"
        );
    }
    // On the collection's own tile, `prop` bare.
    let own = features(&tile(&format!("{base}/Track/{z10}.mvt?prop=gauge")));
    assert_eq!(props(&own, t0), [pair("gauge", "__mixed__")]);
    // A key that is no facet is left out, as for `color.`: the tile is the plain one.
    assert_eq!(
        tile(&format!("{base}/all/{z10}.mvt?prop.Track=nope")),
        plain
    );
}

/// `combinations=true` (#2369): a tile carries all values of a feature as one text, and the facets
/// count these texts.
#[test]
fn a_tile_carries_the_combination_of_values_and_the_facets_count_them() {
    let line = |i: usize| {
        let x = 4.30 + i as f64 * 0.003;
        format!(
            "geo:hasGeometry [ geo:asWKT \"LINESTRING({x} 50.80, {} 50.81)\"^^geo:wktLiteral ]",
            x + 0.002
        )
    };
    let tracks = [
        "ex:system ex:A , ex:B",
        "ex:system ex:B , ex:A ; ex:speed 80",
        "ex:system ex:A",
        "ex:system ex:A , ex:B , \"b|c\" ; ex:speed 120",
        "ex:system \"x\\u001Fy\"",
        "ex:speed 160",
    ];
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         ex:A <http://www.w3.org/2000/01/rdf-schema#label> \"System A\" .\n",
    );
    for (i, t) in tracks.iter().enumerate() {
        ttl += &format!("ex:t{i} a ex:Track ; {t} ; {} .\n", line(i));
    }
    ttl += &format!(
        "ex:s0 a ex:Siding ; ex:system ex:A , ex:B ; {} .\n",
        line(7)
    );
    // Outside CRS84: no facet index.
    ttl += "ex:p0 a ex:Post ; ex:system ex:A , ex:B ; geo:hasGeometry [ geo:asWKT \
            \"<http://www.opengis.net/def/crs/EPSG/0/31370> POINT(149000 170000)\"^^geo:wktLiteral ] .\n";
    let dir = tripletrail_testdir::tempdir("tile-combinations");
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
    let root = format!("http://{}", server.address());
    let base = format!("{root}/kg/tiles");
    let handle = server.handle();
    server.spawn();
    let shape = |class: &str| {
        format!(
            "ex:{class}Shape a sh:NodeShape ; sh:targetClass ex:{class} ; tts:key \"{class}\" ;\n\
               tts:geometry [ sh:path ( geo:hasGeometry geo:asWKT ) ] ;\n\
               sh:property [ sh:path ex:system ; tts:key \"system\" ; tts:facet tts:Facet-Values ] ,\n\
                 [ sh:path ex:speed ; tts:key \"speed\" ; tts:facet tts:Facet-Range ] .\n"
        )
    };
    let shapes = format!(
        "@prefix ex: <http://example.com/> .\n\
         @prefix geo: <http://www.opengis.net/ont/geosparql#> .\n\
         @prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         @prefix tts: <http://w3id.org/tripletrail/shapes#> .\n{}{}{}",
        shape("Track"),
        shape("Siding"),
        shape("Post")
    );
    ureq::put(&format!("{root}/$/datasets/kg/shapes/files/mine.ttl"))
        .set("Authorization", "Bearer t")
        .send_string(&shapes)
        .unwrap();
    handle.warm_map("kg").unwrap();
    let json = |path: &str| -> serde_json::Value {
        let answer = ureq::get(&format!("{base}/{path}")).call().unwrap();
        serde_json::from_str(&answer.into_string().unwrap()).unwrap()
    };
    let system = |answer: &serde_json::Value| {
        let facets = answer["facets"].as_array().unwrap();
        facets
            .iter()
            .find(|f| f["key"] == "system")
            .unwrap()
            .clone()
    };
    let (a, b) = ("http://example.com/A", "http://example.com/B");
    let both = format!("\u{1f}{a}\u{1f}{b}\u{1f}");
    let three = format!("\u{1f}b|c\u{1f}{a}\u{1f}{b}\u{1f}");
    let only = format!("\u{1f}{a}\u{1f}");

    let z10 = "Track/10/524/343.mvt";
    let url = format!("{base}/{z10}?color=system&prop=speed");
    let before = tile(&url);
    let drawn = features(&tile(&format!("{url}&combinations=true")));
    // Kept apart from the tile without them.
    assert_eq!(tile(&url), before);
    assert_eq!(
        features(&before)["http://example.com/t0"]["value"],
        "__mixed__"
    );
    assert_eq!(features(&before)["http://example.com/t2"]["value"], a);
    let value = |i: usize| drawn[&format!("http://example.com/t{i}")].get("value");
    assert_eq!(value(0), Some(&both));
    assert_eq!(value(1), Some(&both));
    assert_eq!(value(2), Some(&only));
    assert_eq!(value(3), Some(&three));
    assert_eq!(value(4).unwrap(), "__mixed__");
    assert_eq!(value(5), None);
    // A range facet keeps its highest number.
    assert_eq!(drawn["http://example.com/t3"]["speed"], "120");

    // The facets: without the parameter as before, with it the same and the combinations.
    let plain = json("facets/Track");
    let answer = json("facets/Track?combinations=true");
    let mut without = answer.clone();
    for f in without["facets"].as_array_mut().unwrap() {
        let f = f.as_object_mut().unwrap();
        assert_eq!(f.remove("combinations").is_some(), f["key"] == "system");
        f.remove("moreCombinations");
    }
    assert_eq!(without, plain);
    assert_eq!(json("facets/Track"), plain, "kept apart");
    let found = system(&answer);
    assert_eq!(found["moreCombinations"], false);
    let labelled = |v: &str, l: Option<&str>| serde_json::json!({ "value": v, "label": l });
    assert_eq!(
        found["combinations"],
        serde_json::json!([
            { "value": both, "values": [labelled(a, Some("System A")), labelled(b, None)], "count": 2 },
            { "value": three, "values": [labelled("b|c", None), labelled(a, Some("System A")), labelled(b, None)], "count": 1 },
            { "value": only, "values": [labelled(a, Some("System A"))], "count": 1 },
            { "value": "__mixed__", "values": null, "count": 1 },
        ])
    );
    // With the lengths, they and `missing` add up to the whole.
    let measured = json("facets/Track?combinations=true&measure=length&missing=true");
    let found = system(&measured);
    let parts = found["combinations"].as_array().unwrap();
    let sum = |key: &str, of: fn(&serde_json::Value) -> f64| {
        parts.iter().map(|c| of(&c[key])).sum::<f64>() + of(&found["missing"][key])
    };
    let number = |v: &serde_json::Value| v.as_f64().unwrap();
    assert_eq!(sum("count", number), 6.0);
    assert!(
        (sum("km", number) - number(&measured["km"])).abs() < 0.005,
        "{found}"
    );
    // Under the facet's own filter too, as the legend of a filtered map.
    let kept = json("facets/Track?combinations=true&filtered=true&speed.min=100");
    let kept = system(&kept)["combinations"].clone();
    assert_eq!(
        (kept.as_array().unwrap().len(), &kept[0]["value"]),
        (1, &three.into())
    );

    let in_shared = |answer: &serde_json::Value| {
        let shared = answer["shared"].as_array().unwrap();
        shared
            .iter()
            .find(|f| f["key"] == "system")
            .unwrap()
            .clone()
    };
    // Several collections: added up by their text.
    let shared = json("facets?collection=Track&collection=Siding&combinations=true");
    let shared = in_shared(&shared);
    assert_eq!(shared["combinations"][0]["count"], 3);
    assert_eq!(shared["combinations"][0]["values"][0]["label"], "System A");
    assert_eq!(shared["moreCombinations"], false);
    // Without a facet index there are none, and none shared with it.
    let posts = system(&json("facets/Post?combinations=true"));
    assert!(
        posts["combinations"].is_null() && posts.get("combinations").is_some(),
        "{posts}"
    );
    let shared = json("facets?collection=Track&collection=Post&combinations=true");
    let shared = in_shared(&shared);
    assert!(shared["combinations"].is_null() && shared.get("combinations").is_some());

    for path in [format!("{z10}?color=system&"), "facets/Track?".to_owned()] {
        match ureq::get(&format!("{base}/{path}combinations=yes")).call() {
            Err(ureq::Error::Status(400, r)) => {
                assert_eq!(
                    r.into_string().unwrap().trim(),
                    "combinations: yes is not true"
                );
            }
            other => panic!("{path}: {other:?}"),
        }
    }
}
