//! `tripletrail query`, `update`, `dump` and `convert`: Jena's `arq`, `tdb2.tdbupdate`,
//! `tdb2.tdbdump` and `riot`, without a server.

use std::path::Path;
use std::process::Command;

fn scratch(name: &str) -> tripletrail_testdir::TestDir {
    let dir = tripletrail_testdir::tempdir(&format!("offline-{name}"));
    std::fs::write(
        dir.join("a.ttl"),
        "@prefix ex: <http://ex/> .\nex:a ex:name \"A\" ; ex:next ex:b .\nex:b ex:name \"B\" .\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("g.nq"),
        "<http://ex/c> <http://ex/name> \"C\" <http://ex/g> .\n",
    )
    .unwrap();
    dir
}

fn tripletrail(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

/// Standard output, after checking the command succeeded.
fn ok(out: std::process::Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn query_runs_on_data_files() {
    let dir = scratch("query");
    let names = "SELECT ?n WHERE { ?s <http://ex/name> ?n } ORDER BY ?n";
    let out = ok(tripletrail(
        &dir,
        &[
            "query", "--data", "a.ttl", "--data", "g.nq", "--query", names,
        ],
    ));
    assert_eq!(out, "?n\n\"A\"\n\"B\"\n");
    let out = ok(tripletrail(
        &dir,
        &[
            "query",
            "--data",
            "a.ttl",
            "--data",
            "g.nq",
            "--union-default-graph",
            "--format",
            "csv",
            "--query",
            names,
        ],
    ));
    assert_eq!(out, "n\r\nA\r\nB\r\nC\r\n");
    std::fs::write(dir.join("q.rq"), "ASK { ?s ?p \"B\" }").unwrap();
    assert_eq!(
        ok(tripletrail(
            &dir,
            &["query", "--data", "a.ttl", "--query", "q.rq"]
        )),
        "true\n"
    );
    let out = ok(tripletrail(
        &dir,
        &[
            "query",
            "--data",
            "a.ttl",
            "--query",
            "CONSTRUCT WHERE { ?s <http://ex/next> ?o }",
            "--format",
            "nt",
        ],
    ));
    assert_eq!(out, "<http://ex/a> <http://ex/next> <http://ex/b> .\n");
    // Either a dataset on disk or files, not both, and not neither.
    assert!(
        !tripletrail(&dir, &["query", "--query", "ASK {}"])
            .status
            .success()
    );
    assert!(
        !tripletrail(
            &dir,
            &["query", "--location", "nowhere", "--query", "ASK {}"]
        )
        .status
        .success()
    );
}

/// #2032: the server's warning about two coordinate systems, once and only on standard error.
#[test]
fn query_warns_of_two_coordinate_systems() {
    let dir = scratch("crs");
    std::fs::write(
        dir.join("g.ttl"),
        r#"@prefix geo: <http://www.opengis.net/ont/geosparql#> . @prefix ex: <http://e/> .
ex:a geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(155000 463000)"^^geo:wktLiteral .
ex:b geo:asWKT "<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(155001 463000)"^^geo:wktLiteral ."#,
    )
    .unwrap();
    let run = |point: &str| {
        let query = format!(
            r#"PREFIX geo: <http://www.opengis.net/ont/geosparql#> PREFIX st: <http://w3id.org/tripletrail/st#>
SELECT (st:ST_Distance(?a, "{point}"^^geo:wktLiteral) AS ?d) {{ ?g geo:asWKT ?a }} ORDER BY ?g"#
        );
        let out = tripletrail(&dir, &["query", "--data", "g.ttl", "--query", &query]);
        let said = String::from_utf8(out.stderr.clone()).unwrap();
        (ok(out), said)
    };
    let (rows, said) = run("POINT(5.03 52.0378)");
    assert_eq!(rows, "?d\n\n\n");
    assert_eq!(said.matches("warning: ").count(), 1, "{said}");
    assert!(
        said.contains("Geometries in two coordinate systems, EPSG:28992 and CRS84"),
        "{said}"
    );
    let (rows, said) = run("<http://www.opengis.net/def/crs/EPSG/0/28992> POINT(155000 463000)");
    assert_eq!(rows.lines().count(), 3, "{rows}");
    assert!(!said.contains("warning"), "{said}");
}

#[test]
fn update_and_dump_a_dataset_on_disk() {
    let dir = scratch("update");
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "a.ttl", "g.nq"],
    ));
    ok(tripletrail(
        &dir,
        &[
            "update",
            "--location",
            "db",
            "--update",
            "DELETE WHERE { <http://ex/a> <http://ex/next> ?o }",
        ],
    ));
    let out = ok(tripletrail(&dir, &["dump", "--location", "db"]));
    let mut lines: Vec<_> = out.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "<http://ex/a> <http://ex/name> \"A\" .",
            "<http://ex/b> <http://ex/name> \"B\" .",
            "<http://ex/c> <http://ex/name> \"C\" <http://ex/g> .",
        ]
    );
    // Turtle holds one graph: refused, with nothing written, unless one is chosen.
    let refused = tripletrail(&dir, &["dump", "--location", "db", "--format", "ttl"]);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    let out = ok(tripletrail(
        &dir,
        &[
            "dump",
            "--location",
            "db",
            "--graph",
            "http://ex/g",
            "--format",
            "nt",
        ],
    ));
    assert_eq!(out, "<http://ex/c> <http://ex/name> \"C\" .\n");
    ok(tripletrail(
        &dir,
        &[
            "dump",
            "--location",
            "db",
            "--graph",
            "default",
            "--output",
            "default.nt",
        ],
    ));
    let default = std::fs::read_to_string(dir.join("default.nt")).unwrap();
    assert_eq!(default.lines().count(), 2);
}

