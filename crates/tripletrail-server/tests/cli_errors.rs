//! A failing command says what failed in a sentence, naming the file or address, rather than
//! Rust's debug form of the error (#804).

use std::process::Command;

fn tripletrail(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{args:?} succeeded");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!stderr.contains("Os {"), "{stderr}");
    assert!(!stderr.contains("Error: \""), "{stderr}");
    stderr
}

#[test]
fn load_names_a_missing_file() {
    let dir = tripletrail_testdir::tempdir("cli-errors-load");
    let stderr = tripletrail(
        &dir,
        &["load", "--location", "db", "--dataset", "a", "missing.ttl"],
    );
    assert!(
        stderr.contains("Error: missing.ttl does not exist"),
        "{stderr}"
    );
}

/// #1579: a large N-Triples or N-Quads file is parsed in parts, but its error has the line of
/// the file, and names the file.
#[test]
fn a_syntax_error_names_the_file_and_its_line() {
    let dir = tripletrail_testdir::tempdir("cli-errors-line");
    std::fs::write(dir.join("good.nt"), "<urn:s> <urn:p> <urn:o> .\n").unwrap();
    let mut text = String::new();
    for i in 0..200_000 {
        text += &if i == 150_000 {
            format!("<https://e.org/f{i}> \"oops\" \"name\" .\n")
        } else {
            format!("<https://e.org/f{i}> <https://e.org/a> \"name {i}\" .\n")
        };
    }
    for file in ["bad.nt", "bad.nq", "bad.ttl"] {
        std::fs::write(dir.join(file), &text).unwrap();
        let expected = format!(": {file}: Parser error at line 150001 ");
        let stderr = tripletrail(&dir, &["load", "--location", "db", "good.nt", file]);
        assert!(stderr.contains(&expected), "{stderr}");
        let stderr = tripletrail(
            &dir,
            &[
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--load",
                "good.nt",
                "--load",
                file,
            ],
        );
        assert!(stderr.contains(&expected), "{stderr}");
    }
}

#[test]
fn validate_names_a_missing_file() {
    let dir = tripletrail_testdir::tempdir("cli-errors-validate");
    std::fs::write(dir.join("x.ttl"), "").unwrap();
    let stderr = tripletrail(
        &dir,
        &["validate", "--data", "missing.nt", "--shapes", "x.ttl"],
    );
    assert!(
        stderr.contains("Error: missing.nt does not exist"),
        "{stderr}"
    );
}

/// Data conforms when nothing was checked: the command still succeeds, and says so (#1726).
#[test]
fn validate_warns_when_it_checked_nothing() {
    let dir = tripletrail_testdir::tempdir("cli-validate-nothing");
    let prefixes =
        "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <http://example.org/> .\n";
    for (name, text) in [
        (
            "data.ttl",
            "ex:t1 a ex:Truck ; ex:plate \"A\" . ex:t2 a ex:Truck ; ex:plate \"B\" .",
        ),
        ("empty.ttl", ""),
        ("untargeted.ttl", "ex:S a sh:NodeShape ; sh:closed true ."),
        (
            "lorry.ttl",
            "ex:S a sh:NodeShape ; sh:targetClass ex:Lorry ; sh:property [ sh:path ex:plate ; sh:minCount 1 ] .",
        ),
        (
            "both.ttl",
            "ex:S a sh:NodeShape ; sh:targetClass ex:Lorry ; sh:nodeKind sh:IRI .\n\
          ex:T a sh:NodeShape ; sh:targetClass ex:Truck ; sh:nodeKind sh:IRI .\n\
          ex:Off a sh:NodeShape ; sh:targetClass ex:Van ; sh:deactivated true .",
        ),
        (
            "truck.ttl",
            "ex:T a sh:NodeShape ; sh:targetClass ex:Truck ; sh:nodeKind sh:IRI .",
        ),
    ] {
        std::fs::write(dir.join(name), format!("{prefixes}{text}")).unwrap();
    }
    for (shapes, warning, summary) in [
        (
            "data.ttl",
            Some("warning: data.ttl: no shapes found, so nothing was checked"),
            "0 shapes, 0 focus nodes, 0 results",
        ),
        (
            "empty.ttl",
            Some("warning: empty.ttl: no shapes found, so nothing was checked"),
            "0 shapes, 0 focus nodes, 0 results",
        ),
        (
            "untargeted.ttl",
            Some("warning: untargeted.ttl: no shape has a target, so nothing was checked"),
            "0 shapes, 0 focus nodes, 0 results",
        ),
        (
            "lorry.ttl",
            Some("warning: 1 of 1 shapes matched no data: <http://example.org/S>"),
            "1 shape, 0 focus nodes, 0 results",
        ),
        (
            "both.ttl",
            Some("warning: 1 of 2 shapes matched no data: <http://example.org/S>"),
            "2 shapes, 2 focus nodes, 0 results",
        ),
        ("truck.ttl", None, "1 shape, 2 focus nodes, 0 results"),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .args(["validate", "--data", "data.ttl", "--shapes", shapes])
            .current_dir(&dir)
            .output()
            .unwrap();
        let stderr = String::from_utf8(run.stderr).unwrap();
        assert!(run.status.success(), "{shapes}: {stderr}");
        let said = stderr.lines().find(|l| l.starts_with("warning:"));
        assert_eq!(said, warning, "{shapes}");
        assert!(stderr.trim_end().ends_with(summary), "{shapes}: {stderr}");
    }
}

#[test]
fn serve_names_an_address_in_use() {
    let dir = tripletrail_testdir::tempdir("cli-errors-serve");
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = taken.local_addr().unwrap().to_string();
    let stderr = tripletrail(
        &dir,
        &[
            "serve",
            "--location",
            "db",
            "--dataset",
            "a",
            "--bind",
            &address,
        ],
    );
    assert!(
        stderr.contains(&format!("Error: cannot listen on {address}: address")),
        "{stderr}"
    );
}

#[test]
fn a_message_error_is_not_quoted() {
    let dir = tripletrail_testdir::tempdir("cli-errors-message");
    let stderr = tripletrail(&dir, &["validate"]);
    assert!(stderr.contains("Error: give --shapes files"), "{stderr}");
}

/// A file with a triple term nested far too deep is refused with a syntax error, rather than
/// overflowing the stack and killing the process.
#[test]
fn load_refuses_deeply_nested_triple_terms() {
    let dir = tripletrail_testdir::tempdir("cli-errors-nested");
    let depth = 20_000;
    std::fs::write(
        dir.join("deep.nt"),
        format!(
            "<urn:s> <urn:p> {}<urn:o>{} .\n",
            "<<( <urn:s> <urn:p> ".repeat(depth),
            " )>>".repeat(depth)
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(&dir)
        .args(["load", "--location", "db", "--dataset", "a", "deep.nt"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    // A clean exit code, not a signal.
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("nested triple terms"), "{stderr}");
}

/// Every way `serve` and `load` name a dataset or alias goes through the admin API's name check
/// (#1333): a name such as `$`, `~` or `a/b` stops them with a message naming where it came
/// from, rather than serving a dataset no URL reaches.
#[test]
fn a_bad_dataset_name_stops_serve_and_load() {
    let dir = tripletrail_testdir::tempdir("cli-errors-names");
    std::fs::create_dir(dir.join("snap")).unwrap();
    let serve = |args: &[&str]| {
        let mut all = vec!["serve", "--bind", "127.0.0.1:0"];
        all.extend_from_slice(args);
        tripletrail(&dir, &all)
    };
    for (args, says) in [
        (
            &["--dataset", "$"][..],
            r#"Error: --dataset: invalid dataset name "$""#,
        ),
        (
            &["--dataset", "~"],
            r#"Error: --dataset: invalid dataset name "~""#,
        ),
        (
            &["--dataset", ".hidden"],
            r#"Error: --dataset: invalid dataset name ".hidden""#,
        ),
        (
            &["--attach", "a/b=snap"],
            r#"Error: --attach: invalid dataset name "a/b""#,
        ),
        (
            &["--dataset", "ds", "--alias", "$=ds"],
            r#"Error: --alias: invalid dataset name "$""#,
        ),
        (
            &["--pack", "~=snap"],
            r#"Error: --pack: invalid dataset name "~""#,
        ),
    ] {
        let stderr = serve(args);
        assert!(stderr.contains(says), "{args:?}: {stderr}");
        assert!(stderr.contains("use up to 200 letters, digits"), "{stderr}");
    }
    // From the configuration file: the file is named.
    std::fs::write(
        dir.join("tripletrail.yaml"),
        "datasets:\n  - name: ok\n    aliases: [\"~\"]\n",
    )
    .unwrap();
    let stderr = serve(&["--config", "tripletrail.yaml"]);
    assert!(
        stderr.contains(
            r#"Error: --alias (from tripletrail.yaml or the environment): invalid dataset name "~""#
        ),
        "{stderr}"
    );
    std::fs::write(dir.join("tripletrail.yaml"), "datasets:\n  - name: \"$\"\n").unwrap();
    let stderr = serve(&["--config", "tripletrail.yaml"]);
    assert!(
        stderr.contains(r#"Error: --dataset (from tripletrail.yaml or the environment): invalid dataset name "$""#),
        "{stderr}"
    );
    // `load` would make a directory outside the location.
    std::fs::write(dir.join("x.ttl"), "").unwrap();
    let stderr = tripletrail(
        &dir,
        &["load", "--location", "db", "--dataset", "../out", "x.ttl"],
    );
    assert!(
        stderr.contains(r#"Error: --dataset: invalid dataset name "../out""#),
        "{stderr}"
    );
    assert!(!dir.join("out").exists() && !dir.join("db").exists());
}

#[test]
fn a_bad_tools_config_profile_is_named_as_written() {
    let dir = tripletrail_testdir::tempdir("cli-errors-tools-profile");
    // A bad profile, at the top level and on a dataset, and an unknown key (#1421): the value
    // as written, never Rust's form of it.
    for (file, value) in [
        (
            "profile: not an iri\n",
            "profile must be an absolute IRI, not \"not an iri\"",
        ),
        (
            "datasets:\n  - name: a\n    profile: 42\n",
            "a: profile must be an absolute IRI, not 42",
        ),
        (
            "profile: [a, b]\n",
            "profile must be an absolute IRI, not a list",
        ),
        ("colour: red\n", "unknown key \"colour\";"),
        (
            "datasets:\n  - name: a\n    color: red\n",
            "a dataset has name, tools, alone and profile, not \"color\"",
        ),
    ] {
        std::fs::write(dir.join("bad.yaml"), file).unwrap();
        let stderr = tripletrail(
            &dir,
            &[
                "serve",
                "--location",
                "db",
                "--dataset",
                "a",
                "--ui",
                "tools",
                "--tools-config",
                "bad.yaml",
            ],
        );
        assert!(
            stderr.contains(&format!("--tools-config: {value}")),
            "{stderr}"
        );
        assert!(
            !stderr.contains("String(") && !stderr.contains("Integer("),
            "{stderr}"
        );
    }
}

/// #1799: every command takes several files after one option, as `query` does, or the option
/// repeated.
#[test]
fn an_option_takes_several_files() {
    let dir = tripletrail_testdir::tempdir("cli-several-files");
    let write = |file: &str, text: &str| std::fs::write(dir.join(file), text).unwrap();
    write("a.nt", "<urn:a> <urn:p> <urn:o> .\n");
    write(
        "b.nt",
        "<urn:b> <urn:p> <urn:o> .\n<urn:p> <http://www.w3.org/2000/01/rdf-schema#domain> <urn:C> .\n",
    );
    let shape = |name: &str, path: &str| {
        format!(
            "@prefix sh: <http://www.w3.org/ns/shacl#> .\n<urn:{name}> a sh:NodeShape ; \
             sh:targetSubjectsOf <urn:p> ; sh:property [ sh:path <urn:{path}> ; sh:minCount 1 ] ; \
             sh:rule [ a sh:TripleRule ; sh:subject sh:this ; sh:predicate <urn:{name}> ; \
             sh:object <urn:y> ] .\n"
        )
    };
    write("s1.ttl", &shape("s1", "q1"));
    write("s2.ttl", &shape("s2", "q2"));
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (text(out.stdout), text(out.stderr))
    };
    let one = ["--data", "a.nt", "b.nt"];
    let each = ["--data", "a.nt", "--data", "b.nt"];
    for data in [&one[..], &each] {
        let shapes = if data.len() == 3 {
            &["--shapes", "s1.ttl", "s2.ttl"][..]
        } else {
            &["--shapes", "s1.ttl", "--shapes", "s2.ttl"]
        };
        // Two nodes, a result for each shape.
        let (report, stderr) = run(&[&["validate"], data, shapes].concat());
        assert_eq!(
            report.matches("sh:focusNode").count(),
            4,
            "{report}{stderr}"
        );
        let (inferred, stderr) = run(&[&["infer"], data, shapes].concat());
        assert_eq!(inferred.lines().count(), 4, "{inferred}{stderr}");
        let (entailed, stderr) = run(&[&["entail"], data].concat());
        assert_eq!(entailed.matches("<urn:C>").count(), 2, "{entailed}{stderr}");
        let query = ["--query", "SELECT ?s { ?s <urn:p> ?o }", "out.parquet"];
        let (_, stderr) = run(&[&["export"], data, &query].concat());
        assert!(dir.join("out.parquet").exists(), "{stderr}");
        std::fs::remove_file(dir.join("out.parquet")).unwrap();
    }
    // The output right after the data, as before; data is never taken for the output.
    let query = ["--query", "SELECT ?s { ?s <urn:p> ?o }"];
    let (_, stderr) = run(&[&["export", "--data", "a.nt", "out.parquet"], &query[..]].concat());
    assert!(dir.join("out.parquet").exists(), "{stderr}");
    let (_, stderr) = run(&[&["export"], &one[..], &query].concat());
    assert!(
        stderr.contains("name the GeoParquet file to write"),
        "{stderr}"
    );
    assert!(
        std::fs::read_to_string(dir.join("b.nt"))
            .unwrap()
            .starts_with("<urn:b>")
    );
    // A lookup is read and not validated.
    let (report, stderr) = run(&[
        "validate", "--data", "a.nt", "--lookup", "b.nt", "a.nt", "--shapes", "s1.ttl",
    ]);
    assert_eq!(
        report.matches("sh:focusNode").count(),
        1,
        "{report}{stderr}"
    );
}

/// #1714: a misspelt graph is an error, not data that conforms.
#[test]
fn validate_and_infer_name_a_graph_that_does_not_exist() {
    let dir = tripletrail_testdir::tempdir("cli-errors-graphs");
    std::fs::write(dir.join("d.nq"), "<urn:a> <urn:p> <urn:b> <urn:g> .\n").unwrap();
    std::fs::write(dir.join("empty.ttl"), "").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap()
    };
    let load = ["load", "--location", "db", "--dataset", "k", "d.nq"];
    assert!(run(&load).status.success());
    let on_disk = |command: &'static str, more: &[&'static str]| {
        let mut args = vec![command, "--location", "db", "--dataset", "k"];
        args.extend(more);
        args
    };
    for (more, message) in [
        (
            &["--shapes-graph", "urn:typo"][..],
            "--shapes-graph: the dataset has no graph <urn:typo>",
        ),
        (
            &["--shapes-graph", "urn:g", "--data-graph", "urn:typo"],
            "--data-graph: the dataset has no graph <urn:typo>",
        ),
    ] {
        for command in ["validate", "infer"] {
            let stderr = tripletrail(&dir, &on_disk(command, more));
            assert!(stderr.contains(message), "{command}: {stderr}");
        }
    }
    let lookup = ["--shapes-graph", "urn:g", "--lookup-graph", "urn:typo"];
    let stderr = tripletrail(&dir, &on_disk("validate", &lookup));
    assert!(
        stderr.contains("--lookup-graph: the dataset has no graph <urn:typo>"),
        "{stderr}"
    );
    // Graphs that are there, and empty files.
    let there = ["--shapes-graph", "urn:g", "--data-graph", "urn:g"];
    assert!(run(&on_disk("validate", &there)).status.success());
    let files = ["--data", "empty.ttl", "--shapes", "empty.ttl"];
    for more in [
        &[][..],
        &["--data-graph", "urn:d", "--shapes-graph", "urn:s"],
    ] {
        for command in ["validate", "infer"] {
            let mut args = vec![command];
            args.extend(files);
            args.extend(more);
            let out = run(&args);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{args:?}: {stderr}");
        }
    }
}

/// #2242: a call with a number of arguments the function does not take has no value, and the
/// log says so once for the query, not for every row.
#[test]
fn a_wrong_number_of_arguments_is_logged_once() {
    let dir = tripletrail_testdir::tempdir("cli-argument-count");
    std::fs::write(dir.join("a.ttl"), "<urn:s> <urn:p> 1, 2, 3 .\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
        .current_dir(&dir)
        .args(["query", "--data", "a.ttl", "--query"])
        .arg(
            "PREFIX st: <http://w3id.org/tripletrail/st#>
             SELECT ?o ?v { ?s ?p ?o BIND(st:ST_DWithin(?o, ?o) AS ?v) }",
        )
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    let line = "function st:ST_DWithin called with 2 arguments, and it takes 3";
    assert_eq!(stderr.matches(line).count(), 1, "{stderr}");
}

/// A dataset's folder that Oxigraph or pyoxigraph made (RocksDB) is told apart, and nothing is
/// written into it (#2428).
#[test]
fn a_store_of_oxigraph_is_told_apart_and_left_alone() {
    let dir = tripletrail_testdir::tempdir("cli-errors-oxigraph");
    let store = dir.join("db").join("kg");
    std::fs::create_dir_all(&store).unwrap();
    for (file, text) in [
        ("CURRENT", "MANIFEST-000005\n"),
        ("IDENTITY", "id"),
        ("LOCK", ""),
        ("MANIFEST-000005", "x"),
    ] {
        std::fs::write(store.join(file), text).unwrap();
    }
    std::fs::write(dir.join("a.nt"), "<urn:s> <urn:p> <urn:o> .\n").unwrap();
    for args in [
        &[
            "query",
            "--location",
            "db",
            "--dataset",
            "kg",
            "--query",
            "ASK {}",
        ][..],
        &["load", "--location", "db", "--dataset", "kg", "a.nt"],
        &["dump", "--location", "db", "--dataset", "kg"],
        &["store", "info", "--location", "db", "--dataset", "kg"],
        &["store", "compact", "--location", "db", "--dataset", "kg"],
        &["store", "upgrade", "--location", "db", "--dataset", "kg"],
    ] {
        let stderr = tripletrail(&dir, args);
        assert!(
            stderr.contains("is a store of Oxigraph or pyoxigraph"),
            "{args:?}: {stderr}"
        );
        assert_eq!(std::fs::read_dir(&store).unwrap().count(), 4, "{args:?}");
        assert!(!dir.join("db").join("kg.networks").exists(), "{args:?}");
    }
    // The directory of the datasets may be the store itself (#2607).
    for args in [
        &["serve", "--bind", "127.0.0.1:0", "--location", "db/kg"][..],
        &["load", "--location", "db/kg", "a.nt"],
        &["query", "--location", "db/kg", "--query", "ASK {}"],
        &["store", "info", "--location", "db/kg"],
    ] {
        let stderr = tripletrail(&dir, args);
        assert!(
            stderr.contains("kg is a store of Oxigraph or pyoxigraph"),
            "{args:?}: {stderr}"
        );
        assert_eq!(std::fs::read_dir(&store).unwrap().count(), 4, "{args:?}");
    }
    // Unless datasets were made in it before.
    let load = |location: &str| {
        let status = Command::new(env!("CARGO_BIN_EXE_tripletrail"))
            .current_dir(&*dir)
            .args(["load", "--location", location, "a.nt"])
            .status();
        assert!(status.unwrap().success(), "{location}");
    };
    load("new");
    std::fs::rename(dir.join("new").join("ds"), store.join("ds")).unwrap();
    load("db/kg");
}
