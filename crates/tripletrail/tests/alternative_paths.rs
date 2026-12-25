//! An alternative path is the `UNION` of its sides, as SPARQL 1.1 (18.4) defines it: a pair
//! that two of them join is two solutions (#2071). Closures, `?` and `{n,m}` over an
//! alternative still give each pair once.

use oxigraph::io::RdfFormat;
use tripletrail::Engine;

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            r#"@prefix ex: <http://example.org/> .
ex:a ex:p ex:b ; ex:q ex:b ; ex:r ex:c .
ex:b ex:p ex:c ; ex:q ex:c , ex:d ; ex:r ex:c .
ex:c ex:p ex:a ; ex:q ex:c .
ex:d ex:q ex:a . ex:a ex:q ex:d .
ex:g1 { ex:a ex:p ex:b ; ex:q ex:b . ex:b ex:q ex:a ; ex:r ex:a . }
ex:g2 { ex:a ex:p ex:b . ex:b ex:r ex:c ; ex:q ex:c . }
"#
            .as_bytes(),
        )
        .unwrap();
    engine
}

fn rows(engine: &Engine, executor: &str, q: &str) -> Vec<String> {
    let q = format!("#pragma tt.executor {executor}\nPREFIX ex: <http://example.org/> {q}");
    let oxigraph::sparql::QueryResults::Solutions(rows) = engine.query(&q).unwrap() else {
        panic!("{q}")
    };
    let mut rows: Vec<String> = rows
        .map(|r| {
            let r = r.unwrap();
            let mut cells: Vec<String> = r.iter().map(|(v, t)| format!("{v}={t}")).collect();
            cells.sort();
            cells.join(" ")
        })
        .collect();
    rows.sort();
    rows
}

#[test]
fn an_alternative_is_the_union_of_its_sides() {
    let engine = engine();
    // Each path beside its union, `%s` and `%o` its ends.
    let paths = [
        ("%s (ex:p|ex:q) %o", "{ %s ex:p %o } UNION { %s ex:q %o }"),
        ("%s (ex:p|^ex:q) %o", "{ %s ex:p %o } UNION { %o ex:q %s }"),
        ("%s ^(ex:p|ex:q) %o", "{ %o ex:p %s } UNION { %o ex:q %s }"),
        (
            "%s (ex:p|ex:q|ex:r) %o",
            "{ %s ex:p %o } UNION { %s ex:q %o } UNION { %s ex:r %o }",
        ),
        ("%s (ex:p|ex:p) %o", "{ %s ex:p %o } UNION { %s ex:p %o }"),
        (
            "%s ex:p/(ex:q|ex:r) %o",
            "{ %s ex:p ?m . ?m ex:q %o } UNION { %s ex:p ?m . ?m ex:r %o }",
        ),
        (
            "%s (ex:p|(ex:p/ex:q)) %o",
            "{ %s ex:p %o } UNION { %s ex:p ?m . ?m ex:q %o }",
        ),
        (
            "%s (ex:r|((ex:p|ex:q)/(ex:q|ex:r))) %o",
            "{ %s ex:r %o } UNION { %s ex:p ?m . ?m ex:q %o } UNION { %s ex:p ?m . ?m ex:r %o } \
             UNION { %s ex:q ?m . ?m ex:q %o } UNION { %s ex:q ?m . ?m ex:r %o }",
        ),
        (
            "%s !(ex:none|^ex:none) %o",
            "{ %s ?x %o FILTER(?x != ex:none) } UNION { %o ?x %s FILTER(?x != ex:none) }",
        ),
    ];
    let ends = [
        ("?s", "?o"),
        ("ex:a", "?o"),
        ("?s", "ex:b"),
        ("ex:a", "ex:b"),
        ("ex:a", "ex:c"),
        ("?s", "?s"),
    ];
    for (path, union) in paths {
        for (s, o) in ends {
            let fill = |p: &str| p.replace("%s", s).replace("%o", o);
            let (path, union) = (fill(path), fill(union));
            let vars = if s == "ex:a" && o != "?o" {
                "(1 AS ?one)"
            } else if s == "ex:a" {
                "?o"
            } else if o == "?o" {
                "?s ?o"
            } else {
                "?s"
            };
            for (open, close, more) in [
                ("", "", ""),
                ("GRAPH ex:g1 {", "}", ""),
                ("GRAPH ?g {", "}", " ?g"),
                // Both ends bound by the rows before.
                ("VALUES (?s ?o) { (ex:a ex:b) (ex:b ex:c) }", "", ""),
            ] {
                let q = |p: &str| format!("SELECT {vars}{more} WHERE {{ {open} {p} {close} }}");
                let expected = rows(&engine, "spareval", &q(&union));
                for executor in ["spareval", "ids"] {
                    let found = rows(&engine, executor, &q(&path));
                    assert_eq!(found, expected, "{executor}: {}", q(&path));
                }
            }
        }
    }
}

#[test]
fn repeated_alternatives_give_each_pair_once() {
    let engine = engine();
    for path in [
        "(ex:p|ex:q)+",
        "(ex:p|ex:q)*",
        "(ex:p|ex:q)?",
        "(ex:p|ex:q){1,2}",
    ] {
        for (s, o, vars) in [
            ("?s", "?o", "?s ?o"),
            ("ex:a", "?o", "?o"),
            ("?s", "ex:c", "?s"),
            ("ex:a", "ex:c", ""),
            ("ex:a", "ex:b", ""),
        ] {
            for (open, close, g) in [("", "", ""), ("GRAPH ?g {", "}", " ?g")] {
                if vars.is_empty() && g.is_empty() {
                    let q = format!("SELECT (COUNT(*) AS ?n) WHERE {{ {s} {path} {o} }}");
                    for executor in ["spareval", "ids"] {
                        let n = rows(&engine, executor, &q);
                        assert!(!n[0].contains("\"2\""), "{executor}: {q}: {n:?}");
                    }
                    continue;
                }
                let q = |d: &str| {
                    format!("SELECT {d} {vars}{g} WHERE {{ {open} {s} {path} {o} {close} }}")
                };
                let expected = rows(&engine, "spareval", &q("DISTINCT"));
                for executor in ["spareval", "ids"] {
                    let found = rows(&engine, executor, &q(""));
                    assert_eq!(found, expected, "{executor}: {}", q(""));
                }
            }
        }
    }
}