#[test]
fn update_on_files_writes_the_dataset() {
    let dir = scratch("update-files");
    ok(tripletrail(
        &dir,
        &[
            "update",
            "--data",
            "a.ttl",
            "--update",
            "INSERT { ?s <http://ex/label> ?n } WHERE { ?s <http://ex/name> ?n }",
            "--output",
            "out.nt",
        ],
    ));
    let out = std::fs::read_to_string(dir.join("out.nt")).unwrap();
    assert_eq!(out.lines().count(), 5);
    assert!(out.contains("<http://ex/b> <http://ex/label> \"B\" ."));
    // A dataset on disk keeps its changes: there is nothing to write to.
    assert!(
        !tripletrail(
            &dir,
            &[
                "update",
                "--location",
                ".",
                "--update",
                "CLEAR ALL",
                "--output",
                "x.nq"
            ]
        )
        .status
        .success()
    );
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut out, data).unwrap();
    out.finish().unwrap()
}

const RELATIVE: &str = r##"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:e="http://ex/">
  <e:Breaker rdf:ID="_B1"><e:in rdf:resource="#_F1"/></e:Breaker>
</rdf:RDF>"##;

/// #2254: `--base` gives the relative IRIs of a file their address, in every command that reads
/// files; without it the error says what is missing.
#[test]
fn a_base_is_given_to_files_with_relative_iris() {
    let dir = scratch("base");
    std::fs::write(dir.join("m.rdf"), RELATIVE).unwrap();
    std::fs::write(
        dir.join("shapes.ttl"),
        "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://ex/> .
         ex:S a sh:NodeShape ; sh:targetClass ex:Breaker ; sh:property [ sh:path ex:in ; sh:minCount 1 ] .",
    )
    .unwrap();
    let commands: [&[&str]; 7] = [
        &["load", "--location", "db", "m.rdf"],
        &[
            "query",
            "--data",
            "m.rdf",
            "--query",
            "ASK { <http://m/x#_B1> ?p <http://m/x#_F1> }",
        ],
        &[
            "query",
            "--data",
            "m.rdf",
            "a.ttl",
            "--query",
            "ASK { <http://m/x#_B1> ?p <http://m/x#_F1> }",
        ],
        &["validate", "--data", "m.rdf", "--shapes", "shapes.ttl"],
        &["entail", "--data", "m.rdf"],
        &["infer", "--data", "m.rdf", "--shapes", "shapes.ttl"],
        &["diff", "m.rdf", "a.ttl"],
    ];
    for command in commands {
        let out = tripletrail(&dir, command);
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "{command:?}");
        assert!(
            error.contains("m.rdf") && error.contains("no base address; give one with --base IRI"),
            "{command:?}: {error}"
        );
        let mut with = command.to_vec();
        with.splice(1..1, ["--base", "http://m/x"]);
        let out = tripletrail(&dir, &with);
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        // `diff` ends with 1 when there are differences.
        assert!(
            out.status.success() || command[0] == "diff",
            "{with:?}: {error}"
        );
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        if command[0] == "query" {
            assert!(said.contains("true"), "{said}");
        }
        if command[0] == "diff" {
            assert!(!error.contains("base address"), "{error}");
        }
    }
    let held = ok(tripletrail(
        &dir,
        &[
            "query",
            "--location",
            "db",
            "--query",
            "SELECT ?s { ?s a <http://ex/Breaker> }",
        ],
    ));
    assert!(held.contains("<http://m/x#_B1>"), "{held}");
    let out = tripletrail(
        &dir,
        &["load", "--base", "x y", "--location", "db", "m.rdf"],
    );
    assert!(!out.status.success());
}

