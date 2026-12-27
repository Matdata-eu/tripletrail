//! RDF4J's `sesame:directType`, `sesame:directSubClassOf` and `sesame:directSubPropertyOf`
//! (#2292): the nearest classes and properties, with an entailment kept or without.

use std::collections::BTreeSet;
use std::fmt::Write;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::model::{NamedNode, Term};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::store::entail::Regime;

const PREFIXES: &str = "\
    PREFIX : <http://example.org/>\n\
    PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>\n\
    PREFIX owl: <http://www.w3.org/2002/07/owl#>\n\
    PREFIX sesame: <http://www.openrdf.org/schema/sesame#>\n";

/// `data` in both stores without an entailment, and in TripleTrail's with each one kept.
fn engines(data: &str) -> Vec<(String, Engine)> {
    let mut out = vec![
        ("oxigraph".to_owned(), Engine::new_oxigraph().unwrap()),
        ("tripletrail".to_owned(), Engine::new_tripletrail()),
    ];
    for regime in [Regime::Rdfs, Regime::OwlRl] {
        out.push((format!("{regime:?}"), Engine::new_tripletrail()));
    }
    for (name, e) in &out {
        e.set_union_default_graph(true);
        e.load(RdfFormat::Turtle, format!("{PREFIXES}{data}").as_bytes())
            .unwrap();
        let regime = match name.as_str() {
            "Rdfs" => Regime::Rdfs,
            "OwlRl" => Regime::OwlRl,
            _ => continue,
        };
        e.set_entailment(Some(NamedNode::new("urn:inferred").unwrap()), regime)
            .unwrap();
    }
    out
}

