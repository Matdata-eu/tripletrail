//! [`Shapes::affected`]: one test per way a change reaches a focus node, and a random test
//! against validating every node before and after the change.

use crate::graph::Edited;
use crate::tests::{ex, graph, outline};
use crate::tests_ids::stored;
use crate::vocab::sh;
use crate::{Foci, ShaclError, ShapeId, Shapes, Triple3, Validator};
use oxigraph::model::{Graph, Literal, Term};
use std::collections::BTreeSet;

fn triples(g: &Graph) -> Vec<Triple3> {
    g.iter()
        .map(|t| {
            let t = t.into_owned();
            (t.subject.into(), t.predicate, t.object)
        })
        .collect()
}

/// What a change of `data` affects, on a graph in memory and on one of the store.
fn affected(shapes: &Shapes, data: &Graph, removed: &Graph, added: &Graph) -> Vec<(ShapeId, Foci)> {
    let changed: Vec<Triple3> = triples(removed).into_iter().chain(triples(added)).collect();
    let after = Edited::new(data, triples(removed), added.clone());
    let found = shapes.affected(data, &after, &changed);
    let mut new = data.clone();
    removed.iter().for_each(|t| {
        new.remove(t);
    });
    new.extend(added);
    let ((_, old), (_, new)) = (stored(data), stored(&new));
    assert_eq!(found, shapes.affected(&old, &new, &changed), "by ids");
    found
}

/// The nodes to judge again for `ex:S` with the body `shape` (and what follows it in
/// `more`), sorted, `*` for all its targets.
fn foci(shape: &str, more: &str, data: &str, removed: &str, added: &str) -> Vec<String> {
    let shapes = Shapes::compile(&graph(&format!("ex:S a sh:NodeShape ; {shape} .\n{more}")));
    let shapes = shapes.unwrap();
    let s = shapes.shape(&ex("S")).unwrap();
    let found = affected(&shapes, &graph(data), &graph(removed), &graph(added));
    let mut out = Vec::new();
    for (id, foci) in found {
        assert_eq!(id, s, "only ex:S has targets");
        match foci {
            Foci::All => out.push("*".to_owned()),
            Foci::Nodes(nodes) => out.extend(nodes.iter().map(|n| {
                let n = n.to_string().replace("<http://example.com/", "");
                n.replace('>', "")
            })),
        }
    }
    out.sort();
    out
}

const T: &str = "sh:targetClass ex:T ;";

#[test]
fn a_change_no_shape_reads_affects_nothing() {
    let s = &format!("{T} sh:property [ sh:path ex:p ; sh:minCount 1 ]");
    let none: [&str; 0] = [];
    assert_eq!(foci(s, "", "ex:a a ex:T .", "", "ex:a ex:q 1 ."), none);
    assert_eq!(foci(s, "", "ex:a a ex:T .", "", ""), none);
    // Nor does a shape that is switched off.
    let off = &format!("{s} ; sh:deactivated true");
    assert_eq!(foci(off, "", "", "", "ex:a ex:p 1 ."), none);
}

