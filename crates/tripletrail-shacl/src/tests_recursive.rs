//! Shapes that refer to themselves (#2559).

use crate::tests::{ex, graph};
use crate::tests_ids::stored;
use crate::{DataGraph, Shapes, Validator};
use oxigraph::model::Graph;
use std::collections::BTreeSet;

/// The results of a validation, `FOCUS COMPONENT VALUE`, which are the same by terms and by ids.
fn results(shapes: &str, data: &Graph) -> Vec<String> {
    // Reading deeply nested shapes takes more stack without optimizations than a test has.
    let shapes = std::thread::scope(|s| {
        let compile = || Shapes::compile(&graph(shapes)).unwrap();
        let thread = std::thread::Builder::new().stack_size(1 << 25);
        thread.spawn_scoped(s, compile).unwrap().join().unwrap()
    });
    let found = |data: &dyn DataGraph| {
        let v = Validator::new(&shapes, data);
        let mut out = Vec::new();
        v.report(&mut |r| {
            let component = r.source_constraint_component.to_string();
            let name = component.rsplit('#').next().unwrap_or_default();
            let name = name.trim_end_matches("ConstraintComponent>");
            let value = r.value.as_ref().map(ToString::to_string);
            let line = format!("{} {name} {}", r.focus_node, value.unwrap_or_default());
            out.push(line.replace("<http://example.com/", "").replace('>', ""));
        });
        assert!(v.take_error().is_none());
        out.sort();
        out
    };
    let by_terms = found(data);
    assert_eq!(found(&stored(data).1), by_terms, "{shapes:?}");
    by_terms
}

const PERSON: &str = "ex:Person a sh:NodeShape ; sh:targetClass ex:Person ;
    sh:property [ sh:path ex:knows ; sh:node ex:Person ] ;
    sh:property [ sh:path ex:name ; sh:minCount 1 ] .";

#[test]
fn a_cycle_of_valid_nodes_conforms() {
    let named = "ex:a a ex:Person ; ex:name \"A\" . ex:b a ex:Person ; ex:name \"B\" .";
    for links in [
        "ex:a ex:knows ex:b . ex:b ex:knows ex:a .",
        "ex:a ex:knows ex:a .",
        "ex:a ex:knows ex:b , ex:a . ex:b ex:knows ex:b , ex:a .",
    ] {
        let data = graph(&format!("{named} {links}"));
        assert_eq!(results(PERSON, &data), [""; 0], "{links}");
    }
    // A fault is found from everywhere it is reached.
    let data = "ex:a ex:knows ex:b . ex:b ex:knows ex:c . ex:c ex:knows ex:a .
        ex:d a ex:Person ; ex:name \"D\" ; ex:knows ex:d .";
    assert_eq!(
        results(PERSON, &graph(&format!("{named} {data}"))),
        ["a Node b", "b Node c"]
    );
}

#[test]
fn a_property_shape_of_itself_gives_each_result_once() {
    let shapes = "ex:S a sh:NodeShape ; sh:targetNode ex:a ; sh:property ex:Next .
        ex:Next a sh:PropertyShape ; sh:path ex:next ; sh:property ex:Next ; sh:property ex:Name .
        ex:Name a sh:PropertyShape ; sh:path ex:name ; sh:minCount 1 .";
    let data = graph("ex:a ex:next ex:b . ex:b ex:next ex:c . ex:c ex:next ex:a ; ex:name 1 .");
    assert_eq!(results(shapes, &data), ["a MinCount ", "b MinCount "]);
}

