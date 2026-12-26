//! `--docs-dir` (#2064): the user guide served at `/$/docs/` from a folder, without credentials,
//! and nothing outside that folder.

use std::io::{Read, Write};
use tripletrail::Engine;
use tripletrail_server::{Options, Server, docs_site};

fn get(url: &str) -> ureq::Response {
    let agent = ureq::AgentBuilder::new().redirects(0).build();
    match agent.get(url).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{url}: {e}"),
    }
}

#[test]
fn the_guide_is_served_from_its_folder() {
    let dir = tripletrail_testdir::tempdir("docs-dir");
    let site = dir.join("site");
    let write = |path: &str, text: &str| {
        let file = dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    assert!(docs_site::folder(&site).is_err(), "no such folder");
    write("site/guide/01-install.html", "<h1>Install</h1>");
    let error = docs_site::folder(&site).unwrap_err();
    assert!(error.contains("index.html"), "{error}");
    write("site/index.html", "<h1>Guide</h1>");
    write("site/docs.css", "p {}");
    write("site/.hidden", "hidden");
    write("secret.html", "secret");
    write("guard.json", r#"{"auth": {"apiKeys": []}}"#);
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("secret.html"), site.join("link.html")).unwrap();

    let serve = |docs_dir| {
        let options = Options {
            threads: 2,
            docs_dir,
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        };
        let engine = Engine::new_tripletrail();
        let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        base
    };
    let base = serve(Some(docs_site::folder(&site).unwrap()));

    let home = get(&format!("{base}/$/docs"));
    assert_eq!(
        (home.status(), home.header("Location")),
        (302, Some("/$/docs/"))
    );
    // A folder's page too, also when the address is written in another way.
    write("site/reference/index.html", "<h1>Reference</h1>");
    for (path, to) in [
        ("reference", "/$/docs/reference/"),
        ("reference?x=1", "/$/docs/reference/"),
        ("/reference", "/$/docs/reference/"),
    ] {
        let folder = get(&format!("{base}/$/docs/{path}"));
        assert_eq!(
            (folder.status(), folder.header("Location")),
            (302, Some(to))
        );
    }
    for (path, text) in [
        ("", "<h1>Guide</h1>"),
        ("reference/", "<h1>Reference</h1>"),
        ("index.html", "<h1>Guide</h1>"),
        ("guide/01-install", "<h1>Install</h1>"),
        ("guide/01-install.html", "<h1>Install</h1>"),
        ("guide/01-install?x=1", "<h1>Install</h1>"),
    ] {
        let page = get(&format!("{base}/$/docs/{path}"));
        assert_eq!(page.status(), 200, "{path}");
        assert_eq!(
            page.header("Content-Type"),
            Some("text/html; charset=utf-8")
        );
        let csp = page.header("Content-Security-Policy").unwrap();
        assert!(csp.starts_with("default-src 'self';"), "{csp}");
        assert_eq!(page.into_string().unwrap(), text, "{path}");
    }
    let css = get(&format!("{base}/$/docs/docs.css"));
    assert_eq!(css.header("Content-Type"), Some("text/css; charset=utf-8"));
    let csp = css.header("Content-Security-Policy").unwrap();
    assert!(csp.ends_with("sandbox"), "{csp}");
    for outside in [
        "nothing",
        "guide",
        ".hidden",
        "link",
        "link.html",
        "../secret.html",
        "%2e%2e/secret.html",
        "..%2fsecret.html",
        "guide/%2e%2e/%2e%2e/secret",
        "%00",
    ] {
        // As it is: a client library takes `..` out of a URL itself.
        let mut stream = std::net::TcpStream::connect(base.trim_start_matches("http://")).unwrap();
        write!(
            stream,
            "GET /$/docs/{outside} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 404 "), "{outside}: {answer}");
    }
    // The rest of the server still asks for credentials, and so does the path without the option.
    assert_eq!(
        get(&format!("{base}/ds/sparql?query=ASK%7B%7D")).status(),
        401
    );
    assert_eq!(get(&format!("{}/$/docs/", serve(None))).status(), 401);
}