#[test]
fn an_inverse_path_gives_the_value_shared() {
    // One account per email: the email is the focus node, a literal.
    let s = "sh:targetObjectsOf ex:email ;
        sh:property [ sh:path [ sh:inversePath ex:email ] ; sh:maxCount 1 ]";
    let data = r#"ex:a ex:email "x" . ex:b ex:email "y" ."#;
    assert_eq!(foci(s, "", data, "", r#"ex:c ex:email "x" ."#), [r#""x""#]);
    // The same from the accounts: both holders of the email.
    let s = "sh:targetSubjectsOf ex:email ;
        sh:property [ sh:path ( ex:email [ sh:inversePath ex:email ] ) ; sh:maxCount 1 ]";
    assert_eq!(foci(s, "", data, "", r#"ex:c ex:email "x" ."#), ["a", "c"]);
    assert_eq!(foci(s, "", data, r#"ex:a ex:email "x" ."#, ""), ["a"]);
}

#[test]
fn each_form_of_path_is_walked_back() {
    let on = |path: &str, data: &str, removed: &str, added: &str| {
        let s = format!("{T} sh:property [ sh:path {path} ; sh:minCount 1 ]");
        foci(&s, "", data, removed, added)
    };
    let data = "ex:a ex:p ex:b . ex:b ex:q ex:c . ex:c ex:p ex:d . ex:e ex:r ex:b .";
    // The first step and the last.
    assert_eq!(on("( ex:p ex:q )", data, "", "ex:x ex:p ex:b ."), ["x"]);
    assert_eq!(on("( ex:p ex:q )", data, "ex:b ex:q ex:c .", ""), ["a"]);
    // Both steps removed at once: the graph before the change gives the way back.
    let both = "ex:a ex:p ex:b . ex:b ex:q ex:c .";
    assert_eq!(on("( ex:p ex:q )", data, both, ""), ["a"]);
    let either = "( [ sh:alternativePath ( ex:p ex:r ) ] ex:q )";
    assert_eq!(on(either, data, "", "ex:b ex:q 1 ."), ["a", "e"]);
    let optional = "( [ sh:zeroOrOnePath ex:p ] ex:q )";
    assert_eq!(on(optional, data, "", "ex:b ex:q 1 ."), ["a", "b"]);
    // An inverse of a sequence, from the end of the sequence.
    let inverse = "[ sh:inversePath ( ex:p ex:q ) ]";
    assert_eq!(on(inverse, data, "", "ex:x ex:p ex:b ."), ["c"]);

    let chain = "ex:a ex:p ex:b . ex:b ex:p ex:c . ex:c ex:p ex:a . ex:z ex:p ex:y .";
    let star = "( [ sh:zeroOrMorePath ex:p ] ex:q )";
    assert_eq!(on(star, chain, "", "ex:c ex:q 1 ."), ["a", "b", "c"]);
    let plus = "( [ sh:oneOrMorePath ex:p ] ex:q )";
    assert_eq!(on(plus, chain, "", "ex:y ex:q 1 ."), ["z"]);
    let plus = "[ sh:oneOrMorePath ex:p ]";
    assert_eq!(on(plus, chain, "", "ex:y ex:p ex:w ."), ["y", "z"]);
}

#[test]
fn nested_shapes_are_walked_back_through_every_path() {
    let more = "ex:Address a sh:NodeShape ; sh:property [ sh:path ex:city ; sh:minCount 1 ] .";
    let data = "ex:a ex:address ex:h . ex:b ex:address ex:h . ex:h ex:city 1 .
        ex:c ex:other ex:h .";
    for inner in [
        "sh:node ex:Address",
        "sh:not ex:Address",
        "sh:and ( ex:Address )",
        "sh:or ( ex:Address )",
        "sh:xone ( ex:Address )",
        "sh:someValue ex:Address",
        "sh:qualifiedValueShape ex:Address ; sh:qualifiedMinCount 1",
    ] {
        let s = format!("{T} sh:property [ sh:path ex:address ; {inner} ]");
        let found = foci(&s, more, data, "ex:h ex:city 1 .", "");
        assert_eq!(found, ["a", "b"], "{inner}");
    }
    // A shape that refers to itself is followed as far as the data goes.
    let s = format!("{T} sh:property ex:Next");
    let more = "ex:Next a sh:PropertyShape ; sh:path ex:next ; sh:node ex:Item .
        ex:Item a sh:NodeShape ; sh:property ex:Next ; sh:class ex:Good .";
    let data = "ex:a ex:next ex:b . ex:b ex:next ex:c . ex:c ex:next ex:d . ex:x ex:next ex:y .";
    assert_eq!(
        foci(&s, more, data, "", "ex:d a ex:Good ."),
        ["a", "b", "c", "d"]
    );
}

#[test]
fn types_and_classes() {
    let s = &format!("{T} sh:property [ sh:path ex:p ; sh:class ex:C ]");
    let data = "ex:a ex:p ex:v . ex:b ex:p ex:w .";
    // A new target, and a value that becomes an instance.
    assert_eq!(foci(s, "", data, "", "ex:v a ex:C ."), ["a", "v"]);
    // Any instance may have changed class.
    let sub = "ex:C2 rdfs:subClassOf ex:C .";
    assert_eq!(foci(s, "", data, "", sub), ["*"]);
    let none: [&str; 0] = [];
    let plain = "sh:targetSubjectsOf ex:p ; sh:property [ sh:path ex:p ; sh:minCount 1 ]";
    assert_eq!(foci(plain, "", data, "", sub), none);
    let root = "sh:targetSubjectsOf ex:p ; sh:property [ sh:path ex:p ; sh:rootClass ex:C ]";
    assert_eq!(foci(root, "", data, "", sub), ["*"]);
    // A value that the shape itself gives every focus node.
    let given = "sh:targetSubjectsOf ex:p ;
        sh:property [ sh:path ex:q ; sh:defaultValue ex:d ; sh:class ex:C ]";
    assert_eq!(foci(given, "", data, "", "ex:d a ex:C ."), ["*"]);
}

#[test]
fn other_constraints_that_read_the_graph() {
    let data = "ex:a ex:p 1 ; ex:q 2 . ex:b ex:p 1 .";
    let less = &format!("{T} sh:property [ sh:path ex:p ; sh:lessThan ex:q ]");
    assert_eq!(foci(less, "", data, "ex:a ex:q 2 .", ""), ["a"]);
    let closed = &format!("{T} sh:closed true ; sh:property [ sh:path ex:p ]");
    assert_eq!(foci(closed, "", data, "", "ex:b ex:z 1 ."), ["b"]);
    let by_types = "sh:targetNode ex:b ; sh:closed sh:ByTypes ; sh:ignoredProperties ( rdf:type )";
    let more = "ex:K a sh:NodeShape , rdfs:Class ; sh:property [ sh:path ex:p ] .";
    let shapes = Shapes::compile(&graph(&format!(
        "ex:S a sh:NodeShape ; {by_types} .\n{more}"
    )));
    let (shapes, data_graph) = (shapes.unwrap(), graph("ex:b ex:p 1 ."));
    let found = affected(&shapes, &data_graph, &Graph::new(), &graph("ex:b a ex:K ."));
    let b = Foci::Nodes([ex("b")].into_iter().collect());
    assert!(found.contains(&(shapes.shape(&ex("S")).unwrap(), b)));
    // A value counts for one qualified shape while it doesn't conform to the other.
    let disjoint = &format!(
        "{T} sh:property [ sh:path ex:p ; sh:qualifiedValueShape [ sh:class ex:C ] ;
                sh:qualifiedMinCount 1 ; sh:qualifiedValueShapesDisjoint true ] ,
            [ sh:path ex:q ; sh:qualifiedValueShape [ sh:property [ sh:path ex:r ;
                sh:minCount 1 ] ] ; sh:qualifiedMinCount 1 ]"
    );
    let data_disjoint = "ex:a ex:p ex:v . ex:v a ex:C .";
    let found = foci(disjoint, "", data_disjoint, "", "ex:v ex:r 1 .");
    assert_eq!(found, ["a"]);
    // The others with the same value, not every target.
    let unique = &format!("{T} sh:uniqueValuesFor ex:p");
    let data = "ex:a ex:p 1 . ex:b ex:p 1 . ex:c ex:p 2 . ex:d ex:p 3 .";
    assert_eq!(foci(unique, "", data, "ex:a ex:p 1 .", ""), ["a", "b"]);
    assert_eq!(
        foci(unique, "", data, "ex:a ex:p 1 .", "ex:a ex:p 2 ."),
        ["a", "b", "c"]
    );
    // A list is reached from any of its nodes.
    let list = &format!("{T} sh:property [ sh:path ex:l ; sh:memberShape [ sh:class ex:C ] ]");
    let data = "ex:a ex:l ex:l1 . ex:l1 rdf:first 1 ; rdf:rest ex:l2 .
        ex:l2 rdf:first ex:m ; rdf:rest () .";
    assert_eq!(foci(list, "", data, "", "ex:m a ex:C ."), ["a", "m"]);
    assert_eq!(foci(list, "", data, "ex:l2 rdf:first ex:m .", ""), ["a"]);
    // Statements about a statement of the focus node.
    let about = &format!(
        "{T} sh:property [ sh:path ex:p ;
            sh:reifierShape [ sh:property [ sh:path ex:source ; sh:minCount 1 ] ] ]"
    );
    let data = "ex:a ex:p 1 . ex:r rdf:reifies <<( ex:a ex:p 1 )>> .";
    assert_eq!(foci(about, "", data, "", "ex:r ex:source 1 ."), ["a"]);
}

#[test]
fn targets_of_other_kinds() {
    let none: [&str; 0] = [];
    let p = "sh:property [ sh:path ex:p ; sh:minCount 1 ]";
    // A node that names the shape itself (SHACL 1.2).
    assert_eq!(foci(p, "", "", "", "ex:a sh:shape ex:S ."), ["a"]);
    assert_eq!(foci(p, "", "", "", "ex:a sh:shape ex:Other ."), none);
    let of = format!("sh:targetWhere [ sh:property [ sh:path ex:k ; sh:hasValue 1 ] ] ; {p}");
    assert_eq!(foci(&of, "", "", "", "ex:a ex:k 1 ."), ["a"]);
    assert_eq!(foci(&of, "", "", "", "ex:a ex:z ex:b ."), none);
    // Any node of the graph: also one that only this change brings in.
    let any = format!("sh:targetWhere [ sh:nodeKind sh:IRI ] ; {p}");
    assert_eq!(foci(&any, "", "", "", "ex:a ex:z ex:b ."), ["a", "b"]);
}

#[test]
fn a_query_gives_all_targets_when_the_change_touches_what_it_reads() {
    let prefixes = r#"ex:prefixes sh:declare
        [ sh:prefix "ex" ; sh:namespace "http://example.com/"^^xsd:anyURI ] ,
        [ sh:prefix "rdfs" ; sh:namespace "http://www.w3.org/2000/01/rdf-schema#"^^xsd:anyURI ] ,
        [ sh:prefix "time" ; sh:namespace "http://www.w3.org/2006/time#"^^xsd:anyURI ] ,
        [ sh:prefix "tt" ; sh:namespace "http://w3id.org/tripletrail/fn#"^^xsd:anyURI ] ."#;
    let on = |pattern: &str, added: &str| {
        let s = format!(
            r#"{T} sh:sparql [ sh:prefixes ex:prefixes ;
                sh:select "SELECT $this WHERE {{ {pattern} }}" ]"#
        );
        foci(&s, prefixes, "ex:a a ex:T .", "", added)
    };
    let none: [&str; 0] = [];
    let names = "$this ex:p/ex:q ?v FILTER NOT EXISTS { ?v ex:r ?w }";
    assert_eq!(on(names, "ex:x ex:q 1 ."), ["*"]);
    assert_eq!(on(names, "ex:x ex:r 1 ."), ["*"]);
    assert_eq!(on(names, "ex:x ex:z 1 ."), none);
    // A type is read per class, and any predicate by a variable or a negated set.
    assert_eq!(on("$this ex:p ?v . ?v a ex:C", "ex:x a ex:C ."), ["*"]);
    assert_eq!(on("$this ex:p ?v . ?v a ex:C", "ex:x a ex:D ."), ["x"]);
    assert_eq!(on("$this ?p ?v", "ex:x ex:z 1 ."), ["*"]);
    assert_eq!(on("$this !ex:p ?v", "ex:x ex:z 1 ."), ["*"]);
    // A path of no steps joins any node of the graph to itself.
    let sub = "$this ex:p ?v . ?v rdfs:subClassOf* ex:C";
    assert_eq!(on(sub, "ex:x ex:z 1 ."), none);
    assert_eq!(on("$this ex:p 1 . ?v ex:q* ?w", "ex:x ex:z 1 ."), ["*"]);
    // What a function or a computed predicate reads is not in the query.
    assert_eq!(on("$this ex:p ?v FILTER(ex:f(?v))", "ex:x ex:z 1 ."), ["*"]);
    assert_eq!(on("$this tt:member ?v", "ex:x ex:z 1 ."), ["*"]);
    let period = "$this tt:hasPeriod ?v";
    assert_eq!(on(period, "ex:x ex:z 1 ."), none);
    let year = "ex:x <http://www.w3.org/2006/time#inXSDgYear> 1 .";
    assert_eq!(on(period, year), ["*"]);
}

#[test]
fn too_many_focus_nodes_are_all_targets() {
    let mut data = Graph::new();
    let add = |g: &mut Graph, s: usize| {
        let (s, p, o) = (ex(&format!("n{s}")), ex("type"), ex("hub"));
        let (Term::NamedNode(s), Term::NamedNode(p)) = (s, p) else {
            unreachable!()
        };
        g.insert(&oxigraph::model::Triple::new(s, p, o));
    };
    (0..65_536).for_each(|i| add(&mut data, i));
    let shapes = graph(
        "ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:type ;
            sh:property [ sh:path ( ex:type ex:label ) ; sh:minCount 1 ] .",
    );
    let shapes = Shapes::compile(&shapes).unwrap();
    let label = graph("ex:hub ex:label 1 .");
    let found = affected(&shapes, &data, &Graph::new(), &label);
    assert!(matches!(&found[..], [(_, Foci::Nodes(n))] if n.len() == 65_536));
    add(&mut data, 65_536);
    let found = affected(&shapes, &data, &Graph::new(), &label);
    assert!(matches!(&found[..], [(_, Foci::All)]));
}

/// A small generator (xorshift): the same seed gives the same case.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }
    fn pick<'t>(&mut self, of: &[&'t str]) -> &'t str {
        of[self.below(of.len())]
    }
    fn node(&mut self) -> String {
        format!("ex:n{}", self.below(6))
    }
    fn predicate(&mut self) -> &'static str {
        self.pick(&["ex:p", "ex:q", "ex:r"])
    }
    fn class(&mut self) -> &'static str {
        self.pick(&["ex:C", "ex:D", "ex:E"])
    }

    fn path(&mut self, depth: usize) -> String {
        if depth == 0 {
            return self.predicate().to_owned();
        }
        let (a, b) = (self.path(depth - 1), self.path(depth - 1));
        match self.below(9) {
            0 => format!("[ sh:inversePath {a} ]"),
            1 | 2 => format!("( {a} {b} )"),
            3 => format!("[ sh:alternativePath ( {a} {b} ) ]"),
            4 => format!("[ sh:zeroOrMorePath {a} ]"),
            5 => format!("[ sh:oneOrMorePath {a} ]"),
            6 => format!("[ sh:zeroOrOnePath {a} ]"),
            7 => "rdf:type".to_owned(),
            _ => self.predicate().to_owned(),
        }
    }

    /// A constraint of shape `i` of 5; it refers to later shapes only, or to itself along
    /// `ex:next`, of which a node has one at most.
    fn constraint(&mut self, i: usize, depth: usize) -> String {
        let shape = |r: &mut Self| match i + 1 + r.below(3) {
            j @ 0..5 => format!("ex:S{j}"),
            _ => format!("[ sh:class {} ]", r.class()),
        };
        match self.below(if depth == 0 { 12 } else { 19 }) {
            0 => format!("sh:class {}", self.class()),
            1 => "sh:nodeKind sh:IRI".to_owned(),
            2 => format!("sh:hasValue {}", self.node()),
            3 => format!("sh:node {}", shape(self)),
            4 => format!("sh:not {}", shape(self)),
            5 => {
                let how = self.pick(&["and", "or", "xone"]);
                format!("sh:{how} ( {} {} )", shape(self), shape(self))
            }
            6 => format!(
                "sh:closed true ; sh:ignoredProperties ( {} )",
                self.predicate()
            ),
            7 => format!(
                "sh:uniqueValuesFor ( {} {} )",
                self.predicate(),
                self.predicate()
            ),
            8 => format!("sh:memberShape {}", shape(self)),
            9 => self
                .pick(&[
                    "sh:minListLength 2",
                    "sh:uniqueMembers true",
                    "sh:closed sh:ByTypes",
                ])
                .to_owned(),
            10 => format!("sh:rootClass {}", self.class()),
            11 => format!("sh:property [ sh:path ex:next ; sh:node ex:S{i} ]"),
            n => {
                let path = if n == 12 {
                    self.predicate().to_owned()
                } else {
                    self.path(2)
                };
                let inner = match self.below(9) {
                    0 | 1 => format!("sh:minCount {}", 1 + self.below(2)),
                    2 => "sh:maxCount 1".to_owned(),
                    3 => {
                        let how = self.pick(&["equals", "disjoint", "lessThan", "subsetOf"]);
                        format!("sh:{how} {}", self.predicate())
                    }
                    4 => format!(
                        "sh:qualifiedValueShape {} ; sh:qualifiedMinCount 1 ;
                            sh:qualifiedValueShapesDisjoint true",
                        shape(self)
                    ),
                    5 => format!("sh:someValue {}", shape(self)),
                    6 if n == 12 => format!("sh:reifierShape {}", shape(self)),
                    7 => format!(
                        "sh:defaultValue {} ; sh:class {}",
                        self.node(),
                        self.class()
                    ),
                    _ => self.constraint(i, depth - 1),
                };
                format!("sh:property [ sh:path {path} ; {inner} ]")
            }
        }
    }

    fn shapes(&mut self) -> String {
        let mut out = String::from(
            "ex:prefixes sh:declare
                [ sh:prefix \"ex\" ; sh:namespace \"http://example.com/\"^^xsd:anyURI ] .\n",
        );
        for i in 0..5 {
            let target = match self.below(8) {
                0 => String::new(),
                1 => format!("sh:targetNode {} ;", self.node()),
                2 | 3 => format!("sh:targetClass {} ;", self.class()),
                4 => format!("sh:targetSubjectsOf {} ;", self.predicate()),
                5 => format!("sh:targetObjectsOf {} ;", self.predicate()),
                6 => format!("sh:targetWhere [ {} ] ;", self.constraint(5, 1)),
                _ => format!(
                    "sh:target [ a sh:SPARQLTarget ; sh:prefixes ex:prefixes ;
                        sh:select \"SELECT ?this WHERE {{ ?this {} ?v }}\" ] ;",
                    self.predicate()
                ),
            };
            let query = match self.below(10) {
                0 => format!(
                    "; sh:sparql [ sh:prefixes ex:prefixes ;
                        sh:select \"SELECT $this WHERE {{ $this {}*/{} ?v . ?v {} ?w }}\" ]",
                    self.predicate(),
                    self.predicate(),
                    self.predicate()
                ),
                _ => String::new(),
            };
            let (a, b) = (self.constraint(i, 1), self.constraint(i, 2));
            out += &format!("ex:S{i} a sh:NodeShape ; {target} {a} {query} .\n");
            out += &format!("ex:S{i} {b} .\n");
        }
        out
    }

    fn triple(&mut self) -> String {
        let (s, o) = (self.node(), self.node());
        match self.below(16) {
            0..=2 => format!("{s} a {} .", self.class()),
            3 if self.below(3) == 0 => {
                format!("{} rdfs:subClassOf {} .", self.class(), self.class())
            }
            4 => format!("{s} rdf:first {o} ."),
            5 => format!(
                "{s} rdf:rest {} .",
                if self.below(2) == 0 { "()" } else { &o }
            ),
            6 => format!("{s} sh:shape ex:S{} .", self.below(5)),
            7 => format!(
                "{s} rdf:reifies <<( {} {} {o} )>> .",
                self.node(),
                self.predicate()
            ),
            8 | 9 => format!("{s} {} {} .", self.predicate(), self.below(3)),
            _ => format!("{s} {} {o} .", self.predicate()),
        }
    }

    fn triples(&mut self, n: usize) -> Graph {
        let lines: Vec<String> = (0..n).map(|_| self.triple()).collect();
        graph(&lines.join("\n"))
    }
}

