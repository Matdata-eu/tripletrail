//! SHACL validation against the results of Apache Jena in `tests/shacl_jena/`, and all the ways to
//! validate against each other (#2556). The README there says how the cases are made.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::thread;
use tripletrail::oxigraph::model::{
    Graph, GraphName, GraphNameRef, NamedNode, NamedNodeRef, Quad, Term, Triple, TripleRef,
};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::shacl::{DataGraph, Path, Shapes, ValidationResult, Validator};
use tripletrail::{Engine, Error, WriteRefused};

#[path = "shacl_jena/rows.rs"]
mod rows;

use rows::{Case, graph};

const CASES: &str = include_str!("shacl_jena/cases.jsonl");
const DIFFERENCES: &str = include_str!("shacl_jena/differences.txt");

type Rows = BTreeSet<String>;

fn simple(path: &Path) -> Option<NamedNodeRef<'_>> {
    match path {
        Path::Predicate(p) => Some(p.as_ref()),
        _ => None,
    }
}

fn row(r: &ValidationResult) -> String {
    rows::row(
        &r.focus_node,
        r.result_path.as_deref().map(simple),
        r.value.as_ref(),
        &r.source_constraint_component,
        r.severity,
        r.source_shape,
    )
}

fn quads(of: &Graph, to: &GraphName) -> Vec<Quad> {
    let named = |t: TripleRef<'_>| t.into_owned().in_graph(to.clone());
    of.iter().map(named).collect()
}

fn loaded(engine: Engine, data: Vec<Quad>) -> Engine {
    engine.load_quads(data).unwrap();
    engine
}

/// The rows that `run` hands over.
fn collect(run: impl FnOnce(&mut dyn FnMut(ValidationResult)) -> Result<(), Error>) -> Rows {
    let mut found = Rows::new();
    run(&mut |r| _ = found.insert(row(&r))).unwrap();
    found
}

/// The results of every way to validate `data`, by name; the first is the one that the server
/// takes for data in memory.
fn ways(shapes: &Graph, compiled: &Shapes, data: &Graph) -> Vec<(&'static str, Rows)> {
    let default = GraphName::DefaultGraph;
    let (shapes_graph, data_graph) = (
        NamedNode::new_unchecked("urn:shapes"),
        NamedNode::new_unchecked("urn:data"),
    );
    let validator = Validator::new(compiled, data as &dyn DataGraph);
    let mut out = Vec::new();
    out.push((
        "in memory",
        collect(|f| {
            validator.report(&mut |r| f(r));
            Ok(())
        }),
    ));
    out.push((
        "one node at a time",
        collect(|f| {
            for &shape in validator.targeted() {
                for focus in validator.focus_nodes(shape) {
                    assert!(validator.is_target(&focus, shape), "{focus}");
                    validator.report_focus(&focus, shape, &mut |r| f(r));
                }
            }
            Ok(())
        }),
    ));
    let engine = loaded(Engine::new_tripletrail(), quads(data, &default));
    let run = |f: &mut dyn FnMut(ValidationResult)| {
        engine.validate_graphs_results(&[shapes], &mut |_, r| f(r))
    };
    out.push(("in the store", collect(run)));

    if data.is_empty() {
        return out; // a graph without triples doesn't exist
    }

    // Beside other data, with the shapes in the store.
    let other = "ex:n1 a ex:C1 ; ex:p1 1, 2 ; ex:p2 ex:n2 . ex:C1 rdfs:subClassOf ex:C2 .";
    let engine = loaded(
        Engine::new_tripletrail(),
        [
            quads(data, &data_graph.clone().into()),
            quads(shapes, &shapes_graph.clone().into()),
            quads(&graph(other), &default),
        ]
        .concat(),
    );
    let run = |f: &mut dyn FnMut(ValidationResult)| {
        engine.validate_results(&shapes_graph, data_graph.as_ref().into(), &mut |r| f(r))
    };
    out.push(("in a graph of its own", collect(run)));

    // In two graphs, with a third of the triples in both.
    let mut parts = Vec::new();
    for (i, t) in data.iter().map(TripleRef::into_owned).enumerate() {
        if i % 3 != 0 {
            parts.push(t.clone().in_graph(data_graph.clone()));
        }
        if i % 3 != 1 {
            parts.push(t.in_graph(GraphName::DefaultGraph));
        }
    }
    let engine = loaded(Engine::new_tripletrail(), parts);
    let both = [GraphNameRef::DefaultGraph, data_graph.as_ref().into()];
    let run = |f: &mut dyn FnMut(ValidationResult)| {
        engine.validate_graphs_results_in(&both, &[shapes], None, &mut |_, r| f(r))
    };
    out.push(("over two graphs", collect(run)));
    out
}

/// `graph` as Oxigraph's store keeps it, and the engine that does. Numbers and booleans are kept
/// by value: `"01"` as `1`, and an `xsd:byte` as an `xsd:integer`.
fn kept(graph: &Graph) -> (Graph, Engine) {
    let engine = Engine::new_oxigraph().unwrap();
    let engine = loaded(engine, quads(graph, &GraphName::DefaultGraph));
    let QueryResults::Graph(all) = engine.query("CONSTRUCT WHERE { ?s ?p ?o }").unwrap() else {
        panic!("not a graph")
    };
    (all.map(Result::unwrap).collect(), engine)
}