/// #2272: an unknown `rdf:parseType` is read as `Literal`, with one warning for each value.
#[test]
fn an_unknown_parse_type_is_a_literal_with_a_warning() {
    let dir = scratch("parse-type");
    std::fs::write(
        dir.join("d.rdf"),
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:e="http://ex/">
<rdf:Description rdf:about="http://ex/d"><e:f rdf:parseType="Statements"><e:x>1</e:x></e:f>
<e:g rdf:parseType="Statements">two</e:g></rdf:Description></rdf:RDF>"#,
    )
    .unwrap();
    let out = tripletrail(&dir, &["convert", "d.rdf", "--to", "nt"]);
    let warned = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(
        warned.matches("rdf:parseType=\"Statements\"").count(),
        1,
        "{warned}"
    );
    let triples = ok(out);
    assert_eq!(triples.lines().count(), 2, "{triples}");
    assert_eq!(triples.matches("XMLLiteral>").count(), 2, "{triples}");
}

/// #2063: the commands read `.gz` files, as the server writes its backups, and refuse one that
/// is cut off.
#[test]
fn gzipped_files_are_read() {
    let dir = scratch("gzip");
    let turtle = std::fs::read(dir.join("a.ttl")).unwrap();
    std::fs::write(dir.join("a.ttl.gz"), gzip(&turtle)).unwrap();
    std::fs::write(dir.join("a.trig.gz"), gzip(&turtle)).unwrap();
    for (from, to) in [("a.ttl", "a.nt"), ("a.ttl", "a.nq"), ("a.ttl", "a.trix")] {
        ok(tripletrail(&dir, &["convert", from, "--output", to]));
        let data = std::fs::read(dir.join(to)).unwrap();
        std::fs::write(dir.join(format!("{to}.gz")), gzip(&data)).unwrap();
    }
    let digest = ok(tripletrail(&dir, &["canon", "--digest", "a.ttl"]));
    std::fs::write(
        dir.join("shapes.ttl"),
        "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://ex/> .
         ex:S a sh:NodeShape ; sh:targetSubjectsOf ex:name ;
           sh:property [ sh:path ex:name ; sh:minCount 1 ] .",
    )
    .unwrap();
    for (i, file) in ["a.ttl.gz", "a.trig.gz", "a.nt.gz", "a.nq.gz", "a.trix.gz"]
        .into_iter()
        .enumerate()
    {
        let run = |args: &[&str]| ok(tripletrail(&dir, args));
        assert_eq!(run(&["canon", "--digest", file]), digest, "{file}");
        assert_eq!(run(&["convert", file, "--to", "nt"]).lines().count(), 3);
        run(&["diff", "a.ttl", file]);
        let count = "SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }";
        let out = run(&["query", "--data", file, "--query", count]);
        assert_eq!(out.lines().last(), Some("3"), "{file}");
        run(&["validate", "--data", file, "--shapes", "shapes.ttl"]);
        let dataset = format!("d{i}");
        run(&["load", "--location", "db", "--dataset", &dataset, file]);
        let dump = run(&["dump", "--location", "db", "--dataset", &dataset]);
        assert_eq!(dump.lines().count(), 3, "{file}");
    }

    let whole = std::fs::read(dir.join("a.nq.gz")).unwrap();
    std::fs::write(dir.join("cut.nq.gz"), &whole[..whole.len() - 12]).unwrap();
    for args in [
        &["canon", "--digest", "cut.nq.gz"][..],
        &["convert", "cut.nq.gz", "--to", "nt"],
        &[
            "query",
            "--data",
            "cut.nq.gz",
            "--query",
            "ASK { ?s ?p ?o }",
        ],
        &["load", "--location", "db", "--dataset", "cut", "cut.nq.gz"],
    ] {
        let out = tripletrail(&dir, args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            error.contains("cut.nq.gz: ")
                && error.contains("the file ends in the middle of its compressed data"),
            "{error}"
        );
    }
    let left = tripletrail(&dir, &["dump", "--location", "db", "--dataset", "cut"]);
    assert_eq!(left.stdout, b"", "nothing of the cut file is loaded");
}

