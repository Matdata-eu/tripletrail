//! The edition and, in the enterprise build, the licence endpoint (#734).
//! `cargo test -p tripletrail-server --features enterprise --test license` runs the enterprise
//! half.

use serde_json::Value;
use tripletrail::Engine;
use tripletrail_server::{Options, Server};

fn start(options: Options) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("ds".to_owned(), Engine::new().unwrap())],
        options,
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

fn get(url: &str) -> (u16, Value) {
    match ureq::get(url).call() {
        Ok(r) => (
            r.status(),
            serde_json::from_str(&r.into_string().unwrap()).unwrap_or(Value::Null),
        ),
        Err(ureq::Error::Status(code, _)) => (code, Value::Null),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn server_names_its_edition() {
    let base = start(Options::default());
    let (status, json) = get(&format!("{base}/$/server"));
    assert_eq!(status, 200);
    assert_eq!(json["edition"], tripletrail_server::EDITION);
    #[cfg(not(feature = "enterprise"))]
    {
        assert_eq!(json["edition"], "open");
        // The open build has no licence endpoint.
        assert_eq!(get(&format!("{base}/$/license")).0, 404);
    }
}

#[cfg(feature = "enterprise")]
#[test]
fn license_endpoint() {
    use tripletrail_enterprise::license::{Date, License, LicenseError};
    let base = start(Options::default());
    let (status, json) = get(&format!("{base}/$/license"));
    assert_eq!(status, 200);
    assert_eq!(json["status"], "missing");
    assert_eq!(json["active"], false);

    let license = License {
        id: "2026-001".into(),
        kid: "test".into(),
        customer: "Example Rail AS".into(),
        issued: Date::today(),
        expires: Date::today().plus_days(10),
        features: ["sso".to_owned()].into(),
        max_nodes: None,
        max_cores: None,
        note: None,
    };
    let base = start(Options {
        license: Ok(license.clone()),
        ..Options::default()
    });
    let (_, json) = get(&format!("{base}/$/license"));
    assert_eq!(json["status"], "expiring");
    assert_eq!(json["daysLeft"], 10);
    assert_eq!(json["license"]["customer"], "Example Rail AS");

    let base = start(Options {
        license: Err(LicenseError::BadSignature),
        ..Options::default()
    });
    let (_, json) = get(&format!("{base}/$/license"));
    assert_eq!(json["status"], "invalid");
    assert!(json["reason"].as_str().unwrap().contains("signature"));
}

/// A licence standing `days` from its end, covering `features`.
#[cfg(feature = "enterprise")]
fn licence(days: i64, features: &[&str]) -> tripletrail_enterprise::license::License {
    use tripletrail_enterprise::license::{Date, License};
    License {
        id: "2026-228".into(),
        kid: "test".into(),
        customer: "Example Rail AS".into(),
        issued: Date::today().plus_days(-400),
        expires: Date::today().plus_days(days),
        features: features.iter().map(|f| (*f).to_owned()).collect(),
        max_nodes: None,
        max_cores: None,
        note: None,
    }
}

/// The `start` lines of the audit log at `path`.
#[cfg(feature = "enterprise")]
fn starts(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|v| v["event"] == "start")
        .collect()
}

/// Enterprise #228: a new audit log starts only with a licence that covers audit; a log that
/// was running goes on without one, and `/$/license` says so.
#[cfg(feature = "enterprise")]
#[test]
fn a_new_audit_log_needs_a_licence_and_a_running_one_goes_on() {
    use tripletrail_enterprise::license::LicenseError;
    let dir = tripletrail_testdir::tempdir("audit-licence");
    let log = dir.join("audit.jsonl");
    let bind = |license| {
        Server::bind(
            "127.0.0.1:0",
            vec![("ds".to_owned(), Engine::new().unwrap())],
            Options {
                audit_log: Some(log.clone()),
                license,
                ..Options::default()
            },
        )
    };
    // No licence, a lapsed one, or one without audit: refused, and no file is made.
    for license in [
        Err(LicenseError::Missing),
        Ok(licence(-400, &["audit"])),
        Ok(licence(300, &["sso"])),
    ] {
        let e = bind(license)
            .err()
            .expect("a new audit log without a licence")
            .to_string();
        assert!(e.contains("starting a new audit log needs"), "{e}");
        assert!(!log.exists());
    }
    // A file that holds only a line cut off is new too.
    std::fs::write(&log, r#"{"seq":1,"#).unwrap();
    assert!(bind(Err(LicenseError::Missing)).is_err());
    std::fs::remove_file(&log).unwrap();

    // With a licence that covers audit it starts; the start line names the licence.
    let server = bind(Ok(licence(300, &["audit"]))).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let (_, json) = get(&format!("{base}/$/license"));
    assert_eq!(json["auditLog"]["running"], true);
    assert_eq!(json["auditLog"]["licensed"], true);
    assert!(json["auditLog"].get("message").is_none());
    let first = &starts(&log)[0]["licence"];
    assert_eq!(first["id"], "2026-228");
    assert_eq!(first["standing"], "valid");

    // Restarted after the licence lapsed, then with none: it goes on, and says so.
    let server = bind(Ok(licence(-400, &["audit"]))).unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let (_, json) = get(&format!("{base}/$/license"));
    assert_eq!(json["auditLog"]["licensed"], false);
    assert!(
        json["auditLog"]["message"]
            .as_str()
            .unwrap()
            .contains("keeps running"),
        "{json}"
    );
    let server = bind(Err(LicenseError::Missing)).unwrap();
    drop(server);
    let starts = starts(&log);
    assert_eq!(starts[1]["licence"]["standing"], "lapsed");
    assert_eq!(starts[2]["licence"], Value::Null);

    // Without an audit log, `/$/license` has no auditLog.
    let (_, json) = get(&format!("{}/$/license", start(Options::default())));
    assert!(json.get("auditLog").is_none());
}
