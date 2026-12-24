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