/// The results in Oxigraph's store, and in memory for the same shapes and data as it keeps them.
fn in_oxigraph(shapes: &Graph, data: &Graph) -> (Rows, Rows) {
    let (shapes, _) = kept(shapes);
    let (data, engine) = kept(data);
    let found = collect(|f| engine.validate_graphs_results(&[&shapes], &mut |_, r| f(r)));
    let compiled = Shapes::compile(&shapes).unwrap();
    let expected = collect(|f| {
        Validator::new(&compiled, &data as &dyn DataGraph).report(&mut |r| f(r));
        Ok(())
    });
    (found, expected)
}

/// What a store that refuses writes says of the write that makes `new` of `old`.
fn refused(shapes: &Graph, old: &Graph, new: &Graph) -> Rows {
    let default = GraphName::DefaultGraph;
    let engine = loaded(Engine::new_tripletrail(), quads(old, &default));
    engine.check_writes(Some(shapes)).unwrap();
    let only = |a: &Graph, b: &Graph| -> Vec<Quad> {
        let own = a.iter().filter(|t| !b.contains(*t)).map(Triple::from);
        own.map(|t| t.in_graph(default.clone())).collect()
    };
    let removed = only(old, new).into_iter().map(|q| (false, q));
    let added = only(new, old).into_iter().map(|q| (true, q));
    let Err(error) = engine.change_quads(removed.chain(added)) else {
        return Rows::new();
    };
    let Some(WriteRefused::Violations(added)) = error.write_refused() else {
        panic!("{error}");
    };
    let violation = Term::from(NamedNode::new_unchecked(
        "http://www.w3.org/ns/shacl#Violation",
    ));
    let rows = added.violations.iter().map(|v| {
        let path = v.path.as_ref().map(simple);
        let value = v.value.as_ref();
        rows::row(
            &v.focus_node,
            path,
            value,
            &v.component,
            &violation,
            &v.source_shape,
        )
    });
    rows.collect()
}

/// `*` in `pattern` is any text.
fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap()) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for p in parts {
        let Some(at) = rest.find(p) else { return false };
        rest = &rest[at + p.len()..];
    }
    rest.ends_with(last)
}

/// The differences of one case, as lines of differences.txt.
fn differences(case: &Case) -> Vec<String> {
    let shapes = graph(&case.shapes);
    let compiled = match Shapes::compile(&shapes) {
        Ok(s) => s,
        Err(e) => return vec![format!("{} | refused: {e}", case.name)],
    };
    let mut out = Vec::new();
    let mut before: Option<(Graph, Rows)> = None;
    for (state, jena) in case.states.iter().zip(&case.jena) {
        let data = graph(&state.join("\n"));
        let mut answers = ways(&shapes, &compiled, &data).into_iter();
        let (_, ours) = answers.next().unwrap();
        for (way, other) in answers {
            assert_eq!(other, ours, "{}: {way}\n{}", case.name, case.shapes);
        }
        let (found, expected) = in_oxigraph(&shapes, &data);
        assert_eq!(found, expected, "{}: in Oxigraph's store", case.name);
        let jena: Rows = jena.iter().cloned().collect();
        let mut add = |who: &str, only: Vec<&String>| {
            out.extend(only.iter().map(|r| format!("{} | {who} {r}", case.name)));
        };
        add("Jena:", jena.difference(&ours).collect());
        add("ours:", ours.difference(&jena).collect());
        if let Some((old, had)) = &before {
            let refused = refused(&shapes, old, &data);
            let new = ours.difference(had);
            let new: Rows = new
                .filter(|r| r.contains("\tsh:Violation\t"))
                .cloned()
                .collect();
            // The violations of a node are compared as a whole, so that one it had can come back
            // with a new link (#1659): it refuses more, and never less.
            add("not refused:", new.difference(&refused).collect());
            add("refused:", refused.difference(&new).collect());
        }
        before = Some((data, ours));
    }
    let mut seen = BTreeSet::new();
    out.retain(|line| seen.insert(line.clone()));
    out
}

#[test]
fn results_are_jenas_and_the_same_every_way() {
    let other = std::env::var("SHACL_CASES").ok();
    let text = other.as_ref().map(|f| std::fs::read_to_string(f).unwrap());
    let cases = rows::read(text.as_deref().unwrap_or(CASES));
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let found: Vec<String> = thread::scope(|s| {
        let parts = cases.chunks(cases.len().div_ceil(threads));
        let run = |part: &'_ [Case]| part.iter().flat_map(differences).collect::<Vec<_>>();
        let started: Vec<_> = parts.map(|p| s.spawn(move || run(p))).collect();
        let joined = started.into_iter().map(|t| t.join().unwrap());
        joined.flatten().collect()
    });

    let known = DIFFERENCES.lines().filter(|l| !l.is_empty());
    let known: Vec<&str> = known.filter(|l| !l.starts_with(['#', '['])).collect();
    let mut used = BTreeSet::new();
    let mut new = String::new();
    for line in &found {
        let line = line.replace('\t', " ").replace('\n', "\\n");
        match known.iter().position(|k| matches(k, &line)) {
            Some(i) => _ = used.insert(i),
            None => _ = writeln!(new, "{line}"),
        }
    }
    assert!(
        new.is_empty(),
        "differences that no line of differences.txt has:\n{new}"
    );
    if other.is_none() {
        for (i, line) in known.iter().enumerate() {
            assert!(used.contains(&i), "no longer different: {line}");
        }
    }
}
