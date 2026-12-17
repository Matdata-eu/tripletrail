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