/// A chain of any length is followed to its end, on a stack of the size that threads get.
#[test]
fn long_chains_are_followed_to_their_end() {
    const LINKS: usize = 5_000;
    let mut chain = format!("ex:n0 a ex:First . ex:n{LINKS} a ex:Last .\n");
    for i in 0..LINKS {
        chain += &format!("ex:n{i} ex:next ex:n{} .\n", i + 1);
    }
    let good = graph(&chain);
    let bad = graph(&chain.replace("ex:Last", "ex:Other"));
    let last = "sh:or ( [ sh:property [ sh:path ex:next ; sh:minCount 1 ] ] [ sh:class ex:Last ] )";
    for link in [
        "sh:property [ sh:path ex:next ; sh:node ex:Item ]",
        "sh:property [ sh:path ex:next ; sh:property [ sh:path ex:none ; sh:maxCount 0 ] ;
            sh:node ex:Item ]",
        "sh:not [ sh:property [ sh:path ex:next ; sh:qualifiedValueShape [ sh:not ex:Item ] ;
            sh:qualifiedMinCount 1 ] ]",
    ] {
        let shapes = format!(
            "ex:First a sh:NodeShape ; sh:targetClass ex:First ; sh:node ex:Item .
             ex:Item a sh:NodeShape ; {last} ; {link} ."
        );
        assert_eq!(results(&shapes, &good), [""; 0], "{link}");
        assert_eq!(results(&shapes, &bad), ["n0 Node n0"], "{link}");
    }
    // Property shapes all the way down: the result is that of the last node.
    let shapes = "ex:First a sh:NodeShape ; sh:targetClass ex:First ; sh:property ex:Next .
        ex:Next a sh:PropertyShape ; sh:path ex:next ; sh:property ex:Next ;
            sh:not [ sh:class ex:Other ] .";
    assert_eq!(results(shapes, &good), [""; 0]);
    let found = results(shapes, &bad);
    assert_eq!(found, [format!("n{} Not n{LINKS}", LINKS - 1)]);
}

/// Shapes that nest deeply without referring to themselves.
#[test]
fn deep_shapes_are_followed_to_their_last() {
    const DEEP: usize = 250;
    // An even number of negations.
    for link in ["sh:node", "sh:not"] {
        let mut shapes = String::from("ex:S0 sh:targetNode ex:a .\n");
        for i in 0..DEEP {
            shapes += &format!("ex:S{i} a sh:NodeShape ; {link} ex:S{} .\n", i + 1);
        }
        for (last, holds) in [("ex:a", true), ("ex:b", false)] {
            let shapes = format!("{shapes} ex:S{DEEP} a sh:NodeShape ; sh:hasValue {last} .");
            let found = results(&shapes, &graph("ex:a ex:p 1 ."));
            assert_eq!(found.is_empty(), holds, "{link} {last}");
        }
    }
}

/// Deep shapes that share nested ones, and refer to themselves at the end, take no more work at
/// each level.
#[test]
fn deep_shapes_that_share_others_are_answered() {
    let data = graph("ex:a ex:p ex:b . ex:b ex:p ex:a .");
    for last in [
        "sh:nodeKind sh:IRI",
        "sh:property [ sh:path ex:p ; sh:node ex:S0 ]",
        "sh:property [ sh:path ex:p ; sh:not ex:S0 ]",
    ] {
        for link in [
            "sh:and ( % % )",
            "sh:or ( % % )",
            "sh:xone ( % % )",
            "sh:node % ; sh:not [ sh:not % ]",
            "sh:property [ sh:path ex:p ; sh:qualifiedValueShape % ;
                sh:qualifiedMinCount 0 ; sh:qualifiedMaxCount 1 ] ; sh:node %",
        ] {
            let mut shapes = String::from("ex:S0 sh:targetNode ex:a .\n");
            for i in 0..60 {
                let link = link.replace('%', &format!("ex:S{}", i + 1));
                shapes += &format!("ex:S{i} a sh:NodeShape ; {link} .\n");
            }
            let found = results(&format!("{shapes} ex:S60 a sh:NodeShape ; {last} ."), &data);
            // Exactly one of two that both conform is none.
            if last.contains("IRI") {
                assert_eq!(found.is_empty(), !link.contains("xone"), "{link}");
            }
        }
    }
}

