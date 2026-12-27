//! JSON-LD whose objects nest: read in time that follows the size of the document, with the
//! same statements wherever in an object its context, type and id are.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};
use tripletrail::oxigraph::io::{JsonLdProfileSet, RdfFormat, RdfParser};
use tripletrail::oxigraph::model::Quad;

fn read(document: &str) -> Vec<Quad> {
    RdfParser::from_format(RdfFormat::JsonLd {
        profile: JsonLdProfileSet::empty(),
    })
    .for_slice(document)
    .collect::<Result<_, _>>()
    .unwrap()
}

fn lines(document: &str) -> BTreeSet<String> {
    read(document).iter().map(ToString::to_string).collect()
}

/// `objects` objects, each `levels` deep.
fn document(objects: usize, levels: usize) -> String {
    let one = format!("{}1{}", r#"{"e:p":"#.repeat(levels), "}".repeat(levels));
    format!(
        r#"{{"@context":{{"e":"http://e/"}},"@graph":[{}]}}"#,
        vec![one; objects].join(",")
    )
}

#[test]
fn deep_objects_take_no_longer_than_flat_ones() {
    let time = |document: &str| {
        (0..3)
            .map(|_| {
                let start = Instant::now();
                assert_eq!(read(document).len(), 24_000);
                start.elapsed()
            })
            .min()
            .unwrap()
    };
    let (flat, deep) = (time(&document(24_000, 1)), time(&document(200, 120)));
    // It was seven times as long, and grew with the depth.
    assert!(
        deep < flat * 3 + Duration::from_millis(20),
        "{deep:?} for 120 levels, {flat:?} for one"
    );
}

#[test]
fn keys_mean_the_same_in_any_order_at_any_depth() {
    // The context, type and id of each object first, and last.
    let first = r#"{"@context":{"e":"http://e/","T":{"@id":"e:T","@context":{"p":"e:Tp"}},"in":{"@id":"e:in","@container":"@id"}},
        "@id":"e:a","e:q":[
          {"@context":{"p":"e:one"},"@id":"e:b","p":{"@context":{"p":"e:two"},"@type":"e:C","@id":"e:c","p":[{"@id":"e:d","p":"x"},"y"]}},
          {"@type":"T","@id":"e:t","p":{"@id":"e:u","p":{"@id":"e:v","e:r":1}}}],
        "in":{"e:k":{"e:r":{"@id":"e:l","e:r":[2,{"@id":"e:m","e:r":3}]}}}}"#;
    let last = r#"{"in":{"e:k":{"e:r":{"e:r":[2,{"e:r":3,"@id":"e:m"}],"@id":"e:l"}}},
        "e:q":[
          {"p":{"p":[{"p":"x","@id":"e:d"},"y"],"@id":"e:c","@type":"e:C","@context":{"p":"e:two"}},"@id":"e:b","@context":{"p":"e:one"}},
          {"p":{"p":{"e:r":1,"@id":"e:v"},"@id":"e:u"},"@id":"e:t","@type":"T"}],
        "@id":"e:a",
        "@context":{"e":"http://e/","T":{"@id":"e:T","@context":{"p":"e:Tp"}},"in":{"@id":"e:in","@container":"@id"}}}"#;
    // `e:t`'s type gives `p` a meaning for its own keys only: `e:u` has no such key.
    let expected: BTreeSet<String> = [
        "a in k", "k r l", "l r 2", "l r m", "m r 3", "a q b", "b one c", "c a C", "c two d",
        "d two x", "c two y", "a q t", "t a T", "t Tp u",
    ]
    .iter()
    .map(|s| {
        let [s, p, o] = s.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{s}")
        };
        let p = match p {
            "a" => "http://www.w3.org/1999/02/22-rdf-syntax-ns#type".to_owned(),
            p => format!("http://e/{p}"),
        };
        let o = match o {
            "x" | "y" => format!("\"{o}\""),
            n if n.parse::<u8>().is_ok() => {
                format!("\"{n}\"^^<http://www.w3.org/2001/XMLSchema#integer>")
            }
            o => format!("<http://e/{o}>"),
        };
        format!("<http://e/{s}> <{p}> {o}")
    })
    .collect();
    assert_eq!(lines(first), expected);
    assert_eq!(lines(last), expected);
}
