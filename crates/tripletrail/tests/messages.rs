//! The library's messages go to the application's handler, or to standard error without one
//! (#2238). One handler per process, so each case runs in a process of its own.

use std::process::Command;
use std::sync::{Arc, Mutex};
use tripletrail::Engine;
use tripletrail::messages::{HandlerAlreadySet, Level, set_handler};
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::oxigraph::sparql::QueryResults;

/// Asks for a function that nothing knows, and loads RDF/XML with a `parseType` that is none:
/// a message of the engine and one of a parser.
fn cause_messages() {
    let engine = Engine::new_tripletrail();
    let query = "SELECT (<http://example.com/nope>(1) AS ?x) {}";
    let QueryResults::Solutions(rows) = engine.query(query).unwrap() else {
        panic!("no solutions");
    };
    assert_eq!(rows.count(), 1);
    let xml = "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" \
               xmlns:e=\"http://example.com/\"><rdf:Description rdf:about=\"http://example.com/a\">\
               <e:p rdf:parseType=\"Odd\">x</e:p></rdf:Description></rdf:RDF>";
    engine.load(RdfFormat::RdfXml, xml.as_bytes()).unwrap();
}

/// What the case `name` below, run alone in a new process, writes to standard error.
fn stderr_of(name: &str) -> String {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{name}: {text}");
    text
}

#[test]
fn without_a_handler_the_messages_go_to_standard_error() {
    let text = stderr_of("case_no_handler");
    assert!(text.contains("tripletrail: "), "{text}");
    assert!(text.contains("example.com/nope"), "{text}");
    assert!(text.contains("rdf:parseType=\"Odd\""), "{text}");
}

#[test]
fn a_handler_gets_the_messages_and_standard_error_none() {
    let text = stderr_of("case_handler");
    assert!(!text.contains("nope") && !text.contains("Odd"), "{text}");
}

#[test]
fn a_panic_in_the_handler_ends_nothing_and_loses_no_message() {
    let text = stderr_of("case_handler_panics");
    assert!(text.contains("example.com/nope"), "{text}");
    assert!(text.contains("rdf:parseType=\"Odd\""), "{text}");
}

#[test]
#[ignore = "run by without_a_handler_the_messages_go_to_standard_error"]
fn case_no_handler() {
    cause_messages();
}

#[test]
#[ignore = "run by a_handler_gets_the_messages_and_standard_error_none"]
fn case_handler() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    set_handler(move |level, message| log.lock().unwrap().push((level, message.to_owned())))
        .unwrap();
    // The first one stays.
    assert_eq!(set_handler(|_, _| {}), Err(HandlerAlreadySet));
    cause_messages();
    let seen = seen.lock().unwrap();
    for part in ["example.com/nope", "rdf:parseType=\"Odd\""] {
        assert!(
            seen.iter()
                .any(|(level, m)| *level == Level::Warning && m.contains(part)),
            "{part}: {seen:?}"
        );
    }
}

#[test]
#[ignore = "run by a_panic_in_the_handler_ends_nothing_and_loses_no_message"]
fn case_handler_panics() {
    set_handler(|_, _| panic!("a handler that fails")).unwrap();
    cause_messages();
}