/// The time grows with the data, not with the ways through it.
#[test]
fn a_dense_network_is_checked_once() {
    let mut data = String::new();
    for i in 0..100 {
        data += &format!("ex:n{i} a ex:Person ; ex:name \"N\" .\n");
        for j in 1..12 {
            data += &format!("ex:n{i} ex:knows ex:n{} .\n", (i * 7 + j * j) % 100);
        }
    }
    assert_eq!(results(PERSON, &graph(&data)), [""; 0]);
    // One without a name: all who lead there fail, each through some of those it knows.
    let data = graph(&data.replacen("ex:name \"N\" ", "ex:age 1 ", 1));
    assert!(results(PERSON, &data).len() > 100);
}

/// A node that reads many others, of which one after the other turns out not to conform, is not
/// checked again for each: the work grows with the number of nodes, not with its square.
#[test]
fn a_node_that_reads_many_is_not_checked_for_each() {
    let asked = |nodes: usize, min: usize| {
        let shapes = format!(
            "ex:S a sh:NodeShape ; sh:targetNode ex:hub ; sh:or (
                [ sh:property [ sh:path ex:name ; sh:minCount 1 ] ;
                  sh:property [ sh:path ex:next ; sh:node ex:S ] ]
                [ sh:property [ sh:path ex:reads ; sh:qualifiedValueShape ex:S ;
                    sh:qualifiedMinCount {min} ] ] ) ."
        );
        let shapes = Shapes::compile(&graph(&shapes)).unwrap();
        // A chain whose last node has no name, and a node that reads all of it.
        let mut data = String::new();
        for i in 0..nodes {
            data += &format!(
                "ex:hub ex:reads ex:n{i} . ex:n{i} ex:next ex:n{} .\n",
                i + 1
            );
            data += &format!("ex:n{i} ex:name \"N\" .\n");
        }
        let (_store, data) = stored(&graph(&data));
        let v = Validator::new(&shapes, &data);
        let mut found = Vec::new();
        v.report(&mut |r| found.push(r.focus_node.to_string()));
        assert_eq!(found, ["<http://example.com/hub>"], "{nodes} {min}");
        v.answers_asked()
    };
    for min in [1, 100] {
        let (few, many) = (asked(200, min), asked(1_600, min));
        assert!(
            many < 12 * few,
            "{few} answers for 200 nodes, {many} for 1600"
        );
    }
}

/// A write at the end of a chain is judged for its beginning too.
#[test]
fn a_change_is_followed_back_along_a_chain() {
    let shapes = Shapes::compile(&graph(PERSON)).unwrap();
    let mut chain = String::from("ex:n0 a ex:Person ; ex:name \"N\" .\n");
    for i in 0..1000 {
        chain += &format!(
            "ex:n{i} ex:knows ex:n{0} . ex:n{0} ex:name \"N\" .\n",
            i + 1
        );
    }
    let before = graph(&chain);
    let mut after = before.clone();
    after.insert(
        &graph("ex:n1000 ex:knows ex:x .")
            .iter()
            .next()
            .unwrap()
            .into_owned(),
    );
    let changed = [(
        ex("n1000"),
        oxigraph::model::NamedNode::new_unchecked("http://example.com/knows"),
        ex("x"),
    )];
    let (old, new) = (
        Validator::new(&shapes, &before),
        Validator::new(&shapes, &after),
    );
    let added = shapes
        .added_violations(&old, &new, &changed, usize::MAX, &|| false)
        .unwrap();
    assert_eq!(added.count, 1);
    assert_eq!(added.results[0].judged, ex("n0"));
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as usize % n
    }
}

/// A constraint of the random shapes: on the node itself, or on its `ex:p` values.
enum Test {
    Is(usize),
    Not(usize),
    Any(Vec<usize>),
    One(Vec<usize>),
    Every(usize),
    /// At least, and at most, so many `ex:p` values that conform to the first and not to the
    /// second.
    Count(usize, Option<usize>, usize, usize),
    /// The nodes that have it, by their number.
    Has(u32),
}

const NODES: usize = 5;
const SHAPES: usize = 6;

