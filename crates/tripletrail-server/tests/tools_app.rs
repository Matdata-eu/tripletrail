//! The tools app at `/~/` and `--ui` (#1334): which UIs each choice serves, where `/` goes, the
//! tools' pages, and that a dataset the caller may not read answers as one that does not exist.

use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::{Options, Server};

const DATA: &str = r#"
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix geo: <http://www.opengis.net/ont/geosparql#> .
<https://data.example.org/op/X> a <http://example.com/Station> ; rdfs:label "Halle" ;
    geo:hasGeometry [ geo:asWKT "POINT(4.24 50.73)"^^geo:wktLiteral ] .
"#;

const TOOLS: [&str; 5] = ["search", "map", "explore", "describe", "query"];

fn engine() -> Engine {
    let engine = Engine::new_tripletrail();
    engine.load(RdfFormat::Turtle, DATA.as_bytes()).unwrap();
    engine
}

fn start(ui: bool, tools: bool, options: Options) -> String {
    let server = Server::bind(
        "127.0.0.1:0",
        vec![("kg".to_owned(), engine()), ("rinf".to_owned(), engine())],
        Options {
            threads: 2,
            ui,
            tools,
            ..options
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    base
}

/// The status, `Location` and body of a request, without following redirects.
fn ask(request: ureq::Request) -> (u16, Option<String>, String) {
    let r = match request.call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let location = r.header("Location").map(str::to_owned);
    (r.status(), location, r.into_string().unwrap_or_default())
}

fn get(base: &str, path: &str) -> (u16, Option<String>, String) {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    ask(agent
        .get(&format!("{base}{path}"))
        .set("Accept", "text/html"))
}

#[test]
fn admin_and_tools_serve_both_with_the_tools_at_the_tilde() {
    let base = start(true, true, Options::default());
    // `/` stays the admin UI's while it is served.
    assert_eq!(get(&base, "/").1.as_deref(), Some("/$/ui/"));
    assert_eq!(get(&base, "/$/ui/").0, 200);
    let (status, _, page) = get(&base, "/~/");
    assert_eq!(status, 200);
    assert!(page.contains("tools/shell.js"), "{page}");
    // The admin UI is linked from the tools app.
    assert!(page.contains(r#"data-admin="/$/ui/""#), "{page}");
    // Relative links need the slash; a dataset alone opens its search.
    assert_eq!(get(&base, "/~").1.as_deref(), Some("/~/"));
    assert_eq!(get(&base, "/~/kg").1.as_deref(), Some("/~/kg/search"));
    for tool in TOOLS {
        let (status, _, page) = get(&base, &format!("/~/kg/{tool}"));
        assert_eq!(status, 200, "{tool}");
        assert!(page.contains("tools/shell.js"), "{tool}");
        assert!(!page.contains("data-missing"), "{tool}");
    }
    // A query string is the tool's own.
    assert_eq!(
        get(
            &base,
            "/~/kg/explore?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX"
        )
        .0,
        200
    );
    // An unknown tool, an unknown dataset, a path deeper than a tool: the not-found page.
    for path in ["/~/kg/records", "/~/nope/map", "/~/nope", "/~/kg/map/x"] {
        let (status, _, page) = get(&base, path);
        assert_eq!(status, 404, "{path}");
        assert!(page.contains("data-missing"), "{path}");
        assert!(page.contains("Not found, or not for you"), "{path}");
    }
    // The app only reads.
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    assert_eq!(ask(agent.post(&format!("{base}/~/kg/search"))).0, 405);
}

#[test]
fn tools_only_sends_the_root_to_the_tools_and_hides_the_admin_ui() {
    let base = start(false, true, Options::default());
    assert_eq!(get(&base, "/").1.as_deref(), Some("/~/"));
    // A browser opening a dataset's endpoint goes there too.
    assert_eq!(get(&base, "/kg/sparql").1.as_deref(), Some("/~/"));
    // The admin pages and their scripts answer 404.
    for path in [
        "/$/ui/",
        "/$/ui/datasets",
        "/$/ui/app.js",
        "/$/ui/admin/modules.js",
    ] {
        assert_eq!(get(&base, path).0, 404, "{path}");
    }
    // What the tools app and the describe pages load stays.
    for path in [
        "/$/ui/tools/shell.js",
        "/$/ui/tools/map.js",
        "/$/ui/core/kit.js",
        "/$/ui/app.css",
        "/$/ui/base.js",
        "/$/ui/describe.js",
        "/$/ui/vendor/matgui/yasgui.min.css",
    ] {
        assert_eq!(get(&base, path).0, 200, "{path}");
    }
    let (status, _, page) = get(&base, "/~/kg/map");
    assert_eq!(status, 200);
    // No admin UI to link to.
    assert!(page.contains(r#"data-admin="""#), "{page}");
    // The describe pages link their Map and Explore buttons to the tools app, in the window.
    let (_, _, describe) = get(
        &base,
        "/kg/describe?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX",
    );
    assert!(
        describe.contains(
            r#"href="/~/kg/explore?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX" target="_top""#
        ),
        "{describe}"
    );
    assert!(!describe.contains("/$/ui/explore/"), "{describe}");
}

#[test]
fn the_admin_ui_alone_leaves_the_tilde_to_the_datasets() {
    let base = start(true, false, Options::default());
    assert_eq!(get(&base, "/").1.as_deref(), Some("/$/ui/"));
    assert_eq!(get(&base, "/$/ui/").0, 200);
    let (status, _, page) = get(&base, "/~/");
    assert_eq!(status, 404);
    assert!(!page.contains("tools/shell.js"));
    // The describe pages link to the admin UI's pages.
    let (_, _, describe) = get(
        &base,
        "/kg/describe?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX",
    );
    assert!(describe.contains("/$/ui/explore/kg?iri="), "{describe}");
}

#[test]
fn no_ui_serves_neither() {
    let base = start(false, false, Options::default());
    assert_ne!(get(&base, "/").0, 302);
    assert_eq!(get(&base, "/$/ui/").0, 404);
    assert_eq!(get(&base, "/$/ui/tools/shell.js").0, 404);
    assert_eq!(get(&base, "/~/").0, 404);
    assert_eq!(get(&base, "/~/kg/map").0, 404);
    // The brand stays public for the other pages (#262).
    assert_eq!(get(&base, "/$/ui/config.json").0, 200);
}

#[test]
fn a_dataset_the_caller_may_not_read_answers_as_one_that_does_not_exist() {
    let hash = |key: &str| to_hex(&sha256(key.as_bytes()));
    let dir = tripletrail_testdir::tempdir("tools-app-auth");
    let path = dir.into_path_of("guard.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"upstream": "http://ignored", "auth": {{
                "apiKeys": [
                    {{"sha256": "{}", "agent": "https://example.org/people/reader"}},
                    {{"sha256": "{}", "agent": "https://example.org/people/rinf", "datasets": ["rinf"]}}
                ],
                "anonymous": false
            }}}}"#,
            hash("reader-key"),
            hash("rinf-key"),
        ),
    )
    .unwrap();
    let base = start(
        false,
        true,
        Options {
            auth_config: Some(path.to_path_buf()),
            ..Options::default()
        },
    );
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let with = |key: &str, path: &str| {
        ask(agent
            .get(&format!("{base}{path}"))
            .set("Accept", "text/html")
            .set("Authorization", &format!("Bearer {key}")))
    };
    assert_eq!(with("reader-key", "/~/kg/map").0, 200);
    assert_eq!(with("rinf-key", "/~/rinf/map").0, 200);
    let hidden = with("rinf-key", "/~/kg/map");
    let unknown = with("rinf-key", "/~/nope/map");
    assert_eq!(hidden.0, 404);
    assert_eq!(hidden, unknown, "the two answers tell the datasets apart");
    // So does a dataset alone, which otherwise opens its search.
    assert_eq!(with("rinf-key", "/~/kg"), with("rinf-key", "/~/nope"));
    assert_eq!(
        with("reader-key", "/~/kg").1.as_deref(),
        Some("/~/kg/search")
    );
}

#[test]
fn without_credentials_the_tools_app_loads_and_asks_for_a_key() {
    // #44: a browser opening the tools app on a server that reads nothing anonymously gets the
    // app (and the files it loads), which asks for a key; every dataset's page is the same, so
    // it tells nothing of them. The data and the admin UI still need credentials.
    let hash = |key: &str| to_hex(&sha256(key.as_bytes()));
    let dir = tripletrail_testdir::tempdir("tools-app-sign-in");
    let path = dir.into_path_of("guard.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"auth": {{"apiKeys": [{{"sha256": "{}", "agent": "https://example.org/people/reader"}}], "anonymous": false}}}}"#,
            hash("reader-key"),
        ),
    )
    .unwrap();
    let base = start(
        true,
        true,
        Options {
            auth_config: Some(path.to_path_buf()),
            ..Options::default()
        },
    );
    let page = get(&base, "/~/");
    assert_eq!(page.0, 200, "{}", page.2);
    assert!(page.2.contains("tools-sign-in"), "{}", page.2);
    let kg = get(&base, "/~/kg/map");
    assert_eq!(kg.0, 200);
    assert_eq!(
        kg,
        get(&base, "/~/nope/map"),
        "the pages tell the datasets apart"
    );
    assert_eq!(get(&base, "/~/kg"), get(&base, "/~/nope"));
    assert_eq!(get(&base, "/~/kg/nope").0, 404);
    for file in [
        "/$/ui/tools/shell.js",
        "/$/ui/tools/sign-in.js",
        "/$/ui/core/kit.js",
        "/$/ui/app.css",
        "/$/ui/base.js",
    ] {
        assert_eq!(get(&base, file).0, 200, "{file}");
    }
    // What holds data, or belongs to the admin UI, does not open.
    for refused in [
        "/$/datasets",
        "/kg/sparql?query=ASK%7B%7D",
        "/$/ui/",
        "/$/ui/datasets",
    ] {
        assert_eq!(get(&base, refused).0, 401, "{refused}");
    }
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let post = ask(agent.post(&format!("{base}/~/")).set("Accept", "text/html"));
    assert_eq!(post.0, 401, "only pages are read without credentials");
}
