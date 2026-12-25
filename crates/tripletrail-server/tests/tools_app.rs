//! The tools app at `/~/` and `--ui` (#1334): which UIs each choice serves, where `/` goes, the
//! tools' pages, and that a dataset the caller may not read answers as one that does not exist;
//! its own versioned files, public config and headers (#1335).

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

const TOOLS: [&str; 7] = [
    "search", "map", "explore", "describe", "query", "api", "graphql",
];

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
    let assets = assets(&base);
    assert_eq!(get(&base, "/").1.as_deref(), Some("/~/"));
    // A browser opening a dataset's endpoint goes there too.
    assert_eq!(get(&base, "/kg/sparql").1.as_deref(), Some("/~/"));
    // The GraphQL endpoint opens the tools app's GraphQL page (#1493).
    assert_eq!(
        get(&base, "/kg/graphql").1.as_deref(),
        Some("/~/kg/graphql")
    );
    // Nothing of the admin UI answers: the tools app has its own files (#1335).
    for path in [
        "/$/ui/",
        "/$/ui/datasets",
        "/$/ui/app.js",
        "/$/ui/admin/modules.js",
        "/$/ui/tools/shell.js",
        "/$/ui/describe.js",
    ] {
        assert_eq!(get(&base, path).0, 404, "{path}");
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
    // Its scripts and the brand's files come from the tools app too (#1335).
    assert!(
        describe.contains(&format!(r#"src="{assets}describe.js""#)),
        "{describe}"
    );
    assert!(!describe.contains("/$/"), "{describe}");
}

/// Where the server keeps the tools app's files, from its public config:
/// `/~/assets/{version}-{digest}/`.
fn assets(base: &str) -> String {
    let config: serde_json::Value = serde_json::from_str(&get(base, "/~/config.json").2).unwrap();
    let assets = config["assets"].as_str().unwrap().to_owned();
    let prefix = concat!("/~/assets/", env!("CARGO_PKG_VERSION"), "-");
    assert!(
        assets.starts_with(prefix) && assets.ends_with('/'),
        "{assets}"
    );
    assets
}

/// The status, headers and body of a GET, without following redirects.
fn head(base: &str, path: &str, extra: &[(&str, &str)]) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    let mut request = agent.get(&format!("{base}{path}"));
    for (k, v) in extra {
        request = request.set(k, v);
    }
    let r = match request.call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let headers = r
        .headers_names()
        .into_iter()
        .map(|n| {
            (
                n.to_ascii_lowercase(),
                r.header(&n).unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let status = r.status();
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
    (status, headers, body)
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

#[test]
fn the_tools_files_are_versioned_and_kept_a_year() {
    let base = start(false, true, Options::default());
    let assets = assets(&base);
    for (path, kind) in [
        ("tools/shell.js", "text/javascript"),
        ("tools/theme.js", "text/javascript"),
        ("tools/map.js", "text/javascript"),
        ("core/kit.js", "text/javascript"),
        ("app.css", "text/css"),
        ("icon.svg", "image/svg+xml"),
        ("describe.js", "text/javascript"),
        ("describe-map.js", "text/javascript"),
        ("vendor/maplibre/maplibre-gl.mjs", "text/javascript"),
        ("vendor/matgui/yasgui.min.js", "text/javascript"),
    ] {
        let (status, headers, _) = head(&base, &format!("{assets}{path}"), &[]);
        assert_eq!(status, 200, "{path}");
        assert_eq!(
            header(&headers, "cache-control"),
            Some("public, max-age=31536000, immutable"),
            "{path}"
        );
        assert!(
            header(&headers, "content-type").unwrap().starts_with(kind),
            "{path}"
        );
        assert_eq!(header(&headers, "x-content-type-options"), Some("nosniff"));
    }
    // Another version's files are not this binary's; the admin UI's are not the app's.
    assert_eq!(head(&base, "/~/assets/0.0.1/tools/shell.js", &[]).0, 404);
    assert_eq!(
        head(&base, &format!("{assets}admin/modules.js"), &[]).0,
        404
    );
    assert_eq!(head(&base, &format!("{assets}tools/nope.js"), &[]).0, 404);
    // base.js holds the base path, which a restart may change: asked again each time.
    let (status, headers, _) = head(&base, "/~/base.js", &[]);
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "cache-control"), Some("no-cache"));
}

#[test]
fn every_page_of_the_app_sends_its_policy_and_an_etag() {
    let base = start(
        false,
        true,
        Options {
            map_tiles: Some("https://{s}.tile.example.org/{z}/{x}/{y}.png".to_owned()),
            ..Options::default()
        },
    );
    for path in ["/~/", "/~/kg/map", "/~/nope/map"] {
        let (status, headers, body) = head(&base, path, &[]);
        let csp = header(&headers, "content-security-policy").unwrap();
        assert!(
            csp.starts_with("default-src 'self'; script-src 'self';"),
            "{csp}"
        );
        assert!(
            csp.contains("connect-src 'self' https://*.tile.example.org"),
            "{csp}"
        );
        assert!(csp.contains("frame-ancestors 'self'"), "{csp}");
        assert_eq!(header(&headers, "x-content-type-options"), Some("nosniff"));
        assert_eq!(header(&headers, "referrer-policy"), Some("same-origin"));
        assert_eq!(header(&headers, "cache-control"), Some("no-cache"));
        // No inline script runs under that policy: the page has none, and it names nothing
        // under /$/.
        let page = String::from_utf8(body).unwrap();
        assert!(!page.contains("<script>"), "{path}");
        assert!(!page.contains("/$/"), "{path}: {page}");
        // Asked again with its ETag: 304, without the page.
        let etag = header(&headers, "etag").unwrap().to_owned();
        let (again, _, body) = head(&base, path, &[("If-None-Match", &etag)]);
        assert_eq!(again, 304, "{path}");
        assert!(body.is_empty());
        assert_ne!(status, 304);
    }
    // The 404 page has an ETag of its own.
    assert_ne!(
        header(&head(&base, "/~/", &[]).1, "etag"),
        header(&head(&base, "/~/nope/map", &[]).1, "etag")
    );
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
    let assets = assets(&base);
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

    // The public config lists what the caller may read (#1335).
    let names = |key: Option<&str>| {
        let mut request = agent.get(&format!("{base}/~/config.json"));
        if let Some(key) = key {
            request = request.set("Authorization", &format!("Bearer {key}"));
        }
        let config: serde_json::Value =
            serde_json::from_str(&request.call().unwrap().into_string().unwrap()).unwrap();
        config["datasets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(Some("reader-key")), ["kg", "rinf"]);
    assert_eq!(names(Some("rinf-key")), ["rinf"]);
    // Without credentials, or with a key that is not accepted, the shell, the files and the
    // config answer (they hold no data), as to a caller who may read nothing: never a 401.
    assert_eq!(names(None), Vec::<String>::new());
    assert_eq!(names(Some("wrong-key")), Vec::<String>::new());
    let plain = |path: &str| {
        ask(agent
            .get(&format!("{base}{path}"))
            .set("Accept", "text/html"))
    };
    assert_eq!(plain("/~/").0, 200);
    assert_eq!(plain(&format!("{assets}tools/shell.js")).0, 200);
    assert_eq!(plain("/~/base.js").0, 200);
    assert_eq!(plain("/~/kg/map"), with("rinf-key", "/~/nope/map"));
    // The data itself still asks for credentials.
    assert_eq!(plain("/kg/query?query=ASK%7B%7D").0, 401);
}

/// Behind a proxy under a path (`--base-path`, #588), the app's links and files carry the path,
/// and its page loads its own `base.js` rather than the admin UI's.
#[test]
fn under_a_base_path_the_app_loads_its_own_base_script() {
    let base = start(
        false,
        true,
        Options {
            base_path: "/tt".to_owned(),
            ..Options::default()
        },
    );
    let assets = assets(&base);
    let (status, _, page) = get(&base, "/~/kg/map");
    assert_eq!(status, 200);
    assert!(
        page.contains(r#"<script src="/tt/~/base.js"></script>"#),
        "{page}"
    );
    assert!(
        page.contains(&format!(r#"src="/tt{assets}tools/shell.js""#)),
        "{page}"
    );
    assert!(!page.contains("/$/"), "{page}");
    let (_, _, script) = get(&base, "/~/base.js");
    assert!(script.contains(r#"const BASE = "/tt";"#), "{script}");
}

#[test]
fn the_config_says_whether_a_key_was_accepted() {
    // #44: `/~/config.json` answers without credentials and with a wrong key alike (an empty
    // list, never a 401), so the app's key check reads `signedIn`.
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
    let config = |key: Option<&str>| {
        let mut r = ureq::get(&format!("{base}/~/config.json"));
        if let Some(k) = key {
            r = r.set("Authorization", &format!("Bearer {k}"));
        }
        let (status, _, body) = ask(r);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    assert_eq!(config(None)["signedIn"], false);
    assert_eq!(config(Some("not-a-key"))["signedIn"], false);
    let signed = config(Some("reader-key"));
    assert_eq!(signed["signedIn"], true);
    assert_eq!(signed["datasets"].as_array().unwrap().len(), 2);
    // The shell itself loads without credentials, and asks for a key there.
    assert!(get(&base, "/~/").2.contains("tools-sign-in"));
    // Too many unknown keys: the config says 429, so the dialog can say "wait", not "wrong
    // key", while the pages still load.
    for _ in 0..12 {
        let _ =
            ask(ureq::get(&format!("{base}/~/config.json")).set("Authorization", "Bearer guess"));
    }
    let throttled =
        ask(ureq::get(&format!("{base}/~/config.json")).set("Authorization", "Bearer guess"));
    assert_eq!(throttled.0, 429, "{}", throttled.2);
    // A good key still signs in.
    assert_eq!(config(Some("reader-key"))["signedIn"], true);
    let page = ask(ureq::get(&format!("{base}/~/"))
        .set("Accept", "text/html")
        .set("Authorization", "Bearer reader-key"));
    assert_eq!(page.0, 200);
}

/// `--tools-config` (#45): the app's title, logo, footer and links, the datasets it lists with
/// their tools, the one it opens on and its base maps, in its pages and its config.
#[test]
fn the_tools_configuration_names_the_app_its_datasets_tools_and_base_maps() {
    let file = r##"
title: Rail <network>
logo: https://brand.example/logo.svg
accent: "#0b5394"
footer: © Example Rail & partners
links:
  - {label: Privacy, url: https://example.org/privacy}
datasets:
  - name: rinf
    tools: [map, search]
default: rinf
basemaps:
  - title: Grey
    tiles: https://tiles.example/{z}/{x}/{y}.png
    attribution: <b>Tiles</b> by Example
"##;
    let branding = tripletrail_server::branding::Branding::default();
    let base = start(
        false,
        true,
        Options {
            tools_config: tripletrail_server::tools_config::ToolsConfig::parse(file, &branding)
                .unwrap(),
            ..Options::default()
        },
    );
    let config: serde_json::Value = serde_json::from_str(&get(&base, "/~/config.json").2).unwrap();
    assert_eq!(config["api"], 1);
    assert_eq!(config["site"]["title"], "Rail <network>");
    assert_eq!(config["site"]["footer"], "© Example Rail & partners");
    assert_eq!(
        config["site"]["links"],
        serde_json::json!([{"label": "Privacy", "url": "https://example.org/privacy"}])
    );
    // Only the datasets listed, with their tools; kg is left out of the app.
    assert_eq!(
        config["datasets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["name"].as_str().unwrap(), d["tools"].clone()))
            .collect::<Vec<_>>(),
        [("rinf", serde_json::json!(["search", "map"]))]
    );
    assert_eq!(config["default"], "rinf");
    assert_eq!(config["basemaps"][0]["key"], "map");
    assert_eq!(
        config["basemaps"][0]["attribution"],
        "<b>Tiles</b> by Example"
    );
    // The pages: a tool that is off, or a dataset left out, answers as one that is not there.
    assert_eq!(get(&base, "/~/rinf/map").0, 200);
    assert_eq!(get(&base, "/~/rinf/query").0, 404);
    assert_eq!(get(&base, "/~/rinf/query"), get(&base, "/~/kg/map"));
    assert_eq!(get(&base, "/~/rinf").1.as_deref(), Some("/~/rinf/search"));
    // The title and footer are text in the page, never HTML.
    let (_, headers, page) = head(&base, "/~/", &[]);
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("Rail &lt;network&gt;"), "{page}");
    assert!(!page.contains("Rail <network>"), "{page}");
    assert!(page.contains("© Example Rail &amp; partners"), "{page}");
    assert!(
        page.contains(r#"href="https://example.org/privacy""#),
        "{page}"
    );
    // The page, the same for every caller, names no dataset: the config gives the default
    // to a caller who may read it.
    assert!(!page.contains("rinf"), "{page}");
    let csp = header(&headers, "content-security-policy").unwrap();
    assert!(csp.contains("https://tiles.example"), "{csp}");
    assert!(csp.contains("https://brand.example"), "{csp}");
    // The logo is the app's.
    assert_eq!(
        get(&base, "/~/brand/logo").1.as_deref(),
        Some("https://brand.example/logo.svg")
    );
}

/// The app's page is the same for every caller, so it names no dataset: the default dataset
/// and the per-dataset map views come from `/~/config.json`, of the datasets the caller may
/// read (#45).
#[test]
fn the_page_names_no_dataset_the_config_gives_the_readable_default() {
    let hash = |key: &str| to_hex(&sha256(key.as_bytes()));
    let dir = tripletrail_testdir::tempdir("tools-app-default");
    let path = dir.into_path_of("guard.json");
    std::fs::write(
        &path,
        format!(
            r#"{{"auth": {{"apiKeys": [{{"sha256": "{}", "agent": "https://example.org/people/reader"}}], "anonymous": false}}}}"#,
            hash("reader-key"),
        ),
    )
    .unwrap();
    let branding = tripletrail_server::branding::Branding::default()
        .with_defaults(Some("rinf"), None, None, &["rinf=7/50.8/4.4"])
        .unwrap();
    let base = start(
        false,
        true,
        Options {
            auth_config: Some(path.to_path_buf()),
            branding,
            ..Options::default()
        },
    );
    let (status, _, page) = get(&base, "/~/");
    assert_eq!(status, 200);
    assert!(!page.contains("rinf"), "{page}");
    let config: serde_json::Value = serde_json::from_str(
        &ureq::get(&format!("{base}/~/config.json"))
            .set("Authorization", "Bearer reader-key")
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(config["default"], "rinf");
    assert_eq!(
        config["mapViews"],
        serde_json::json!({"rinf": "7/50.8/4.4"})
    );
    // Without credentials the config names nothing either.
    let anonymous: serde_json::Value =
        serde_json::from_str(&get(&base, "/~/config.json").2).unwrap();
    assert_eq!(anonymous["default"], serde_json::Value::Null);
    assert_eq!(anonymous["mapViews"], serde_json::json!({}));
}

/// A resource's IRI under `--base-iri`, asked for by a browser, as if through a proxy for
/// `https://data.example.org`.
fn resource(base: &str, path: &str, accept: &str) -> (u16, Vec<(String, String)>, String) {
    let (status, headers, body) = head(
        base,
        path,
        &[
            ("Accept", accept),
            ("X-Forwarded-Host", "data.example.org"),
            ("X-Forwarded-Proto", "https"),
        ],
    );
    (status, headers, String::from_utf8(body).unwrap())
}

fn linked(tools: bool, see_other: bool) -> String {
    start(
        false,
        tools,
        Options {
            base_iris: vec![("https://data.example.org/".to_owned(), "kg".to_owned())],
            see_other,
            ..Options::default()
        },
    )
}

#[test]
fn a_resource_opened_in_a_browser_shows_the_tools_describe_page_in_place() {
    let base = linked(true, false);
    let (status, headers, page) = resource(&base, "/op/X", "text/html");
    assert_eq!(status, 200);
    assert!(page.contains("tools/shell.js"), "{page}");
    assert!(
        page.contains(
            r#"data-describe-dataset="kg" data-describe-iri="https://data.example.org/op/X""#
        ),
        "{page}"
    );
    assert!(header(&headers, "location").is_none());
    assert_eq!(header(&headers, "vary"), Some("Accept"));
    // The other formats are still linked, and the page has the app's policy.
    assert!(header(&headers, "link").is_some_and(|l| l.contains("text/turtle")));
    assert!(
        header(&headers, "content-security-policy")
            .is_some_and(|c| c.contains("frame-ancestors 'self'"))
    );
    // Data stays data.
    let (status, _, turtle) = resource(&base, "/op/X", "text/turtle");
    assert_eq!(status, 200);
    assert!(turtle.contains("Halle"), "{turtle}");
    // The bare page stays for `?format=html` and the `.html` document.
    for path in ["/op/X?format=html", "/op/X.html"] {
        let (status, headers, page) = resource(&base, path, "text/html");
        assert_eq!(status, 200, "{path}");
        assert!(
            header(&headers, "content-security-policy")
                .is_some_and(|c| c.contains("frame-ancestors 'self'")),
            "{path}"
        );
        assert!(page.contains("Halle"), "{path}");
        assert!(!page.contains("tools/shell.js"), "{path}");
    }
    // A resource that is not there keeps its 404.
    let (status, _, page) = resource(&base, "/op/nothing", "text/html");
    assert_eq!(status, 404);
    assert!(!page.contains("data-describe-iri"), "{page}");
}

#[test]
fn see_other_and_the_tools_turned_off_answer_as_before() {
    let base = linked(true, true);
    let (status, headers, _) = resource(&base, "/op/X", "text/html");
    assert_eq!(status, 303);
    assert_eq!(
        header(&headers, "location"),
        Some("https://data.example.org/op/X.html")
    );
    let base = linked(false, false);
    let (status, _, page) = resource(&base, "/op/X", "text/html");
    assert_eq!(status, 200);
    assert!(page.contains("Halle"), "{page}");
    assert!(!page.contains("tools/shell.js"), "{page}");
}

#[test]
fn other_sites_named_by_frame_ancestors_may_frame_the_app_and_the_describe_pages() {
    let base = start(
        false,
        true,
        Options {
            frame_ancestors: vec![
                tripletrail_server::frame_ancestor("https://intranet.example.org/").unwrap(),
                tripletrail_server::frame_ancestor("http://*.example.net:8080").unwrap(),
            ],
            ..Options::default()
        },
    );
    for path in [
        "/~/",
        "/~/kg/map",
        "/kg/describe?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX",
    ] {
        let (_, headers, _) = head(&base, path, &[("Accept", "text/html")]);
        let csp = header(&headers, "content-security-policy").unwrap();
        assert!(
            csp.contains(
                "frame-ancestors 'self' https://intranet.example.org http://*.example.net:8080;"
            ),
            "{path}: {csp}"
        );
    }
}

#[test]
fn frame_ancestors_takes_origins_only() {
    use tripletrail_server::frame_ancestor;
    assert_eq!(
        frame_ancestor("HTTPS://Intranet.Example.org").unwrap(),
        "https://intranet.example.org"
    );
    assert_eq!(
        frame_ancestor("http://localhost:3000/").unwrap(),
        "http://localhost:3000"
    );
    for bad in [
        "intranet.example.org",
        "ftp://example.org",
        "https://example.org/page",
        "https://example.org; script-src *",
        "https://example.org 'unsafe-inline'",
        "https://",
        "https://example.org:port",
        "*",
        "'none'",
    ] {
        assert!(frame_ancestor(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_tools_bundle_is_the_app_as_files_under_its_own_path() {
    // #47: `tripletrail tools-bundle` for a web server of its own, under /tools.
    let dir = tripletrail_testdir::tempdir("tools-bundle");
    let files =
        tripletrail_server::write_tools_bundle(dir.path(), "https://data.example.org", "/tools/")
            .unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    let index = read("index.html");
    assert_eq!(read("404.html"), index, "deep links on a static host");
    assert!(
        index.contains(r#"<script src="/tools/boot.js"></script>"#),
        "{index}"
    );
    assert!(index.contains(r#"href="/tools/assets/"#), "{index}");
    assert!(
        !index.contains("/~/assets/") && !index.contains("/$/"),
        "{index}"
    );
    let assets = index
        .split(r#"data-assets=""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .unwrap()
        .trim_start_matches("/tools/")
        .to_owned();
    for file in [
        "tools/shell.js",
        "tools/sign-in.js",
        "tools/theme.js",
        "core/context.js",
        "app.css",
        "vendor/matgui/yasgui.min.js",
        "vendor/maplibre/maplibre-gl.mjs",
    ] {
        assert!(
            dir.path().join(&assets).join(file).is_file(),
            "{assets}{file}"
        );
    }
    // MatGUI is unpacked: a static host sends no Content-Encoding for a .js.
    assert!(read(&format!("{assets}vendor/matgui/yasgui.min.js")).len() > 1000);
    let boot = read("boot.js");
    assert!(boot.contains(r#"const BASE = "/tools";"#), "{boot}");
    assert!(boot.contains(&format!(
        "const TOOLS_API = {};",
        tripletrail_server::TOOLS_API
    )));
    let config: serde_json::Value = serde_json::from_str(&read("config.json")).unwrap();
    assert_eq!(config["endpoint"], "https://data.example.org");
    assert_eq!(config["api"], tripletrail_server::TOOLS_API);
    assert!(files.len() > 20);
    // The server's config says the same tools API, which the bundle checks.
    let base = start(false, true, Options::default());
    let (_, _, body) = ask(ureq::get(&format!("{base}/~/config.json")));
    let served: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(served["api"], tripletrail_server::TOOLS_API);
    // A path that is not one stops it.
    assert!(tripletrail_server::write_tools_bundle(dir.path(), "", "tools\"><script>").is_err());
}

/// A describe page links to the map and to Explore only when `--tools-config` gives the dataset
/// those tools; the rest of the page stays (#2155).
#[test]
fn describe_pages_link_only_to_the_tools_the_dataset_has() {
    use tripletrail_server::tools_config::ToolsConfig;
    let buttons = |ui: bool, tools: bool, datasets: Option<&str>, ds: &str| {
        let branding = tripletrail_server::branding::Branding::default();
        let tools_config = datasets
            .map(|d| ToolsConfig::parse(&format!("datasets:\n{d}"), &branding).unwrap())
            .unwrap_or_default();
        let options = Options {
            tools_config,
            ..Options::default()
        };
        let base = start(ui, tools, options);
        let (status, _, page) = get(
            &base,
            &format!("/{ds}/describe?iri=https%3A%2F%2Fdata.example.org%2Fop%2FX"),
        );
        assert_eq!(status, 200);
        for kept in [
            "data-copy=",
            "data-share=",
            "class=\"tab-panel\"",
            "id=\"mg-live-map\"",
            "Export</summary>",
        ] {
            assert!(page.contains(kept), "{kept}: {page}");
        }
        (
            page.contains(">Open in map</a>"),
            page.contains(">Explore</a>"),
        )
    };
    // Without a configuration, or without `tools` for the dataset: both.
    assert_eq!(buttons(false, true, None, "kg"), (true, true));
    let list = "  - name: kg\n    tools: [search, map]\n  - name: rinf\n";
    assert_eq!(buttons(false, true, Some(list), "rinf"), (true, true));
    // The tools of the dataset, also where the admin UI is served.
    assert_eq!(buttons(false, true, Some(list), "kg"), (true, false));
    assert_eq!(buttons(true, true, Some(list), "kg"), (true, false));
    let list = "  - name: kg\n    tools: [explore]\n";
    assert_eq!(buttons(false, true, Some(list), "kg"), (false, true));
    // A dataset the app does not list has none.
    assert_eq!(buttons(false, true, Some(list), "rinf"), (false, false));
}