/// #2082: Jena names TriX's root element `trix`.
#[test]
fn trix_is_read_with_either_root_element() {
    let dir = scratch("trix");
    for (root, reads) in [("trix", true), ("TriX", true), ("rdf", false)] {
        std::fs::write(
            dir.join("j.trix"),
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<{root} xmlns="http://www.w3.org/2004/03/trix/trix-1/"><graph><triple><uri>urn:t:s</uri><uri>urn:t:p</uri><plainLiteral>x</plainLiteral></triple></graph></{root}>"#
            ),
        )
        .unwrap();
        let out = tripletrail(&dir, &["convert", "j.trix"]);
        assert_eq!(out.status.success(), reads, "{root}");
        if reads {
            assert_eq!(ok(out), "<urn:t:s> <urn:t:p> \"x\" .\n");
        }
    }
}

#[test]
fn convert_validate_and_count() {
    let dir = scratch("convert");
    let out = ok(tripletrail(&dir, &["convert", "a.ttl", "g.nq"]));
    assert_eq!(out.lines().count(), 4);
    assert!(out.contains("<http://ex/c> <http://ex/name> \"C\" <http://ex/g> ."));
    ok(tripletrail(&dir, &["convert", "a.ttl", "--output", "a.nt"]));
    assert_eq!(
        std::fs::read_to_string(dir.join("a.nt"))
            .unwrap()
            .lines()
            .count(),
        3
    );
    let out = ok(tripletrail(&dir, &["convert", "--to", "turtle", "a.nt"]));
    assert!(
        out.contains("<http://ex/a> <http://ex/name> \"A\" ;"),
        "{out}"
    );
    // A file without an extension, with its format given.
    std::fs::copy(dir.join("a.nt"), dir.join("data")).unwrap();
    assert_eq!(
        ok(tripletrail(
            &dir,
            &["convert", "--syntax", "nt", "--count", "data"]
        )),
        "data: 3 triples\n"
    );
    std::fs::write(dir.join("bad.nt"), "<a> <b> .\n").unwrap();
    let out = tripletrail(&dir, &["convert", "--validate", "a.ttl", "bad.nt"]);
    assert!(!out.status.success());
    let out = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.starts_with("a.ttl: valid, 3 triples\nbad.nt: "),
        "{out}"
    );
}

/// Blank node labels are scoped to a file, as Jena reads them: two files that both use `_:b1`
/// have two blank nodes.
#[test]
fn blank_nodes_of_different_files_stay_apart() {
    let dir = scratch("blank");
    std::fs::write(
        dir.join("one.ttl"),
        "@prefix : <http://ex/> .\n:a :p _:b1 . _:b1 :name \"file one\" .\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("two.ttl"),
        "@prefix : <http://ex/> .\n:c :p _:b1 . _:b1 :name \"file two\" .\n",
    )
    .unwrap();
    let names = "SELECT ?s ?n { ?s <http://ex/p> ?b . ?b <http://ex/name> ?n } ORDER BY ?s";
    for data in [
        &["--data", "one.ttl", "two.ttl"][..],
        &["--data", "one.ttl", "--data", "two.ttl"][..],
    ] {
        let mut args = vec!["query", "--format", "csv", "--query", names];
        args.extend_from_slice(data);
        assert_eq!(
            ok(tripletrail(&dir, &args)),
            "s,n\r\nhttp://ex/a,file one\r\nhttp://ex/c,file two\r\n"
        );
    }
    // Converted together, each file keeps its blank nodes: two of them, each with one name,
    // and the triples of one file still share theirs.
    let out = ok(tripletrail(
        &dir,
        &["convert", "--to", "nt", "one.ttl", "two.ttl"],
    ));
    let mut blanks: Vec<&str> = out
        .lines()
        .flat_map(|l| l.split(' '))
        .filter(|t| t.starts_with("_:"))
        .collect();
    blanks.sort_unstable();
    blanks.dedup();
    assert_eq!(blanks.len(), 2, "{out}");
    for b in &blanks {
        assert_eq!(out.matches(&format!("{b} ")).count(), 2, "{out}");
    }
    // One file alone keeps its labels.
    assert!(ok(tripletrail(&dir, &["convert", "--to", "nt", "one.ttl"])).contains("_:b1 "));
}

