//! `GROUP BY` counts over a star of triple patterns (`?s a ?c ; ex:f ?f GROUP BY ?c`) come
//! from each triple's matches per subject, without building the join's rows (#179). The
//! counts are the evaluator's, also for a key that is the centre, with constants, a blank
//! node in the pattern, quads in a named graph (not counted) and writes not yet compacted.

use oxigraph::io::RdfFormat;
use oxigraph::model::NamedNode;
use oxigraph::sparql::QueryResults;
use std::fmt::Write;
use std::sync::Arc;
use tripletrail::{Engine, QueryOptions};

fn sorted(engine: &Engine, query: &str) -> Vec<String> {
    sorted_with(engine, query, QueryOptions::default())
}

fn sorted_with(engine: &Engine, query: &str, options: QueryOptions) -> Vec<String> {
    let QueryResults::Solutions(solutions) = engine.query_with_options(query, options).unwrap()
    else {
        panic!("not a SELECT")
    };
    let mut v: Vec<String> = solutions
        .map(|s| {
            s.unwrap()
                .iter()
                .map(|(v, t)| format!("{v}={t}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    v.sort();
    v
}

#[test]
fn star_group_counts_match_the_rows() {
    let mut d = String::from("@prefix ex: <http://example.org/> .\n");
    for i in 0..4000 {
        // Multi-valued properties: 1 to 3 classes, 2 to 4 features, 0 to 2 tags.
        write!(d, "ex:s{i} a ex:C{}", i % 5).unwrap();
        for k in 1..=(i % 3) {
            write!(d, ", ex:D{}", (i + k) % 4).unwrap();
        }
        for k in 0..(2 + i % 3) {
            write!(d, " ; ex:f ex:f{}", (i * 3 + k) % 41).unwrap();
        }
        for k in 0..(i % 3) {
            write!(d, " ; ex:t \"t{}\"", (i + k) % 17).unwrap();
        }
        // A rare property (far fewer matches than the others: the counts seek or walk its
        // subjects in the others, #165), sometimes with two values.
        if i % 20 == 0 {
            write!(d, " ; ex:rare ex:r{}", i % 7).unwrap();
            if i % 40 == 0 {
                write!(d, ", ex:r{}", (i + 1) % 7).unwrap();
            }
        }
        d.push_str(" .\n");
    }
    d.push_str(
        "GRAPH ex:g { ex:s1 a ex:C0 ; ex:f ex:f0 ; ex:t \"t0\" . ex:x a ex:C0 ; ex:f ex:f1 ; ex:rare ex:r0 }\n",
    );
    let queries = [
        "SELECT ?c (COUNT(*) AS ?n) WHERE { ?s a ?c ; ex:f ?f } GROUP BY ?c",
        "SELECT ?c (COUNT(*) AS ?n) (COUNT(?t) AS ?m) WHERE { ?s a ?c ; ex:f ?f ; ex:t ?t } GROUP BY ?c",
        "SELECT ?t (COUNT(?f) AS ?n) WHERE { ?s a ?c ; ex:f ?f ; ex:t ?t } GROUP BY ?t",
        "SELECT ?s (COUNT(*) AS ?n) WHERE { ?s a ?c ; ex:f ?f ; ex:t ?t } GROUP BY ?s",
        "SELECT ?f (COUNT(*) AS ?n) WHERE { ?s a ex:C2 ; ex:f ?f ; ex:t ?t } GROUP BY ?f",
        "SELECT ?f (COUNT(*) AS ?n) WHERE { ?s a [] ; ex:f ?f } GROUP BY ?f",
        "SELECT ?c (COUNT(*) AS ?n) WHERE { ?s a ?c ; ex:missing ?f } GROUP BY ?c",
        "SELECT ?r (COUNT(?s) AS ?n) WHERE { ?s ex:rare ?r ; a ?c } GROUP BY ?r",
        "SELECT ?r (COUNT(*) AS ?n) WHERE { ?s ex:rare ?r ; a ?c ; ex:f ?f } GROUP BY ?r",
        "SELECT ?c (COUNT(*) AS ?n) WHERE { ?s ex:rare ?r ; a ?c } GROUP BY ?c",
        "SELECT ?s (COUNT(*) AS ?n) WHERE { ?s ex:rare ?r ; ex:f ?f } GROUP BY ?s",
    ];
    let check = |engine: &Engine| {
        for q in queries {
            let q = format!("PREFIX ex: <http://example.org/> {q}");
            let slow = q.replacen(" } GROUP BY", " FILTER(true) } GROUP BY", 1);
            assert_ne!(q, slow);
            assert_eq!(sorted(engine, &q), sorted(engine, &slow), "{q}");
        }
    };
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, d.as_bytes()).unwrap();
    check(&engine);
    // The join's rows are not built: the plan reads no quads.
    let plan = engine
        .explain(
            "PREFIX ex: <http://example.org/> SELECT ?t (COUNT(*) AS ?n) WHERE { ?s a ?c ; ex:f ?f ; ex:t ?t } GROUP BY ?t",
        )
        .unwrap();
    assert!(!plan.contains("QuadPattern"), "{plan}");
    engine
        .update(
            "PREFIX ex: <http://example.org/> INSERT DATA { ex:new a ex:C0, ex:C9 ; ex:f ex:f0 ; ex:t \"t1\" ; ex:rare ex:r3 } ;
             DELETE DATA { ex:s0 a ex:C0 . ex:s1 ex:f ex:f3 . ex:s2 ex:t \"t2\" . ex:s20 ex:rare ex:r6 . ex:s40 ex:f ex:f0 }",
        )
        .unwrap();
    check(&engine);
}

/// A property that many classes share, grouped for one of them (a facet, #1596): the scan of the
/// property passes over the other classes' subjects, whether the class's lie together or apart,
/// and a large class is shared out over the cores. The counts are the rows' under both executors,
/// in the default graph, a named graph and all graphs, with row rules and uncompacted writes.
#[test]
fn a_facet_over_one_of_many_classes_matches_the_rows() {
    let mut d = String::from("@prefix ex: <http://example.org/> .\n");
    let subject = |d: &mut String, i: usize| {
        // `Big` past the rows the cores share; `Together` in one block, `Apart` 1 in 11.
        let class = match i {
            70_000..72_000 => "Together",
            _ if i.is_multiple_of(11) => "Apart",
            _ => "Big",
        };
        write!(
            d,
            "ex:s{i} a ex:{class} ; ex:in ex:c{} ; ex:v {}",
            i % 3,
            i % 701
        )
        .unwrap();
        if i.is_multiple_of(7) {
            write!(d, " ; ex:in ex:c{}", (i + 1) % 3).unwrap();
        }
        d.push_str(" .\n");
    };
    for i in 0..80_000 {
        subject(&mut d, i);
    }
    d.push_str("GRAPH ex:g {\n");
    for i in 69_000..90_000 {
        subject(&mut d, i);
    }
    d.push_str("}\n");
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::TriG, d.as_bytes()).unwrap();
    let hidden: Vec<_> = (0..80_000)
        .step_by(5)
        .map(|i| NamedNode::new_unchecked(format!("http://example.org/s{i}")).into())
        .collect();
    let check = |engine: &Engine| {
        let rules = Arc::new(engine.row_filter(&hidden, true, &[], &[]).unwrap());
        for rows in [None, Some(rules)] {
            let options = QueryOptions {
                rows,
                ..QueryOptions::default()
            };
            for (class, property) in [
                ("Big", "in"),
                ("Big", "v"),
                ("Together", "in"),
                ("Together", "v"),
                ("Apart", "in"),
                ("Apart", "v"),
            ] {
                let star = format!("?x a ex:{class} ; ex:{property} ?v");
                for (open, close) in [("", ""), ("GRAPH ex:g {", "}")] {
                    let query = |executor: &str, filter: &str| {
                        let q = format!(
                            "#pragma tt.executor {executor}\nPREFIX ex: <http://example.org/> \
                             SELECT ?v (COUNT(?x) AS ?n) {{ {open} {star} {filter} {close} }} GROUP BY ?v"
                        );
                        sorted_with(engine, &q, options.clone())
                    };
                    let want = query("ids", "FILTER(true)");
                    assert!(!want.is_empty(), "{star}");
                    assert_eq!(query("ids", ""), want, "{open} {star}");
                    assert_eq!(query("spareval", ""), want, "{open} {star}");
                }
            }
        }
    };
    for union in [false, true] {
        engine.set_union_default_graph(union);
        check(&engine);
    }
    engine
        .update(
            "PREFIX ex: <http://example.org/> INSERT DATA { ex:new a ex:Together ; ex:in ex:c9 . ex:s5 a ex:Together } ;
             DELETE DATA { ex:s70001 ex:in ex:c2 . ex:s11 a ex:Apart }",
        )
        .unwrap();
    check(&engine);
}