/// The results of `focus` for `shape`; `None` when it is not among its `targets`.
fn results(
    v: &Validator<'_>,
    targets: &[Term],
    focus: &Term,
    shape: ShapeId,
) -> Option<Vec<String>> {
    if !targets.contains(focus) {
        return None;
    }
    let mut found = Vec::new();
    v.report_focus(focus, shape, &mut |r| {
        let mut lines = Vec::new();
        outline(&r, 0, &mut lines);
        found.push(lines.join("\n"));
    });
    found.sort();
    Some(found)
}

/// For random shapes, graphs and changes: every node whose results differ is in the set.
/// `TRIPLETRAIL_AFFECTED_CASES` runs more of them, `TRIPLETRAIL_AFFECTED_SEED` others.
#[test]
fn every_node_whose_results_differ_is_found() {
    let setting =
        |name: &str, default: u64| std::env::var(name).map_or(default, |v| v.parse().unwrap());
    let cases = setting("TRIPLETRAIL_AFFECTED_CASES", 300);
    let first = setting("TRIPLETRAIL_AFFECTED_SEED", 1);
    let (mut judged, mut differ, mut all, mut shapes_seen) = (0, 0, 0, 0);
    let mut violations = 0;
    for seed in first..first + cases {
        let mut r = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let text = r.shapes();
        let shapes = Shapes::compile(&graph(&text)).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let mut data = r.triples(14);
        // One `ex:next` per node.
        for i in 0..6 {
            if r.below(2) == 0 {
                data.extend(&graph(&format!("ex:n{i} ex:next {} .", r.node())));
            }
        }
        let mut removed = Graph::new();
        for t in &data {
            if r.below(10) == 0 {
                removed.insert(t);
            }
        }
        let mut added = Graph::new();
        let n = r.below(3);
        for t in &r.triples(n) {
            if !data.contains(t) {
                added.insert(t);
            }
        }
        let found = affected(&shapes, &data, &removed, &added);
        // Both read the same way: a report with more details than it holds depends on the order
        // of the values.
        let before = Edited::new(&data, [], Graph::new());
        let after = Edited::new(&data, triples(&removed), added.clone());
        let (old, new) = (
            Validator::new(&shapes, &before),
            Validator::new(&shapes, &after),
        );
        let nodes: Vec<Term> = (0..6)
            .map(|i| ex(&format!("n{i}")))
            .chain((0..3).map(|i| Literal::from(i as i64).into()))
            .chain(["C", "D", "E", "S0", "S1", "S2", "S3", "S4"].map(ex))
            .chain([oxigraph::model::vocab::rdf::NIL.into_owned().into()])
            .chain(triples(&data).into_iter().map(|t| t.2))
            .chain(triples(&added).into_iter().map(|t| t.2))
            .collect();
        let targeted: BTreeSet<ShapeId> = old
            .targeted()
            .iter()
            .chain(new.targeted())
            .copied()
            .collect();
        for s in targeted {
            let foci = found.iter().find(|(id, _)| *id == s).map(|(_, f)| f);
            shapes_seen += 1;
            all += usize::from(foci == Some(&Foci::All));
            let (were, are) = (old.focus_nodes(s), new.focus_nodes(s));
            for n in &nodes {
                let same = results(&old, &were, n, s) == results(&new, &are, n, s);
                let judge = match foci {
                    None => false,
                    Some(Foci::All) => true,
                    Some(Foci::Nodes(nodes)) => nodes.contains(n),
                };
                judged += usize::from(judge);
                differ += usize::from(!same);
                assert!(
                    same || judge,
                    "seed {seed}: {n} for {} is missed, {:?} then {:?}\n{text}\n{data}\n- {removed}\n+ {added}",
                    shapes.get(s).node,
                    results(&old, &were, n, s),
                    results(&new, &are, n, s)
                );
            }
        }
        assert!(old.take_error().is_none() && new.take_error().is_none());

        // The violations the change adds are those of a whole validation after it that one
        // before it does not have (#1659).
        let keys = |v: &Validator<'_>| {
            let mut keys = BTreeSet::new();
            for &s in v.targeted() {
                for focus in v.focus_nodes(s) {
                    v.report_focus(&focus, s, &mut |r| {
                        if r.severity == &sh::VIOLATION.into_owned().into() {
                            keys.insert((focus.to_string(), r.key()));
                        }
                    });
                }
            }
            keys
        };
        let expected: BTreeSet<u128> = keys(&new)
            .difference(&keys(&old))
            .map(|(_, k)| *k)
            .collect();
        let changed: Vec<Triple3> = triples(&removed)
            .into_iter()
            .chain(triples(&added))
            .collect();
        // With new caches: those above hold the counts of every target.
        let (old, new) = (
            Validator::new(&shapes, &before),
            Validator::new(&shapes, &after),
        );
        let got = shapes
            .added_violations(&old, &new, &changed, usize::MAX, &|| false)
            .unwrap();
        let got_keys: BTreeSet<u128> = got.results.iter().map(|r| r.result.key()).collect();
        assert_eq!(got.count, got_keys.len(), "seed {seed}: each once");
        assert_eq!(
            got_keys, expected,
            "seed {seed}: {:?}\n{text}\n{data}\n- {removed}\n+ {added}",
            got.results
        );
        violations += expected.len();
    }
    assert!(cases < 100 || violations > cases as usize / 5);
    println!(
        "{differ} results differ, {judged} judged; {all} of {shapes_seen} shapes: all targets"
    );
    assert!(cases < 100 || (differ > cases as usize / 5 && all * 2 < shapes_seen));
}