/// `convert`, `load`, `dump` and `query --data` read and write RDF/JSON (`.rj`) and TriX
/// (`.trix`), as `riot` does (#831).
#[test]
fn rdf_json_and_trix_on_the_command_line() {
    let dir = scratch("formats");
    ok(tripletrail(&dir, &["convert", "a.ttl", "--output", "a.rj"]));
    ok(tripletrail(
        &dir,
        &["convert", "a.ttl", "g.nq", "--output", "all.trix"],
    ));
    let rj: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("a.rj")).unwrap()).unwrap();
    assert_eq!(rj["http://ex/a"]["http://ex/name"][0]["value"], "A");
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "all.trix", "a.rj"],
    ));
    let out = ok(tripletrail(
        &dir,
        &["dump", "--location", "db", "--format", "nq"],
    ));
    let mut lines: Vec<_> = out.lines().collect();
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(lines.len(), 4, "{out}");
    assert!(lines.contains(&"<http://ex/c> <http://ex/name> \"C\" <http://ex/g> ."));
    let names = "SELECT ?n WHERE { ?s <http://ex/name> ?n } ORDER BY ?n";
    assert_eq!(
        ok(tripletrail(
            &dir,
            &[
                "query", "--format", "csv", "--query", names, "--data", "a.rj"
            ]
        )),
        "n\r\nA\r\nB\r\n"
    );
    let trix = ok(tripletrail(
        &dir,
        &["dump", "--location", "db", "--format", "trix"],
    ));
    assert!(trix.contains("<uri>http://ex/g</uri>"), "{trix}");
    // Jena's binary RDF: written and read back the same.
    ok(tripletrail(
        &dir,
        &["convert", "a.ttl", "g.nq", "--output", "all.trdf"],
    ));
    ok(tripletrail(
        &dir,
        &["convert", "all.trdf", "--output", "all.prdf"],
    ));
    let back = ok(tripletrail(&dir, &["convert", "--to", "nq", "all.prdf"]));
    let mut back: Vec<_> = back.lines().collect();
    back.sort_unstable();
    let mut expected: Vec<_> = out.lines().collect();
    expected.sort_unstable();
    expected.dedup();
    assert_eq!(back, expected);
    // `--validate` reports a bad document as it does one in another format.
    std::fs::write(dir.join("bad.rj"), "[]").unwrap();
    let out = tripletrail(&dir, &["convert", "--validate", "bad.rj"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("not an object"));
}

/// Files that RDF4J 5.1.3 wrote, in both versions of its format (#2291).
#[test]
fn binary_rdf_of_rdf4j_on_the_command_line() {
    const WRITTEN: &str = "\
        <urn:s> <urn:p> \"é😀\" .\n\
        <urn:s> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <urn:C> <urn:g> .\n\
        <urn:s> <urn:p> \"4\"^^<http://www.w3.org/2001/XMLSchema#integer> <urn:g> .\n\
        <urn:s> <http://www.opengis.net/ont/geosparql#asWKT> \"POINT(4.5 50.8)\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> <urn:g> .\n\
        _:b1 <urn:p> \"hallo\"@nl .\n\
        _:b1 <urn:p> _:b2 <urn:h> .\n";
    let dir = scratch("binary-rdf");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rdf4j-fixtures");
    for version in ["version-1.brf", "version-2.brf"] {
        std::fs::copy(fixtures.join(version), dir.join(version)).unwrap();
        assert_eq!(ok(tripletrail(&dir, &["convert", version])), WRITTEN);
    }
    ok(tripletrail(
        &dir,
        &["convert", "version-1.brf", "--output", "ours.brf"],
    ));
    assert_eq!(ok(tripletrail(&dir, &["convert", "ours.brf"])), WRITTEN);
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "version-2.brf"],
    ));
    // Triples without a graph go to the one that is named.
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "--graph", "urn:new", "ours.brf"],
    ));
    let count = |graph: &str| {
        let query = format!("SELECT (COUNT(*) AS ?n) {{ {graph} }}");
        ok(tripletrail(
            &dir,
            &[
                "query",
                "--location",
                "db",
                "--format",
                "csv",
                "--query",
                &query,
            ],
        ))
    };
    assert_eq!(count("?s ?p ?o"), "n\r\n2\r\n");
    assert_eq!(count("GRAPH <urn:new> { ?s ?p ?o }"), "n\r\n2\r\n");
    let dump = ["dump", "--location", "db", "--output", "all.brf"];
    ok(tripletrail(&dir, &dump));
    let counted = ok(tripletrail(&dir, &["convert", "--count", "all.brf"]));
    assert!(counted.contains(": 9 "), "{counted}");
    // A file that was cut off is an error, and nothing of it is loaded.
    let whole = std::fs::read(dir.join("ours.brf")).unwrap();
    std::fs::write(dir.join("cut.brf"), &whole[..whole.len() - 1]).unwrap();
    for command in [
        &["convert", "--validate", "cut.brf"][..],
        &["load", "--location", "db", "--graph", "urn:cut", "cut.brf"],
    ] {
        let out = tripletrail(&dir, command);
        assert!(!out.status.success());
        let said = [out.stdout, out.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        assert!(said.contains("Truncated binary RDF"), "{said}");
    }
    assert_eq!(count("GRAPH <urn:cut> { ?s ?p ?o }"), "n\r\n0\r\n");
}