/// What the documentation says, computed the long way: shapes in the order in which they refer
/// to each other; those that refer to each other together, from "may" and "must" as far apart
/// as they can be until nothing changes.
fn expected(shapes: &[Vec<Test>], edges: &BTreeSet<(usize, usize)>) -> Vec<Vec<bool>> {
    let refs = |s: usize| {
        shapes[s].iter().flat_map(|t| match t {
            Test::Is(a) | Test::Not(a) | Test::Every(a) => vec![*a],
            Test::Any(l) | Test::One(l) => l.clone(),
            Test::Count(a, b, ..) => std::iter::once(*a).chain(*b).collect(),
            Test::Has(_) => vec![],
        })
    };
    let mut reach = [[false; SHAPES]; SHAPES];
    for (s, row) in reach.iter_mut().enumerate() {
        refs(s).for_each(|r| row[r] = true);
    }
    for k in 0..SHAPES {
        for i in 0..SHAPES {
            for j in 0..SHAPES {
                reach[i][j] |= reach[i][k] && reach[k][j];
            }
        }
    }
    let mut may = vec![vec![true; NODES]; SHAPES];
    let mut must = vec![vec![false; NODES]; SHAPES];
    let mut done = [false; SHAPES];
    while let Some(s) = (0..SHAPES)
        .find(|&s| !done[s] && (0..SHAPES).all(|t| !reach[s][t] || done[t] || reach[t][s]))
    {
        let group: Vec<usize> = (0..SHAPES)
            .filter(|&t| t == s || reach[s][t] && reach[t][s])
            .collect();
        loop {
            let (is, sure) = (may.clone(), must.clone());
            for &g in &group {
                for n in 0..NODES {
                    may[g][n] = holds(&shapes[g], n, edges, &is, &sure);
                    must[g][n] = holds(&shapes[g], n, edges, &sure, &is);
                }
            }
            if may == is && must == sure {
                break;
            }
        }
        for g in group {
            must[g] = may[g].clone();
            done[g] = true;
        }
    }
    may
}

/// Whether the constraints hold, with `is` where an answer is asked for and `other` where its
/// negation is.
fn holds(
    tests: &[Test],
    n: usize,
    edges: &BTreeSet<(usize, usize)>,
    is: &[Vec<bool>],
    other: &[Vec<bool>],
) -> bool {
    let values = || edges.iter().filter(|(s, _)| *s == n).map(|(_, o)| *o);
    let count = |a: usize, b: Option<usize>, x: &[Vec<bool>], y: &[Vec<bool>]| {
        values()
            .filter(|&v| x[a][v] && b.is_none_or(|b| !y[b][v]))
            .count()
    };
    tests.iter().all(|t| match t {
        Test::Is(a) => is[*a][n],
        Test::Not(a) => !other[*a][n],
        Test::Any(l) => l.iter().any(|a| is[*a][n]),
        Test::One(l) => {
            (0..l.len()).any(|i| is[l[i]][n] && (0..l.len()).all(|j| j == i || !other[l[j]][n]))
        }
        Test::Every(a) => values().all(|v| is[*a][v]),
        Test::Count(a, b, min, max) => {
            count(*a, *b, is, other) >= *min && count(*a, *b, other, is) <= *max
        }
        Test::Has(bits) => bits >> n & 1 == 1,
    })
}