/// The violations a change adds, as `focus node: component`, sorted.
fn added(shapes: &str, data: &str, removed: &str, added: &str) -> Vec<String> {
    let shapes = Shapes::compile(&graph(shapes)).unwrap();
    let (data, removed, added) = (graph(data), graph(removed), graph(added));
    let changed: Vec<Triple3> = triples(&removed)
        .into_iter()
        .chain(triples(&added))
        .collect();
    let mut new = data.clone();
    removed.iter().for_each(|t| {
        new.remove(t);
    });
    new.extend(&added);
    let ((_, before), (_, after)) = (stored(&data), stored(&new));
    let (before, after) = (
        Validator::new(&shapes, &before),
        Validator::new(&shapes, &after),
    );
    let found = shapes
        .added_violations(&before, &after, &changed, usize::MAX, &|| false)
        .unwrap();
    let local = |t: &Term| {
        let t = t.to_string();
        t.trim_end_matches('>')
            .rsplit(['/', '#'])
            .next()
            .unwrap()
            .to_owned()
    };
    let mut out: Vec<String> = found
        .results
        .iter()
        .map(|r| &r.result)
        .map(|r| {
            let c = local(&r.source_constraint_component);
            format!(
                "{}: {}",
                local(&r.focus_node),
                c.trim_end_matches("ConstraintComponent")
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn only_violations_the_change_adds_are_given() {
    let s = "ex:S a sh:NodeShape ; sh:targetClass ex:T ;
        sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
        sh:property [ sh:path ex:age ; sh:maxCount 1 ; sh:datatype xsd:integer ] ;
        sh:property [ sh:path ex:note ; sh:maxCount 0 ; sh:severity sh:Warning ] .";
    let none: [&str; 0] = [];
    // A resource with two errors is repaired one at a time.
    let data = r#"ex:a a ex:T ; ex:age "x" ."#;
    assert_eq!(added(s, data, "", r#"ex:a ex:name "A" ."#), none);
    assert_eq!(
        added(s, data, r#"ex:a ex:age "x" ."#, "ex:a ex:age 3 ."),
        none
    );
    // Another wrong value is new; so is a second value.
    assert_eq!(
        added(s, data, "", r#"ex:a ex:age "y" ."#),
        ["a: Datatype", "a: MaxCount"]
    );
    // A third value where there were too many is not: a count has no value.
    let two = "ex:a a ex:T ; ex:name 1 ; ex:age 1 , 2 .";
    assert_eq!(added(s, two, "", "ex:a ex:age 3 ."), none);
    // A warning is not a violation.
    assert_eq!(added(s, two, "", "ex:a ex:note 3 ."), none);
    // A new target, and one that stops being a target.
    assert_eq!(added(s, "", "", "ex:b a ex:T ."), ["b: MinCount"]);
    assert_eq!(added(s, "ex:b a ex:T .", "ex:b a ex:T .", ""), none);
    // What another shape already said of the node.
    let both = "ex:S a sh:NodeShape ; sh:targetClass ex:T ; sh:property ex:P .
        ex:R a sh:NodeShape ; sh:targetClass ex:U ; sh:property ex:P .
        ex:P sh:path ex:name ; sh:minCount 1 .";
    assert_eq!(added(both, "ex:b a ex:T .", "", "ex:b a ex:U ."), none);
    assert_eq!(added(both, "", "", "ex:b a ex:T , ex:U ."), ["b: MinCount"]);
}

#[test]
fn unique_values_are_compared_with_the_nodes_that_share_one() {
    let s = "ex:S a sh:NodeShape ; sh:targetClass ex:T ; sh:uniqueValuesFor ( ex:p ex:q ) .";
    let none: [&str; 0] = [];
    let data = "ex:a a ex:T ; ex:p 1 ; ex:q 1 . ex:b a ex:T ; ex:p 1 ; ex:q 2 .
        ex:c ex:p 1 ; ex:q 3 .";
    assert_eq!(added(s, data, "", "ex:d a ex:T ; ex:p 1 ; ex:q 3 ."), none);
    // Both that share the values fail.
    assert_eq!(
        added(s, data, "", "ex:d a ex:T ; ex:p 1 ; ex:q 2 .").len(),
        2
    );
    assert_eq!(
        added(s, data, "ex:b ex:q 2 .", "ex:b ex:q 1 ."),
        ["a: UniqueValuesFor", "b: UniqueValuesFor"]
    );
}

#[test]
fn a_comparison_stops_when_cancelled() {
    let shapes = "ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:p ; sh:class ex:T .";
    let shapes = Shapes::compile(&graph(shapes)).unwrap();
    let (before, after) = (Graph::new(), graph("ex:a ex:p 1 ."));
    let found = shapes.added_violations(
        &Validator::new(&shapes, &before),
        &Validator::new(&shapes, &after),
        &triples(&after),
        10,
        &|| true,
    );
    assert!(matches!(found, Err(ShaclError::Cancelled)));
}
