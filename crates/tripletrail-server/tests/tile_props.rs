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
