//! `=` on triple terms compares their parts by value, also on the id-level filter path
//! (W3C eval-triple-terms op-2).

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

#[test]
fn equal_triple_terms_with_different_literals() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        "PREFIX : <http://example/>
        :x1 :left <<( :a :b 123 )>> ; :right <<( :a :b 123.0 )>> .
        :x2 :left <<( :a :b 123 )>> ; :right <<( :a :b 123 )>> .
        :x3 :left <<( :a :q <<( :a :b 123 )>> )>> ; :right <<( :a :q <<( :a :b 123.0 )>> )>> .
        :x4 :left <<( :a :b 123 )>> ; :right <<( :c :d 123 )>> .
        :x5 :left <<( :a :b 9 )>> ; :right <<( :a :b 123 )>> ."
            .as_bytes(),
    )
    .unwrap();
    let rows = |filter: &str| {
        let q = format!(
            "PREFIX : <http://example/> SELECT ?x {{ ?x :left ?l ; :right ?r FILTER({filter}) }}"
        );
        let QueryResults::Solutions(s) = e.query(&q).unwrap() else {
            panic!("not a SELECT")
        };
        let mut rows: Vec<String> = s
            .map(|s| s.unwrap().get("x").unwrap().to_string())
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(
        rows("?l = ?r"),
        [
            "<http://example/x1>",
            "<http://example/x2>",
            "<http://example/x3>"
        ]
    );
    assert_eq!(
        rows("?l != ?r"),
        ["<http://example/x4>", "<http://example/x5>"]
    );
    assert_eq!(rows("sameTerm(?l, ?r)"), ["<http://example/x2>"]);
}

/// `INSERT DATA` gives a blank node one new label, in a triple term and around it (#2520).
#[test]
fn inserted_triple_terms_share_the_blank_nodes_around_them() {
    for engine in [Engine::new_tripletrail(), Engine::new_oxigraph().unwrap()] {
        for _ in 0..2 {
            engine
                .update(
                    "INSERT DATA { _:b <urn:says> <<( _:b <urn:p> <<( <urn:a> <urn:p> _:b )>> )>> }",
                )
                .unwrap();
        }
        let ask = |query: &str| {
            let QueryResults::Boolean(is) = engine.query(query).unwrap() else {
                panic!("not an ASK")
            };
            is
        };
        assert!(ask(
            "ASK { ?b <urn:says> <<( ?b <urn:p> <<( <urn:a> <urn:p> ?b )>> )>> . \
                   ?c <urn:says> <<( ?c <urn:p> <<( <urn:a> <urn:p> ?c )>> )>> . \
                   FILTER(?b != ?c) }"
        ));
        assert!(!ask(
            "ASK { ?b <urn:says> <<( ?c <urn:p> ?t )>> FILTER(?b != ?c) }"
        ));
    }
}

/// A literal inside a triple term is the term as written, as one outside is: a pattern finds it,
/// a variable carries it, and `DELETE` removes it (#2576). `=` still compares by value.
#[test]
fn literals_in_triple_terms_keep_their_text() {
    let e = Engine::new_tripletrail();
    e.load(
        RdfFormat::Turtle,
        "PREFIX : <http://example/>
        PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
        PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
        :a :len 1.50 . :b :len 2 . :c :len \"07\"^^xsd:integer . :d :len 1.0e1 .
        :ra rdf:reifies <<( :a :len 1.50 )>> .
        :rb rdf:reifies <<( :b :len 2 )>> .
        :rc rdf:reifies <<( :c :len \"07\"^^xsd:integer )>> .
        :rd rdf:reifies <<( :d :len 1.0e1 )>> ."
            .as_bytes(),
    )
    .unwrap();
    let prefixes = "PREFIX : <http://example/>
        PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>";
    let rows = |select: &str| {
        let mut all = Vec::new();
        for pragma in ["", "#pragma tt.executor spareval\n"] {
            let QueryResults::Solutions(s) = e
                .query(&format!("{pragma}{prefixes} SELECT ?x {select}"))
                .unwrap()
            else {
                panic!("not a SELECT")
            };
            let mut rows: Vec<String> = s
                .map(|s| s.unwrap().get("x").unwrap().to_string())
                .map(|x| x.replace("<http://example/", ":").replace('>', ""))
                .collect();
            rows.sort();
            all.push(rows);
        }
        assert_eq!(all[0], all[1], "{select}");
        all.remove(0)
    };
    assert_eq!(rows("{ ?x rdf:reifies <<( :a :len 1.50 )>> }"), [":ra"]);
    assert!(rows("{ ?x rdf:reifies <<( :a :len 1.5 )>> }").is_empty());
    let all = [":ra", ":rb", ":rc", ":rd"];
    assert_eq!(
        rows("{ ?s :len ?v . ?x rdf:reifies <<( ?s :len ?v )>> }"),
        all
    );
    assert_eq!(
        rows("{ ?s :len ?v BIND(TRIPLE(?s, :len, ?v) AS ?t) ?x rdf:reifies ?t }"),
        all
    );
    assert_eq!(
        rows("{ VALUES ?t { <<( :a :len 1.50 )>> } ?x rdf:reifies ?t }"),
        [":ra"]
    );
    // By value, and by term.
    for (filter, expected) in [
        ("?t = <<( :a :len 1.5 )>>", &[":ra"][..]),
        ("?t = TRIPLE(:c, :len, 7)", &[":rc"]),
        ("sameTerm(?t, <<( :a :len 1.50 )>>)", &[":ra"]),
        ("sameTerm(?t, <<( :a :len 1.5 )>>)", &[]),
        ("OBJECT(?t) > 6", &[":rc", ":rd"]),
    ] {
        let select = format!("{{ ?x rdf:reifies ?t FILTER({filter}) }}");
        assert_eq!(rows(&select), expected, "{filter}");
    }
    assert_eq!(
        rows("{ :ra rdf:reifies ?t BIND(STR(OBJECT(?t)) AS ?x) }"),
        ["\"1.50\""]
    );
    e.update(&format!(
        "{prefixes} DELETE WHERE {{ ?r rdf:reifies <<( :a :len 1.50 )>> }} ; \
         DELETE {{ ?r rdf:reifies ?t }} WHERE \
         {{ :c :len ?v . ?r rdf:reifies <<( :c :len ?v )>> BIND(TRIPLE(:c, :len, ?v) AS ?t) }}"
    ))
    .unwrap();
    assert_eq!(rows("{ ?x rdf:reifies ?t }"), [":rb", ":rd"]);
}