/// The rows of `query`, each as its terms with a space between; only of `http://example.org/`,
/// as OWL 2 RL also gives everything the type `owl:Thing`.
fn rows(e: &Engine, query: &str) -> Vec<String> {
    let QueryResults::Solutions(rows) = e.query(&format!("{PREFIXES}{query}")).unwrap() else {
        panic!("no rows")
    };
    let mut out: Vec<String> = rows
        .map(|r| {
            let r = r.unwrap();
            r.values()
                .iter()
                .map(|t| match t {
                    Some(Term::NamedNode(n)) => n.as_str().replace("http://example.org/", ""),
                    other => format!("{other:?}"),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|r| !r.contains("http"))
        .collect();
    out.sort();
    out
}

const CLASSES: &str = "\
    :Station rdfs:subClassOf :Site . :Site rdfs:subClassOf :Place .\n\
    :Station rdfs:subClassOf :Place .\n\
    :Hub rdfs:subClassOf :Station , :Shop .\n\
    :a a :Station . :b a :Site . :c a :Hub . :d a :Hub , :Place , :Tree .\n\
    :a :name \"a\" . :c :name \"c\" .\n\
    :mainTrack rdfs:subPropertyOf :track . :track rdfs:subPropertyOf :part .\n";

#[test]
fn the_nearest_classes_and_properties() {
    for (name, e) in engines(CLASSES) {
        let ask = |q: &str| rows(&e, q);
        // The two queries of the issue, and the other way round.
        assert_eq!(
            ask("SELECT ?t { :a sesame:directType ?t }"),
            ["Station"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?c { ?c sesame:directSubClassOf :Site }"),
            ["Station"],
            "{name}"
        );
        // `:Station` is a sub-class of `:Place` as written too, and `:Site` is in between.
        assert_eq!(
            ask("SELECT ?c { ?c sesame:directSubClassOf :Place }"),
            ["Site"],
            "{name}"
        );
        // Two parents.
        assert_eq!(
            ask("SELECT ?p { :Hub sesame:directSubClassOf ?p }"),
            ["Shop", "Station"],
            "{name}"
        );
        // A more general type that is written as well is left out, one apart is kept.
        assert_eq!(
            ask("SELECT ?x ?t { ?x sesame:directType ?t }"),
            ["a Station", "b Site", "c Hub", "d Hub", "d Tree"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?x { ?x sesame:directType :Station }"),
            ["a"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?p ?q { ?p sesame:directSubPropertyOf ?q }"),
            ["mainTrack track", "track part"],
            "{name}"
        );
        // With the rest of a group, in OPTIONAL and EXISTS, in a path and with a blank node.
        assert_eq!(
            ask("SELECT ?x ?t { ?x :name ?n . ?x sesame:directType ?t }"),
            ["a Station", "c Hub"],
            "{name}"
        );
        assert_eq!(
            ask(
                "SELECT ?x ?p { ?x :name ?n OPTIONAL { ?x sesame:directType ?t . ?t sesame:directSubClassOf ?p } }"
            ),
            ["a Site", "c Shop", "c Station"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?x { ?x :name ?n FILTER EXISTS { ?x sesame:directType :Hub } }"),
            ["c"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?p { :a sesame:directType/sesame:directSubClassOf ?p }"),
            ["Site"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?p { :a sesame:directType [ sesame:directSubClassOf ?p ] }"),
            ["Site"],
            "{name}"
        );
        // After a change of the schema: a class put in between.
        e.update(&format!(
            "{PREFIXES}INSERT DATA {{ :Stop rdfs:subClassOf :Site . :Station rdfs:subClassOf :Stop }}"
        ))
        .unwrap();
        assert_eq!(
            ask("SELECT ?c { ?c sesame:directSubClassOf :Site }"),
            ["Stop"],
            "{name}"
        );
        assert_eq!(
            ask("SELECT ?c { ?c sesame:directSubClassOf :Stop }"),
            ["Station"],
            "{name}"
        );
        e.update(&format!(
            "{PREFIXES}DELETE DATA {{ :c a :Hub }} ; INSERT DATA {{ :c a :Site }}"
        ))
        .unwrap();
        assert_eq!(
            ask("SELECT ?t { :c sesame:directType ?t }"),
            ["Site"],
            "{name}"
        );
    }
}

/// Classes that are sub-classes of each other are one level: neither hides the other.
#[test]
fn equivalent_classes_are_one_level() {
    let data = ":Low rdfs:subClassOf :A . :A rdfs:subClassOf :B . :B rdfs:subClassOf :A , :Top .\n\
         :x a :A . :y a :Low , :A , :B , :Top .\n";
    for (name, e) in engines(data) {
        assert_eq!(
            rows(&e, "SELECT ?c ?p { ?c sesame:directSubClassOf ?p }"),
            ["A Top", "B Top", "Low A", "Low B"],
            "{name}"
        );
        assert_eq!(
            rows(&e, "SELECT ?t { :y sesame:directType ?t }"),
            ["Low"],
            "{name}"
        );
        // `:x a :B` follows from the entailment only.
        let types: &[&str] = if name == "Rdfs" || name == "OwlRl" {
            &["A", "B"]
        } else {
            &["A"]
        };
        assert_eq!(
            rows(&e, "SELECT ?t { :x sesame:directType ?t }"),
            types,
            "{name}"
        );
    }
    let (_, owl) =
        engines(":A owl:equivalentClass :B . :B rdfs:subClassOf :Top . :x a :A .").remove(3);
    assert_eq!(
        rows(&owl, "SELECT ?t { :x sesame:directType ?t }"),
        ["A", "B"]
    );
}

/// Random hierarchies, with cycles, against the definition worked out here.
#[test]
fn random_hierarchies() {
    const N: usize = 7;
    let mut seed = 0x2292_u64;
    let mut below = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    for round in 0..25 {
        let mut up = [[false; N]; N];
        let mut data = String::new();
        for _ in 0..8 {
            let (a, b) = (below(N as u64) as usize, below(N as u64) as usize);
            up[a][b] = true;
            writeln!(data, ":C{a} rdfs:subClassOf :C{b} .").unwrap();
        }
        let mut typed = Vec::new();
        for x in 0..6 {
            let class = below(N as u64) as usize;
            typed.push((x % 3, class));
            writeln!(data, ":x{} a :C{class} .", x % 3).unwrap();
        }
        for k in 0..N {
            for a in 0..N {
                for b in 0..N {
                    up[a][b] |= up[a][k] && up[k][b];
                }
            }
        }
        let proper = |a: usize, b: usize| up[a][b] && !up[b][a];
        let classes: BTreeSet<String> = (0..N * N)
            .map(|i| (i / N, i % N))
            .filter(|&(a, b)| proper(a, b) && !(0..N).any(|d| proper(a, d) && proper(d, b)))
            .map(|(a, b)| format!("C{a} C{b}"))
            .collect();
        for (name, e) in engines(&data) {
            let kept = name == "Rdfs" || name == "OwlRl";
            let has = |x: usize, c: usize| {
                typed
                    .iter()
                    .any(|&(y, t)| y == x && (t == c || (kept && up[t][c])))
            };
            let types: BTreeSet<String> = (0..3 * N)
                .map(|i| (i / N, i % N))
                .filter(|&(x, c)| has(x, c) && !(0..N).any(|d| has(x, d) && proper(d, c)))
                .map(|(x, c)| format!("x{x} C{c}"))
                .collect();
            let ask = |q: &str| rows(&e, q);
            assert_eq!(
                ask("SELECT ?c ?p { ?c sesame:directSubClassOf ?p }"),
                classes.iter().cloned().collect::<Vec<_>>(),
                "{name}, round {round}: {data}"
            );
            assert_eq!(
                ask("SELECT ?x ?t { ?x sesame:directType ?t }"),
                types.iter().cloned().collect::<Vec<_>>(),
                "{name}, round {round}: {data}"
            );
        }
    }
}
