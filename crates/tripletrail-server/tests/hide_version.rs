//! `--hide-version` (enterprise #271): no answer to a caller without credentials holds the
//! server's version, and a caller with a key still gets it.

use serde_json::{Value, json};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TOKEN: &str = "s3cret";

const DATA: &str = "@prefix ex: <http://example.com/> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
ex:a a ex:Site ; geo:hasGeometry ex:g . ex:g geo:asWKT \"POINT(1 2)\"^^geo:wktLiteral .
";

fn serve(options: Options) -> String {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            ui: true,
            tools: true,
            mcp: true,
            ..options
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The status, the header lines and the text of `path`.
fn get(base: &str, path: &str, key: Option<&str>) -> (u16, String, String) {
    let agent = ureq::builder().redirects(0).build();
    let mut request = agent.get(&format!("{base}{path}"));
    if let Some(key) = key {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    read(request.call())
}

fn read(r: Result<ureq::Response, ureq::Error>) -> (u16, String, String) {
    let r = match r {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let headers: Vec<String> = r
        .headers_names()
        .iter()
        .map(|n| format!("{n}: {}", r.header(n).unwrap_or_default()))
        .collect();
    let status = r.status();
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
    let body = String::from_utf8_lossy(&body).into_owned();
    (status, headers.join("\n"), body)
}

fn initialize(base: &str, key: Option<&str>) -> (u16, String, String) {
    let mut request = ureq::post(&format!("{base}/kg/mcp")).set("Content-Type", "application/json");
    if let Some(key) = key {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "t", "version": "0"}}});
    read(request.send_string(&call.to_string()))
}

/// The root paths in the quotes of `page`: the scripts, styles and images it asks for.
fn files_of(page: &str) -> Vec<String> {
    page.split('"')
        .filter(|s| s.starts_with("/$/ui/") || s.starts_with("/~/"))
        .filter(|s| s.contains('.') && !s.contains(['{', ' ']))
        .map(str::to_owned)
        .collect()
}

/// What a caller without credentials gets nowhere: the version, and the release notes' latest.
fn tells_nothing(base: &str) {
    let releases: Value = serde_json::from_str(include_str!("../ui/whats-new.json")).unwrap();
    let latest = releases[0]["version"].as_str().unwrap();
    let mut paths: Vec<String> = [
        "/",
        "/$/ping",
        "/$/ready",
        "/$/server",
        "/$/datasets",
        "/$/metrics",
        "/$/stats",
        "/$/nothing",
        "/$/ui/",
        "/$/ui/server",
        "/$/ui/config.json",
        "/$/ui/whats-new.json",
        "/$/ui/assets/1/app.css",
        "/$/ui/nothing",
        "/~/",
        "/~/kg/map",
        "/~/nothing/map",
        "/~/config.json",
        "/~/assets/1/app.css",
        "/kg",
        "/kg/ogc",
        "/kg/ogc/api",
        "/kg/ogc/api?f=html",
        "/kg/api/v1/openapi.json",
        "/kg/api/v1",
        "/kg/tiles/style.json",
        "/kg/describe?iri=http%3A%2F%2Fexample.com%2Fa&format=html",
        "/kg/nothing",
    ]
    .map(str::to_owned)
    .to_vec();
    for page in [
        "/$/ui/",
        "/~/",
        "/kg/describe?iri=http%3A%2F%2Fexample.com%2Fa&format=html",
    ] {
        paths.extend(files_of(&get(base, page, None).2));
    }
    paths.sort();
    paths.dedup();
    assert!(paths.iter().any(|p| p.contains("/assets/")), "{paths:?}");
    for path in &paths {
        let (status, headers, body) = get(base, path, None);
        for (what, text) in [("headers", &headers), ("body", &body)] {
            for version in [VERSION, latest] {
                assert!(
                    !text.contains(version),
                    "{path} ({status}): {version} in its {what}"
                );
            }
        }
        // The files the pages ask for are there.
        if path.contains("/assets/") && !path.contains("/assets/1/") {
            assert_eq!(status, 200, "{path}");
        }
    }
    let (status, headers, body) = initialize(base, None);
    assert!(
        !(headers + &body).contains(VERSION),
        "mcp ({status}): {body}"
    );
}

/// Who gives `key` is told the version and the release notes.
fn tells(base: &str, key: &str) {
    for path in ["/$/ui/config.json", "/$/server"] {
        let (status, _, body) = get(base, path, Some(key));
        assert_eq!(status, 200, "{path}: {body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["version"], VERSION, "{path}");
    }
    let news: Value =
        serde_json::from_str(&get(base, "/$/ui/whats-new.json", Some(key)).2).unwrap();
    assert!(!news.as_array().unwrap().is_empty());
    let metrics = get(base, "/$/metrics", Some(key)).2;
    assert!(metrics.contains(&format!(
        "tripletrail_build_info{{version=\"{VERSION}\"}} 1"
    )));
    assert!(initialize(base, Some(key)).2.contains(VERSION));
}

#[test]
fn a_server_with_keys_tells_its_version_to_who_has_one() {
    let dir = tripletrail_testdir::tempdir("hide-version");
    let group = "tripletrail:admin";
    let keys = json!([{"sha256": to_hex(&sha256(TOKEN.as_bytes())),
        "agent": "https://example.org/ann", "groups": [group]}]);
    for anonymous in [false, true] {
        let guard = json!({"auth": {"apiKeys": keys, "anonymous": anonymous}});
        let file = dir.join(format!("guard-{anonymous}.json"));
        std::fs::write(&file, guard.to_string()).unwrap();
        let base = serve(Options {
            hide_version: true,
            auth_config: Some(file),
            ..Options::default()
        });
        tells_nothing(&base);
        tells(&base, TOKEN);
        let tools: Value =
            serde_json::from_str(&get(&base, "/~/config.json", Some(TOKEN)).2).unwrap();
        assert_eq!(tools["version"], VERSION);
        // A key that is not accepted is no credential.
        let wrong = get(&base, "/$/ui/config.json", Some("wrong")).2;
        assert!(!wrong.contains(VERSION), "{wrong}");
    }
}

#[test]
fn a_server_with_an_admin_token_tells_its_version_to_who_has_it() {
    let base = serve(Options {
        hide_version: true,
        admin_token: Some(TOKEN.to_owned()),
        ..Options::default()
    });
    tells_nothing(&base);
    tells(&base, TOKEN);
}

#[test]
fn without_a_way_to_sign_in_it_is_hidden_from_everyone() {
    let base = serve(Options {
        hide_version: true,
        ..Options::default()
    });
    tells_nothing(&base);
}

#[test]
fn without_the_option_nothing_is_left_out() {
    let base = serve(Options::default());
    for path in [
        "/$/ui/",
        "/$/ui/config.json",
        "/~/config.json",
        "/$/server",
        "/kg/ogc/api",
    ] {
        assert!(get(&base, path, None).2.contains(VERSION), "{path}");
    }
    assert!(get(&base, "/$/ping", None).1.contains(VERSION));
}
