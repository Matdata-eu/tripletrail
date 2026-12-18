//! A shapes profile on the readers (#1367): `profile=` on Search and the describe pages has
//! them read only the node shapes in that profile and those in none. An unknown profile is a
//! 400, what is kept from the shapes is kept per profile, the links carry the profile, and the
//! data itself is the same: a profile changes what is shown, never what may be read.

use serde_json::Value;
use std::path::Path;
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail_server::{Options, Server};

const EX: &str = "http://example.com/";

fn start(dir: &Path) -> String {
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::Turtle,
            br#"@prefix ex: <http://example.com/> .
                ex:s1 a ex:Station ; ex:name "One" ; ex:operator ex:o1 .
                ex:o1 a ex:Operator ; ex:name "Op" ."#
                .as_slice(),
        )
        .unwrap();
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Stations for the public, operators for operations.
    let shapes = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        @prefix ex: <http://example.com/> .
        ex:Public a tts:Profile .
        ex:Ops a tts:Profile .
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#336699" ;
            tts:inProfile ex:Public .
        ex:OperatorShape a sh:NodeShape ; sh:targetClass ex:Operator ; tts:color "#996633" ;
            tts:inProfile ex:Ops ."##;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    assert!(r.is_ok(), "{r:?}");
    base
}

fn get(url: &str) -> (u16, String) {
    match ureq::get(url).call() {
        Ok(r) => (r.status(), r.into_string().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

fn enc(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// The classes `/search/classes` lists, with `profile=` when given.
fn classes(base: &str, profile: Option<&str>) -> Vec<String> {
    let query = profile.map_or(String::new(), |p| {
        format!("?profile={}", enc(&format!("{EX}{p}")))
    });
    let (code, body) = get(&format!("{base}/kg/search/classes{query}"));
    assert_eq!(code, 200, "{body}");
    let answer: Value = serde_json::from_str(&body).unwrap();
    let mut ids: Vec<String> = answer["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort();
    ids
}

#[test]
fn search_reads_the_shapes_of_the_profile_and_keeps_each_apart() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-search");
    let base = start(&dir);
    let both = vec!["operator".to_owned(), "station".to_owned()];
    // Asked in turns: what one answer kept is never another's.
    assert_eq!(classes(&base, Some("Ops")), vec!["operator"]);
    assert_eq!(classes(&base, None), both);
    assert_eq!(classes(&base, Some("Public")), vec!["station"]);
    assert_eq!(classes(&base, Some("Ops")), vec!["operator"]);
    // Two profiles, repeated or with a comma: the shapes of either.
    let two = format!(
        "{}%2C{}",
        enc(&format!("{EX}Ops")),
        enc(&format!("{EX}Public"))
    );
    let (code, body) = get(&format!("{base}/kg/search/classes?profile={two}"));
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains("\"operator\"") && body.contains("\"station\""),
        "{body}"
    );
    // The results link to describe pages with the same profile.
    let model = enc(r#"{"class":"station"}"#);
    let (code, body) = get(&format!(
        "{base}/kg/search/results?m={model}&profile={}",
        enc(&format!("{EX}Public"))
    ));
    assert_eq!(code, 200, "{body}");
    assert!(
        body.contains(&format!("&profile={}", enc(&format!("{EX}Public")))),
        "{body}"
    );
}

#[test]
fn an_unknown_profile_is_refused() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-unknown");
    let base = start(&dir);
    for path in ["search/classes", "describe"] {
        let (code, body) = get(&format!(
            "{base}/kg/{path}?iri={}&profile={}",
            enc(&format!("{EX}s1")),
            enc(&format!("{EX}Typo"))
        ));
        assert_eq!(code, 400, "{path}: {body}");
        assert!(
            body.contains(&format!("Unknown profile <{EX}Typo>")),
            "{body}"
        );
    }
    let (code, _) = get(&format!("{base}/kg/search/classes?profile=not%20an%20iri"));
    assert_eq!(code, 400);
}

#[test]
fn a_describe_page_keeps_the_profile_and_shows_the_same_data() {
    let dir = tripletrail_testdir::tempdir("shapes-profile-describe");
    let base = start(&dir);
    let station = enc(&format!("{EX}s1"));
    let public = enc(&format!("{EX}Public"));
    // The page's links to other resources keep the profile.
    let (code, html) = get(&format!(
        "{base}/kg/describe?iri={station}&profile={public}&format=html"
    ));
    assert_eq!(code, 200, "{html}");
    assert!(
        html.contains(&format!(
            "iri={}&amp;profile={public}",
            enc(&format!("{EX}o1"))
        )) || html.contains(&format!("iri={}&profile={public}", enc(&format!("{EX}o1")))),
        "{html}"
    );
    // The data is the same with a profile as without: the profile only shapes the page.
    let turtle = |query: &str| {
        let (code, body) = get(&format!(
            "{base}/kg/describe?iri={station}{query}&format=nt"
        ));
        assert_eq!(code, 200, "{body}");
        let mut lines: Vec<String> = body.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    };
    assert_eq!(turtle(&format!("&profile={public}")), turtle(""));
    assert_eq!(
        turtle(&format!("&profile={}", enc(&format!("{EX}Ops")))),
        turtle("")
    );
}

#[test]
fn a_profile_never_shows_more_or_less_than_the_caller_may_read() {
    use tripletrail_server::auth::{sha256, to_hex};
    let dir = tripletrail_testdir::tempdir("shapes-profile-access");
    std::fs::write(
        dir.join("ds.ttl"),
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
         @prefix ex: <https://example.org/policies/> .
         ex:C a sg:Policy ; sg:group \"contractor\" ; sg:readGraph <urn:release> .",
    )
    .unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [
                {{"sha256": "{}", "agent": "https://example.org/people/a", "groups": ["tripletrail:admin"]}},
                {{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor"]}}]}},
                "datasets": {{"kg": {{"policies": ["ds.ttl"]}}}}}}"#,
            to_hex(&sha256(b"admin")),
            to_hex(&sha256(b"c"))
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine
        .load(
            RdfFormat::TriG,
            br#"@prefix ex: <http://example.com/> .
                GRAPH <urn:release> { ex:s1 a ex:Station ; ex:name "One" . }
                GRAPH <urn:secret> { ex:s2 a ex:Station ; ex:name "Two" . }"#
                .as_slice(),
        )
        .unwrap();
    engine.set_union_default_graph(true);
    let server = Server::bind(
        "127.0.0.1:0",
        [("kg".to_owned(), engine)],
        Options {
            threads: 2,
            location: Some(dir.join("data")),
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    let shapes = r##"@prefix sh: <http://www.w3.org/ns/shacl#> .
        @prefix tts: <http://w3id.org/tripletrail/shapes#> .
        @prefix ex: <http://example.com/> .
        ex:Public a tts:Profile .
        ex:StationShape a sh:NodeShape ; sh:targetClass ex:Station ; tts:color "#336699" ;
            tts:inProfile ex:Public ."##;
    let r = ureq::put(&format!("{base}/$/datasets/kg/shapes/files/profiles.ttl"))
        .set("Authorization", "Bearer admin")
        .set("Content-Type", "text/turtle")
        .send_string(shapes);
    assert!(r.is_ok(), "{r:?}");
    let as_contractor = |path: &str| {
        let r = ureq::get(&format!("{base}{path}"))
            .set("Authorization", "Bearer c")
            .set("Accept", "application/sparql-results+json")
            .call();
        let body = match r {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_string().unwrap(),
            Err(e) => panic!("{e}"),
        };
        serde_json::from_str::<Value>(&body).unwrap_or_else(|_| panic!("{path}: {body}"))
    };
    let found = |profile: &str| {
        let m = enc(r#"{"class":"station"}"#);
        let answer = as_contractor(&format!("/kg/search/results?m={m}{profile}"));
        let mut ids: Vec<String> = answer["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("{answer}"))
            .iter()
            .map(|r| {
                r["iri"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{r}"))
                    .to_owned()
            })
            .collect();
        ids.sort();
        ids
    };
    let sparql = as_contractor(&format!(
        "/kg/sparql?query={}",
        enc("SELECT ?s { ?s a <http://example.com/Station> }")
    ));
    let mut read: Vec<String> = sparql["results"]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["s"]["value"].as_str().unwrap().to_owned())
        .collect();
    read.sort();
    assert_eq!(read, vec![format!("{EX}s1")]);
    // With the profile as without: what SPARQL gives the same caller, no more and no less.
    assert_eq!(found(""), read);
    assert_eq!(
        found(&format!("&profile={}", enc(&format!("{EX}Public")))),
        read
    );
}