/// The answers are those of [`expected`], for every focus node, in any order of the shapes and
/// the data, by terms and by ids.
#[test]
fn random_recursive_shapes_have_one_answer() {
    let mut conform = [0; 2];
    for seed in 1..=500u64 {
        let mut r = Random(seed);
        // Fewer negations in some, more ways round in others.
        let (kinds, forward) = ([4, 7][r.below(2)], r.below(3) == 0);
        let shapes: Vec<Vec<Test>> = (0..SHAPES)
            .map(|s| {
                let any = |r: &mut Random| match forward && r.below(4) != 0 {
                    true => (s + 1 + r.below(2)).min(SHAPES - 1),
                    false => r.below(SHAPES),
                };
                (0..1 + r.below(2))
                    .map(|_| match r.below(kinds + 1) {
                        0 => Test::Has(r.below(32) as u32 | 1 << r.below(NODES)),
                        1 => Test::Is(any(&mut r)),
                        2 => Test::Every(any(&mut r)),
                        3 => Test::Any(vec![any(&mut r), any(&mut r)]),
                        4 => Test::Count(any(&mut r), None, r.below(3), NODES),
                        5 => Test::Not(any(&mut r)),
                        6 => {
                            let l = BTreeSet::from([any(&mut r), any(&mut r), any(&mut r)]);
                            Test::One(l.into_iter().collect())
                        }
                        _ => Test::Count(any(&mut r), None, 0, r.below(3)),
                    })
                    .collect()
            })
            .collect();
        let edges: BTreeSet<(usize, usize)> = (0..r.below(12))
            .map(|_| (r.below(NODES), r.below(NODES)))
            .collect();
        let expected = expected(&shapes, &edges);

        let list = |l: &[usize]| l.iter().map(|s| format!(" ex:S{s}")).collect::<String>();
        let mut lines: Vec<String> = shapes
            .iter()
            .enumerate()
            .flat_map(|(s, tests)| {
                tests.iter().map(move |t| {
                    let body = match t {
                        Test::Is(a) => format!("sh:node ex:S{a}"),
                        Test::Not(a) => format!("sh:not ex:S{a}"),
                        Test::Any(l) => format!("sh:or ({} )", list(l)),
                        Test::One(l) => format!("sh:xone ({} )", list(l)),
                        Test::Every(a) => format!("sh:property [ sh:path ex:p ; sh:node ex:S{a} ]"),
                        Test::Count(a, _, min, max) => format!(
                            "sh:property [ sh:path ex:p ; sh:qualifiedValueShape ex:S{a} ;
                             sh:qualifiedMinCount {min} ; sh:qualifiedMaxCount {max} ]"
                        ),
                        Test::Has(bits) => {
                            let nodes = (0..NODES).filter(|n| bits >> n & 1 == 1);
                            let nodes: String = nodes.map(|n| format!(" ex:n{n}")).collect();
                            format!("sh:in ({nodes} )")
                        }
                    };
                    format!("ex:S{s} a sh:NodeShape ; {body} .\n")
                })
            })
            .collect();
        let mut triples: Vec<String> = edges
            .iter()
            .map(|(s, o)| format!("ex:n{s} ex:p ex:n{o} .\n"))
            .collect();
        for _ in 0..2 {
            let compiled = Shapes::compile(&graph(&lines.concat())).unwrap();
            let data = graph(&triples.concat());
            let (_store, by_ids) = stored(&data);
            for data in [&data as &dyn DataGraph, &by_ids] {
                let mut v = Validator::new(&compiled, data);
                v.remember_from = [0, usize::MAX][r.below(2)];
                let first = r.below(SHAPES * NODES);
                for k in (0..SHAPES * NODES).map(|k| (k + first) % (SHAPES * NODES)) {
                    let (s, n) = (k / NODES, k % NODES);
                    let id = compiled.shape(&ex(&format!("S{s}"))).unwrap();
                    let node = ex(&format!("n{n}"));
                    let conforms = v.conforms_to(&node, id);
                    assert_eq!(
                        conforms,
                        expected[s][n],
                        "seed {seed}, S{s} of n{n}\n{}{}",
                        lines.concat(),
                        triples.concat()
                    );
                    // And a node that fails has a result that says why.
                    let mut results = 0;
                    v.report_focus(&node, id, &mut |_| results += 1);
                    assert_eq!(results == 0, conforms, "seed {seed}, S{s} of n{n}");
                    conform[usize::from(conforms)] += 1;
                }
            }
            lines.reverse();
            triples.reverse();
        }
    }
    assert!(conform.iter().all(|n| *n > 5_000), "{conform:?}");
}