#[test]
fn jena_rules_become_shacl_rules_that_infer_runs() {
    let dir = scratch("jena-rules");
    std::fs::write(
        dir.join("rules.txt"),
        "@prefix ex: <http://ex/> .\n\
         [transitive: (?a ex:next ?b), (?b ex:next ?c) -> (?a ex:next ?c)]\n\
         [label: (?x rdf:type ex:Station), (?x ex:code ?c), strConcat('ST-', ?c, ?l) -> (?x rdfs:label ?l)]\n\
         [fast: (?s ex:speed ?v), greaterThan(?v, 160), noValue(?s ex:slow 'yes') -> (?s rdf:type ex:Fast)]\n\
         [back: (?x ex:near ?y) <- (?y ex:near ?x)]\n\
         [skolem: (?a ex:p ?b) -> (?a ex:q f(?b))]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("data.ttl"),
        "@prefix ex: <http://ex/> .\n\
         ex:a ex:next ex:b . ex:b ex:next ex:c . ex:c ex:next ex:d .\n\
         ex:s1 a ex:Station ; ex:code \"OSL\" .\n\
         ex:t1 ex:speed 200 . ex:t2 ex:speed 200 ; ex:slow \"yes\" . ex:t3 ex:speed 100 .\n\
         ex:m ex:near ex:n .\n",
    )
    .unwrap();
    let out = tripletrail(&dir, &["import-jena-rules", "rules.txt"]);
    let shapes = ok(out.clone());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("4 rules translated, 1 left out"),
        "{stderr}"
    );
    assert!(stderr.contains("skolem:"), "{stderr}");
    std::fs::write(dir.join("rules.ttl"), shapes).unwrap();
    let inferred = ok(tripletrail(
        &dir,
        &["infer", "--data", "data.ttl", "--shapes", "rules.ttl"],
    ));
    let mut lines: Vec<_> = inferred.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "<http://ex/a> <http://ex/next> <http://ex/c> .",
            "<http://ex/a> <http://ex/next> <http://ex/d> .",
            "<http://ex/b> <http://ex/next> <http://ex/d> .",
            "<http://ex/n> <http://ex/near> <http://ex/m> .",
            "<http://ex/s1> <http://www.w3.org/2000/01/rdf-schema#label> \"ST-OSL\" .",
            "<http://ex/t1> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <http://ex/Fast> .",
        ]
    );
    // A rule file that does not read names its line.
    std::fs::write(dir.join("bad.txt"), "[r: (?a ex:p ?b) -> (?a ex:q ?b)]").unwrap();
    let out = tripletrail(&dir, &["import-jena-rules", "bad.txt"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("line 1"));
}

/// `tripletrail load` gives each file its own blank nodes, as `tdb2.tdbloader` does (#840): two
/// files that use `_:b1`, loaded at once or one after the other, have two blank nodes.
#[test]
fn load_keeps_the_blank_nodes_of_each_file_apart() {
    let dir = scratch("load-blank");
    std::fs::write(
        dir.join("one.ttl"),
        "@prefix : <http://ex/> .\n:a :p _:b1 . _:b1 :name \"one\" .\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("two.nt"),
        "<http://ex/c> <http://ex/p> _:b1 .\n_:b1 <http://ex/name> \"two\" .\n",
    )
    .unwrap();
    let names = "SELECT ?s ?n { ?s <http://ex/p> ?b . ?b <http://ex/name> ?n } ORDER BY ?s";
    let expected = "s,n\r\nhttp://ex/a,one\r\nhttp://ex/c,two\r\n";
    let query = |db: &str| {
        ok(tripletrail(
            &dir,
            &[
                "query",
                "--location",
                db,
                "--format",
                "csv",
                "--query",
                names,
            ],
        ))
    };
    ok(tripletrail(
        &dir,
        &["load", "--location", "db1", "one.ttl", "two.nt"],
    ));
    assert_eq!(query("db1"), expected);
    ok(tripletrail(&dir, &["load", "--location", "db2", "one.ttl"]));
    ok(tripletrail(&dir, &["load", "--location", "db2", "two.nt"]));
    assert_eq!(query("db2"), expected);
}

