//! SHACL validation through the server and the command line gives the results of the validator in
//! memory, which is compared with Apache Jena, on the same cases (#2556): see
//! crates/tripletrail/tests/shacl_jena/README.md.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::thread;
use tripletrail::Engine;
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{Graph, NamedNodeRef, NamedOrBlankNodeRef, TermRef, Triple};
use tripletrail::shacl::{self, DataGraph, Shapes, Validator};
use tripletrail_server::{Options, Server};

#[path = "../../tripletrail/tests/shacl_jena/rows.rs"]
mod rows;

use rows::{Case, graph, turtle};

const CASES: &str = include_str!("../../tripletrail/tests/shacl_jena/cases.jsonl");
const TOKEN: &str = "s3cret";
const NTRIPLES: &str = "application/n-triples";
const THREADS: usize = 4;

type Rows = BTreeSet<String>;

/// The results of the validator in memory.
fn in_memory(shapes: &Shapes, data: &Graph) -> Rows {
    let mut out = Rows::new();
    Validator::new(shapes, data as &dyn DataGraph).report(&mut |r| {
        let path = r.result_path.as_deref().map(|p| match p {
            shacl::Path::Predicate(p) => Some(p.as_ref()),
            _ => None,
        });
        let component = &r.source_constraint_component;
        let value = r.value.as_ref();
        out.insert(rows::row(
            &r.focus_node,
            path,
            value,
            component,
            r.severity,
            r.source_shape,
        ));
    });
    out
}

/// The results of a validation report in N-Triples.
fn in_report(text: &str) -> Rows {
    let quads = RdfParser::from_format(RdfFormat::NTriples).for_slice(text.as_bytes());
    let report: Graph = quads.map(|q| Triple::from(q.expect(text))).collect();
    let sh = |name: &str| format!("http://www.w3.org/ns/shacl#{name}");
    let (result, conforms) = (sh("result"), sh("conforms"));
    let mut out = Rows::new();
    for t in report.triples_for_predicate(NamedNodeRef::new_unchecked(&result)) {
        let node = match t.object {
            TermRef::BlankNode(b) => NamedOrBlankNodeRef::from(b),
            TermRef::NamedNode(n) => n.into(),
            o => panic!("{o}"),
        };
        let get = |name: &str| {
            let name = sh(name);
            let found =
                report.object_for_subject_predicate(node, NamedNodeRef::new_unchecked(&name));
            found.map(TermRef::into_owned)
        };
        let path = get("resultPath");
        let path = path.as_ref().map(|p| match p.as_ref() {
            TermRef::NamedNode(n) => Some(n),
            _ => None,
        });
        out.insert(rows::row(
            &get("focusNode").unwrap(),
            path,
            get("value").as_ref(),
            &get("sourceConstraintComponent").unwrap(),
            &get("resultSeverity").unwrap(),
            &get("sourceShape").unwrap(),
        ));
    }
    let mut said = report.triples_for_predicate(NamedNodeRef::new_unchecked(&conforms));
    let said = said.next().expect(text).object.to_string();
    assert_eq!(said.starts_with("\"true\""), out.is_empty(), "{text}");
    out
}

