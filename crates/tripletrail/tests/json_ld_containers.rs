//! JSON-LD terms with a `@container`: what a value in one is read as, and that no document ends
//! in a panic.

use tripletrail::oxigraph::io::{JsonLdProfile, JsonLdProfileSet, RdfFormat, RdfParser};
use tripletrail::oxigraph::model::Quad;

/// Reads in every mode a document can be read in. An error is an answer, a panic is not.
fn read_in_all_modes(document: &str) -> Vec<Result<Vec<Quad>, String>> {
    let mut results = Vec::new();
    for profile in [
        JsonLdProfileSet::empty(),
        JsonLdProfileSet::from(JsonLdProfile::Streaming),
    ] {
        for lenient in [false, true] {
            let mut parser = RdfParser::from_format(RdfFormat::JsonLd { profile });
            if lenient {
                parser = parser.lenient();
            }
            let read = || {
                parser
                    .for_slice(document)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())
            };
            results.push(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(read))
                    .unwrap_or_else(|_| panic!("lenient: {lenient}, {profile:?}: {document}")),
            );
        }
    }
    results
}

#[test]
fn a_graph_container_takes_a_set_or_a_list() {
    let document = |value: &str| {
        format!(
            r#"{{"@context":{{"e":"http://e/","g":{{"@id":"e:g","@container":"@graph"}}}},"@id":"e:s","g":{value}}}"#
        )
    };
    let node = r#"{"@id":"e:a","e:p":{"@id":"e:b"}}"#;
    // The node is in the graph that `e:g` names, in a set or a list as on its own.
    for value in [
        node.to_owned(),
        format!("[{node}]"),
        format!(r#"{{"@set":{node}}}"#),
        format!(r#"{{"@set":["x",{node}]}}"#),
        format!(r#"{{"@list":[{node},1]}}"#),
    ] {
        for quads in read_in_all_modes(&document(&value)) {
            let quads = quads.unwrap_or_else(|e| panic!("{value}: {e}"));
            assert_eq!(quads.len(), 2, "{value}: {quads:?}");
            let link = quads
                .iter()
                .find(|q| q.predicate.as_str() == "http://e/g")
                .unwrap();
            let inner = quads
                .iter()
                .find(|q| q.predicate.as_str() == "http://e/p")
                .unwrap();
            assert_eq!(link.object.to_string(), inner.graph_name.to_string());
            assert_eq!(inner.subject.to_string(), "<http://e/a>");
        }
    }
    // Values are not statements of a graph.
    for value in [r#"{"@set":"x"}"#, r#"{"@list":1}"#, r#"{"@value":1}"#] {
        for quads in read_in_all_modes(&document(value)) {
            assert_eq!(quads.unwrap().len(), 1, "{value}");
        }
    }
}

#[test]
fn a_type_container_may_be_a_set() {
    for container in [r#""@type""#, r#"["@type","@set"]"#, r#"["@set","@type"]"#] {
        let document = format!(
            r#"{{"@context":{{"t":{{"@id":"http://e/t","@container":{container}}}}},
                "@id":"http://e/s","t":{{"http://e/C":[{{"@id":"http://e/a"}}]}}}}"#
        );
        // Without the streaming profile, which wants the type before the id.
        for quads in read_in_all_modes(&document).into_iter().take(2) {
            let mut quads: Vec<_> = quads
                .unwrap_or_else(|e| panic!("{container}: {e}"))
                .iter()
                .map(ToString::to_string)
                .collect();
            quads.sort();
            assert_eq!(
                quads,
                [
                    "<http://e/a> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://e/C>",
                    "<http://e/s> <http://e/t> <http://e/a>",
                ],
                "{container}"
            );
        }
    }
}

/// Random documents, with every container and keyword wherever a value can be.
#[test]
fn no_container_makes_a_read_panic() {
    struct Random(u64);
    impl Random {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as usize % n
        }
        fn pick(&mut self, of: &[&str]) -> String {
            of[self.below(of.len())].to_owned()
        }
        fn value(&mut self, depth: usize) -> String {
            let scalars = [
                "null", "true", "1", "1.5", r#""x""#, r#""e:x""#, r#""""#, r#""_:b""#, "[]", "{}",
            ];
            if depth == 0 {
                return self.pick(&scalars);
            }
            match self.below(8) {
                0 | 1 => self.pick(&scalars),
                2 | 3 => {
                    let items: Vec<_> = (0..self.below(4)).map(|_| self.value(depth - 1)).collect();
                    format!("[{}]", items.join(","))
                }
                _ => self.object(depth - 1),
            }
        }
        fn object(&mut self, depth: usize) -> String {
            let keys = [
                "@id",
                "@type",
                "@graph",
                "@set",
                "@list",
                "@value",
                "@language",
                "@direction",
                "@index",
                "@included",
                "@reverse",
                "@nest",
                "@none",
                "e:p",
                "en",
                "c0",
                "c1",
                "c2",
                "c3",
                "c4",
                "c5",
                "c6",
                "c7",
                "c8",
                "c9",
                "c10",
                "c11",
                "c12",
                "c13",
                "c14",
                "r",
                "j",
                "c4",
                "c5",
                "c6",
                "c7",
                "c8",
                "c9",
            ];
            let members: Vec<_> = (0..self.below(4))
                .map(|_| {
                    let key = self.pick(&keys);
                    let value = if key == "@id" || key == "@type" && self.below(4) > 0 {
                        r#""e:n""#.to_owned()
                    } else {
                        self.value(depth)
                    };
                    format!(r#""{key}":{value}"#)
                })
                .collect();
            format!("{{{}}}", members.join(","))
        }
    }

    let containers = [
        r#""@list""#,
        r#""@set""#,
        r#""@language""#,
        r#"["@language","@set"]"#,
        r#""@graph""#,
        r#"["@graph","@set"]"#,
        r#"["@graph","@id"]"#,
        r#"["@graph","@id","@set"]"#,
        r#"["@graph","@index"]"#,
        r#"["@graph","@index","@set"]"#,
        r#""@index""#,
        r#"["@index","@set"]"#,
        r#""@id""#,
        r#""@type""#,
        r#"["@type","@set"]"#,
    ];
    let terms: String = containers
        .iter()
        .enumerate()
        .map(|(i, c)| format!(r#","c{i}":{{"@id":"e:c{i}","@container":{c}}}"#))
        .collect();
    let context = format!(
        r#"{{"@version":1.1,"e":"http://e/"{terms},"r":{{"@reverse":"e:r"}},"j":{{"@id":"e:j","@type":"@json"}}}}"#
    );
    let mut random = Random(0x2539);
    let (mut statements, mut errors) = (0, 0);
    for _ in 0..3_000 {
        let object = random.object(4);
        let rest = object[1..].to_owned();
        let comma = if rest == "}" { "" } else { "," };
        let document = format!(r#"{{"@context":{context}{comma}{rest}"#);
        for result in read_in_all_modes(&document) {
            match result {
                Ok(quads) => statements += quads.len(),
                Err(_) => errors += 1,
            }
        }
    }
    // The documents are neither all refused nor all empty.
    assert!(
        statements > 1_000 && errors > 1_000,
        "{statements} {errors}"
    );
}