/// A dump loaded again gets new blank nodes, and their labels keep their length (#840): a
/// backup restored or an ETL step that dumps and reloads does not lengthen them each time.
#[test]
fn loading_a_dump_again_does_not_lengthen_labels() {
    let dir = scratch("reload");
    std::fs::write(dir.join("r0.nq"), "_:b1 <http://ex/p> \"a\" .\n").unwrap();
    let mut labels = Vec::new();
    for i in 0..3 {
        let db = format!("rl{i}");
        ok(tripletrail(
            &dir,
            &["load", "--location", &db, &format!("r{i}.nq")],
        ));
        let next = format!("r{}.nq", i + 1);
        ok(tripletrail(
            &dir,
            &["dump", "--location", &db, "--output", &next],
        ));
        let text = std::fs::read_to_string(dir.join(&next)).unwrap();
        let label = text.split(' ').next().unwrap().to_owned();
        assert_eq!(label.len(), 2 + 32, "{text}");
        labels.push(label);
    }
    // Each load made a new node.
    assert_ne!(labels[0], labels[1]);
    assert_ne!(labels[1], labels[2]);
}

/// `tripletrail load` keeps WKT in binary form in a new dataset (#152), `--keep-wkt-text`
/// keeps the text, an existing dataset keeps its setting unless a flag changes it, and the
/// results show the same text either way.
#[test]
fn load_keeps_wkt_in_binary_form_in_a_new_dataset() {
    let dir = scratch("load-wkt");
    let wkt = "POINT(4.3357 50.8355)";
    std::fs::write(
        dir.join("p.nt"),
        format!(
            "<http://ex/p> <http://www.opengis.net/ont/geosparql#asWKT> \"{wkt}\"^^<http://www.opengis.net/ont/geosparql#wktLiteral> .\n"
        ),
    )
    .unwrap();
    let binary = |db: &str| dir.join(db).join("ds").join("render-wkt").is_file();
    let text = |db: &str| {
        ok(tripletrail(
            &dir,
            &[
                "query",
                "--location",
                db,
                "--format",
                "csv",
                "--query",
                "SELECT ?w { ?p <http://www.opengis.net/ont/geosparql#asWKT> ?w }",
            ],
        ))
    };
    ok(tripletrail(&dir, &["load", "--location", "on", "p.nt"]));
    assert!(binary("on"));
    ok(tripletrail(
        &dir,
        &["load", "--location", "off", "--keep-wkt-text", "p.nt"],
    ));
    assert!(!binary("off"));
    // An existing dataset keeps its setting, and a flag changes it.
    ok(tripletrail(&dir, &["load", "--location", "off", "a.ttl"]));
    assert!(!binary("off"));
    ok(tripletrail(
        &dir,
        &["load", "--location", "off", "--render-wkt", "a.ttl"],
    ));
    assert!(binary("off"));
    ok(tripletrail(
        &dir,
        &["load", "--location", "on", "--keep-wkt-text", "a.ttl"],
    ));
    assert!(!binary("on"));
    for db in ["on", "off"] {
        assert_eq!(text(db), format!("w\r\n{wkt}\r\n"), "{db}");
    }
    let both = tripletrail(
        &dir,
        &[
            "load",
            "--location",
            "x",
            "--render-wkt",
            "--keep-wkt-text",
            "p.nt",
        ],
    );
    assert!(!both.status.success());
}