fn send(method: &str, url: &str, kind: &str, body: &str) -> (u16, String) {
    let request = ureq::request(method, url)
        .set("Authorization", &format!("Bearer {TOKEN}"))
        .set("Content-Type", kind)
        .set("Accept", NTRIPLES);
    match request.send_string(body) {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn done(method: &str, url: &str, kind: &str, body: &str) -> String {
    let (status, text) = send(method, url, kind, body);
    assert!(status < 300, "{method} {url}: {status} {text}\n{body}");
    text
}

/// Runs a case on the dataset `ds`, which others have been on before.
fn over_http(base: &str, ds: &str, case: &Case) {
    let (dataset, admin) = (format!("{base}/{ds}"), format!("{base}/$/datasets/{ds}"));
    let set = |to: &str| {
        done(
            "POST",
            &format!("{admin}/on-violation?onViolation={to}"),
            "text/plain",
            "",
        )
    };
    // An update can't delete a blank node by its name.
    let named = |text: &str| text.replace("_:b", "ex:blank");
    let shapes = turtle(&case.shapes);
    let compiled = Shapes::compile(&graph(&case.shapes)).unwrap();
    let states = case
        .states
        .iter()
        .map(|s| s.iter().map(|t| named(t)).collect::<Vec<_>>());
    let states: Vec<Vec<String>> = states.collect();
    let check = |expected: &Rows| {
        let sent = done("POST", &format!("{dataset}/shacl"), "text/turtle", &shapes);
        assert_eq!(&in_report(&sent), expected, "{}: /shacl", case.name);
        let url = format!("{admin}/validate?shapes=urn:shapes");
        let stored = done("POST", &url, "text/turtle", "");
        assert_eq!(&in_report(&stored), expected, "{}: /validate", case.name);
    };

    set("flag");
    done(
        "PUT",
        &format!("{dataset}/data?graph=urn:shapes"),
        "text/turtle",
        &shapes,
    );
    let load = || {
        let data = turtle(&states[0].join("\n"));
        done(
            "PUT",
            &format!("{dataset}/data?default"),
            "text/turtle",
            &data,
        );
    };
    let results = |state: &[String]| in_memory(&compiled, &graph(&state.join("\n")));
    let change = |old: &[String], new: &[String]| {
        let only = |a: &[String], b: &[String]| {
            let own = a.iter().filter(|t| !b.contains(t)).cloned();
            own.collect::<Vec<_>>().join(" ")
        };
        let prefix = |(p, iri): &(&str, &str)| format!("PREFIX {p}: <{iri}> ");
        let prefixes: String = rows::PREFIXES.iter().map(prefix).collect();
        let (gone, added) = (only(old, new), only(new, old));
        format!("{prefixes} DELETE DATA {{ {gone} }} ; INSERT DATA {{ {added} }}")
    };

    // The writes one after another: the results are those of the data as it is then.
    load();
    check(&results(&states[0]));
    for pair in states.windows(2) {
        let update = change(&pair[0], &pair[1]);
        done(
            "POST",
            &format!("{dataset}/update"),
            "application/sparql-update",
            &update,
        );
        check(&results(&pair[1]));
    }
    if states.len() == 1 {
        return;
    }

    // The same with writes refused: RDF4J's protocol answers with the whole report.
    load();
    done(
        "PUT",
        &format!("{admin}/shapes/files/case.ttl"),
        "text/turtle",
        &shapes,
    );
    set("refuse");
    let statements = format!("{base}/repositories/{ds}/statements");
    let mut now = states[0].clone();
    for pair in states.windows(2) {
        let mut next = now.clone();
        next.retain(|t| !pair[0].contains(t) || pair[1].contains(t));
        next.extend(pair[1].iter().filter(|t| !pair[0].contains(t)).cloned());
        let (had, would) = (results(&now), results(&next));
        let new = would
            .difference(&had)
            .filter(|r| r.contains("\tsh:Violation\t"));
        let new: Rows = new.cloned().collect();
        let update = change(&now, &next);
        let (status, text) = send("POST", &statements, "application/sparql-update", &update);
        let said = if status == 409 {
            in_report(&text)
        } else {
            assert_eq!(status, 204, "{}: {text}", case.name);
            now = next;
            Rows::new()
        };
        // One that a node had comes back with a new link to it (#1659): see differences.txt.
        assert!(
            new.is_subset(&said) && said.is_subset(&would) && (status != 409 || !said.is_empty()),
            "{}: refused for {said:#?}, not {new:#?}",
            case.name
        );
        check(&results(&now));
    }
}

/// The cases, or those of a file: see the README.
fn cases() -> Vec<Case> {
    let other = std::env::var("SHACL_CASES").ok();
    let text = other.map(|f| std::fs::read_to_string(f).unwrap());
    rows::read(text.as_deref().unwrap_or(CASES))
}

fn in_threads(cases: &[Case], run: impl Fn(usize, &Case) + Sync) {
    let run = &run;
    thread::scope(|s| {
        for (i, part) in cases.chunks(cases.len().div_ceil(THREADS)).enumerate() {
            s.spawn(move || part.iter().for_each(|case| run(i, case)));
        }
    });
}

#[test]
fn the_server_gives_the_same_results_and_refuses_what_adds_one() {
    let dir = tripletrail_testdir::tempdir("shacl-ways");
    let engine = |i| (format!("ds{i}"), Engine::new_tripletrail());
    let server = Server::bind(
        "127.0.0.1:0",
        (0..THREADS).map(engine).collect::<Vec<_>>(),
        Options {
            threads: 2 * THREADS,
            location: Some(dir.join("data")),
            admin_token: Some(TOKEN.to_owned()),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    in_threads(&cases(), |i, case| {
        over_http(&base, &format!("ds{i}"), case)
    });
}

/// `tripletrail validate`, with files and with a dataset on disk.
#[test]
fn the_command_line_gives_the_same_results() {
    let dir = tripletrail_testdir::tempdir("shacl-ways-cli");
    // The report has names of its own for the blank nodes of the data.
    let unnamed = |rows: Rows| -> Rows {
        let without = |r: String| (1..=3).fold(r, |r, i| r.replace(&format!("_:b{i}"), "_"));
        rows.into_iter().map(without).collect()
    };
    let run = |args: &[&str], report: &Path, expected: &Rows, name: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(args)
            .arg("--report")
            .arg(report)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        let status = i32::from(!expected.is_empty());
        assert_eq!(out.status.code(), Some(status), "{name}: {said}");
        let found = in_report(&std::fs::read_to_string(report).unwrap());
        assert_eq!(&found, expected, "{name}: {args:?}");
    };
    in_threads(&cases(), |i, case| {
        let path = |name: &str| dir.join(format!("{i}-{name}"));
        let (shapes, data, report) = (path("shapes.ttl"), path("data.ttl"), path("report.nt"));
        let state = case.states.last().unwrap().join("\n");
        std::fs::write(&shapes, turtle(&case.shapes)).unwrap();
        std::fs::write(&data, turtle(&state)).unwrap();
        let compiled = Shapes::compile(&graph(&case.shapes)).unwrap();
        let expected = unnamed(in_memory(&compiled, &graph(&state)));
        let (shapes, data) = (shapes.to_str().unwrap(), data.to_str().unwrap());
        run(
            &["validate", "--data", data, "--shapes", shapes],
            &report,
            &expected,
            &case.name,
        );
    });

    // From a dataset on disk, with the shapes in a graph of their own; a few, as each is slow.
    let mut on_disk = cases();
    on_disk.retain(|case| case.states.len() > 1);
    let on_disk: Vec<Case> = on_disk.into_iter().step_by(10).take(20).collect();
    in_threads(&on_disk, |_, case| {
        let path = |name: &str| dir.join(format!("{}-{name}", case.name));
        let (shapes, data) = (path("shapes.ttl"), path("data.ttl"));
        std::fs::write(&shapes, turtle(&case.shapes)).unwrap();
        std::fs::write(&data, turtle(&case.states[0].join("\n"))).unwrap();
        let location = path("store");
        let location = ["--location", location.to_str().unwrap()];
        for (file, graph) in [(&data, "urn:data"), (&shapes, "urn:shapes")] {
            let mut load = Command::new(env!("CARGO_BIN_EXE_tripletrail"));
            let load = load.arg("load").args(location).args(["--graph", graph]);
            let out = load.arg(file).output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let compiled = Shapes::compile(&graph(&case.shapes)).unwrap();
        let expected = in_memory(&compiled, &graph(&case.states[0].join("\n")));
        let graphs = ["--data-graph", "urn:data", "--shapes-graph", "urn:shapes"];
        let args = [&["validate"], &location[..], &graphs].concat();
        run(&args, &path("report.nt"), &unnamed(expected), &case.name);
    });
}