/// A command that builds the spatial index and exits while the index is saved beside the
/// checkpoint (#707): it waits for the save, so the dataset keeps the whole file and no
/// `.tmp`, and says so when the wait took over a second.
#[test]
fn a_command_that_exits_during_an_index_save_leaves_it_whole() {
    let dir = scratch("slow-save");
    let mut ttl = String::from(
        "@prefix ex: <http://example.com/> .\n@prefix geo: <http://www.opengis.net/ont/geosparql#> .\n",
    );
    for i in 0..40 {
        for j in 0..40 {
            let (x, y) = (4.30 + f64::from(i) * 0.01, 50.80 + f64::from(j) * 0.006);
            ttl += &format!(
                "ex:p{i}_{j} geo:hasGeometry [ geo:asWKT \"POINT({x} {y})\"^^geo:wktLiteral ] .\n"
            );
        }
    }
    std::fs::write(dir.join("points.ttl"), ttl).unwrap();
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "points.ttl"],
    ));
    let window = "PREFIX geo: <http://www.opengis.net/ont/geosparql#>
        PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
        SELECT (COUNT(*) AS ?n) WHERE { ?f geo:hasGeometry/geo:asWKT ?w
          FILTER(geof:sfIntersects(?w, \"POLYGON((4.3 50.8, 4.4 50.8, 4.4 50.9, 4.3 50.9, 4.3 50.8))\"^^geo:wktLiteral)) }";
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(&*dir)
        .env("TRIPLETRAIL_TEST_SAVE_DELAY_MS", "1500")
        .args(["query", "--location", "db", "--query", window])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(ok(out).contains("187"));
    assert!(stderr.contains("for the spatial index save"), "{stderr}");
    let mut names = Vec::new();
    let mut todo = vec![dir.join("db")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                todo.push(e.path());
            } else {
                names.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    assert!(names.iter().any(|n| n == "spatial.key"), "{names:?}");
    assert!(
        names
            .iter()
            .any(|n| n.ends_with(".idx") && n.starts_with("spatial-")),
        "{names:?}"
    );
    assert!(!names.iter().any(|n| n.ends_with(".tmp")), "{names:?}");
}

/// `tripletrail store compact` (#759): the dataset without the terms a delete left behind,
/// with the same answers.
#[test]
fn store_compact_drops_dead_terms() {
    let dir = scratch("compact");
    ok(tripletrail(
        &dir,
        &["load", "--location", "db", "a.ttl", "g.nq"],
    ));
    ok(tripletrail(
        &dir,
        &[
            "update",
            "--location",
            "db",
            "--update",
            "DELETE WHERE { ?s <http://ex/name> \"B\" }",
        ],
    ));
    let before = ok(tripletrail(&dir, &["dump", "--location", "db"]));
    let out = ok(tripletrail(&dir, &["store", "compact", "--location", "db"]));
    assert!(out.contains("dataset ds compacted in"), "{out}");
    assert!(out.contains("1 of "), "{out}");
    assert_eq!(ok(tripletrail(&dir, &["dump", "--location", "db"])), before);
    let again = ok(tripletrail(&dir, &["store", "compact", "--location", "db"]));
    assert_eq!(again, "dataset ds has no dead terms: nothing to do\n");
    let refused = tripletrail(
        &dir,
        &["store", "compact", "--location", "db", "--dataset", "x"],
    );
    assert!(!refused.status.success());
}

/// #2052, #2086: a predicate that RDF/XML can't write fails the command with its name, and
/// leaves no half file; blank nodes keep apart and their labels are XML names.
#[test]
fn rdf_xml_is_whole_or_an_error() {
    let dir = scratch("rdf-xml");
    std::fs::write(
        dir.join("bad.nt"),
        "<http://ex/a> <http://ex/p> \"1\" .\n<http://ex/a> <http://ex/12> \"2\" .\n",
    )
    .unwrap();
    for args in [
        &["convert", "bad.nt", "--output", "bad.rdf"][..],
        &["convert", "bad.nt", "--to", "rdf"],
        &[
            "query",
            "--data",
            "bad.nt",
            "--query",
            "CONSTRUCT WHERE { ?s ?p ?o }",
            "--output",
            "bad.rdf",
        ],
    ] {
        let out = tripletrail(&dir, args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(
            error.contains("RDF/XML cannot write the predicate <http://ex/12>"),
            "{error}"
        );
        assert!(!dir.join("bad.rdf").exists(), "{args:?}");
    }
    std::fs::write(
        dir.join("nodes.nt"),
        "_:03c2 <http://ex/p> _:x03c2 .\n_:x03c2 <http://ex/q> _:03c2 .\n",
    )
    .unwrap();
    ok(tripletrail(
        &dir,
        &["convert", "nodes.nt", "--output", "nodes.rdf"],
    ));
    ok(tripletrail(&dir, &["diff", "nodes.nt", "nodes.rdf"]));
}
