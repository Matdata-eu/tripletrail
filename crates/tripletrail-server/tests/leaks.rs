//! Leak tests for named graph grants (#208): a caller who may read only `urn:release` asks
//! two servers the same things. One holds that graph and others (the default graph, a
//! work-in-progress graph with properties, classes, labels and geometries of its own, some on
//! the release graph's subjects); the other holds that graph only. Every answer must be the
//! same: whatever differs would tell the caller something about the graphs it may not read.
//!
//! The release graph is loaded first in both, so its terms get the same ids and the answers
//! the same order. Ports, blank node labels and timestamps are written out of the answers
//! before they are compared.
//!
//! More grants are checked the same way (enterprise #116): the default graph only, granted to
//! read and to write, and the default graph with `urn:release`, each with and without a union
//! default graph. For every pair, queries with `GRAPH` patterns (counts, samples, `ASK`,
//! orders, limits, filters, paths) are asked with the id executor and with the evaluator,
//! which must answer the same: the evaluator is the oracle of the shortcuts that answer from
//! the store's indexes, and the first server's count of those shortcuts must show they ran.
//!
//! In the enterprise build, the same requests check row rules (enterprise #9): the caller
//! reads every graph, row rules hide some resources and properties, and the second server
//! holds only what they let it see, its terms loaded first in both.
//!
//! `leaks/random.rs` asks the same requests of random data under random policies, two callers
//! in turn and again after a write (enterprise #334).

use serde_json::Value;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tripletrail::Engine;
use tripletrail::oxigraph::io::RdfFormat;
use tripletrail::store::entail::Regime;
use tripletrail_server::auth::{sha256, to_hex};
use tripletrail_server::routes::{route_of, routes};
use tripletrail_server::{Handle, Options, Server};

#[path = "leaks/random.rs"]
mod random;

const PREFIXES: &str = "@prefix geo: <http://www.opengis.net/ont/geosparql#> .
@prefix ex: <urn:x:> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
";

/// Features `tag0`… with a point, a line or a polygon each, spread over 0..10 degrees.
fn features(tag: &str, n: usize, extra: &str) -> String {
    let mut out = String::new();
    for i in 0..n {
        let x = (i * 37 % 97) as f64 / 10.0;
        let y = (i * 53 % 89) as f64 / 10.0;
        let wkt = match i % 3 {
            0 => format!("POINT({x} {y})"),
            1 => format!("LINESTRING({x} {y}, {} {})", x + 1.0, y + 0.5),
            _ => format!(
                "POLYGON(({x} {y}, {} {y}, {} {}, {x} {}, {x} {y}))",
                x + 2.0,
                x + 2.0,
                y + 2.0,
                y + 2.0
            ),
        };
        writeln!(
            out,
            "ex:{tag}{i} a ex:Feature ; ex:kind \"{tag}\" ; ex:n {i} ;{extra} \
             geo:hasGeometry ex:{tag}g{i} . ex:{tag}g{i} geo:asWKT \"{wkt}\"^^geo:wktLiteral ."
        )
        .unwrap();
    }
    out
}

/// The release graph, in both servers.
fn release() -> String {
    format!(
        "{PREFIXES}<urn:release> {{\n{}ex:rel0 geo:sfWithin ex:rel2 . ex:rel1 ex:label \"one\"@en .\n\
         ex:rel0 rdfs:label \"Release label\" . ex:rel2 rdfs:label \"Second label kind\" .\n\
         ex:rel3 ex:part [ ex:name \"blank\" ] .\n\
         ex:rel0 ex:emb \"[1, 0.2]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         ex:rel1 ex:emb \"[0, 1]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         <http://data.example/id/rel1> ex:label \"public\" ; ex:same ex:rel1 .\n}}\n",
        features("rel", 24, "")
    )
}

/// What only the first server holds: the default graph and `urn:wip`.
fn hidden() -> String {
    format!("{}{}", default_graph(), wip())
}

/// The default graph: features of its own.
fn default_graph() -> String {
    format!("{PREFIXES}{}", features("dft", 10, ""))
}

/// `urn:wip`: properties, classes, labels and geometries of its own, some on the release
/// graph's subjects.
fn wip() -> String {
    format!(
        "{PREFIXES}<urn:wip> {{\n{}\
         ex:rel1 ex:secret \"about-rel1\" ; ex:n \"7.5\"^^xsd:decimal ; ex:label \"geheim\"@nl .\n\
         ex:relg0 geo:asWKT \"POINT(9.9 9.9)\"^^geo:wktLiteral .\n\
         ex:rel2 ex:owner ex:p1 . ex:p1 a ex:Person ; ex:name \"Secret Person\" .\n\
         ex:Feature rdfs:subClassOf ex:SecretBase ; rdfs:label \"Hidden label\" .\n\
         ex:kind rdfs:label \"Hidden kind\" .\n\
         ex:sec1 a ex:Secret ; geo:hasGeometry ex:sec1g . ex:sec1g geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral .\n\
         ex:rel3 ex:part [ ex:name \"hidden blank\" ] .\n\
         ex:rel4 rdfs:label \"Concealed name\" .\n\
         ex:sec1 ex:emb \"[1, 0]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         ex:rel1 ex:emb \"[1, 0.1]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         ex:badg geo:asWKT \"POINT(not a secret\"^^geo:wktLiteral .\n\
         ex:rel2 ex:n \"not-a-secret-number\"^^xsd:integer .\n\
         <http://data.example/id/rel1> ex:secret \"about-ld\" .\n\
         <http://data.example/id/sec> a ex:Secret ; ex:name \"Secret IRI\" .\n}}\n",
        features("wip", 30, " ex:hiddenprop \"hp\" ; ex:owner ex:p1 ;"),
    )
}

struct Pair {
    a: String,
    b: String,
    /// The first server's engine, for its count of the shortcuts taken.
    engine: Engine,
    /// Whether the caller reads the release graph, whose resources and properties most
    /// requests ask about: without it, the searches, tiles and pages of them are refused in
    /// both servers (422, 404).
    reads_release: bool,
    /// The servers' folder, removed with the pair.
    _dir: tripletrail_testdir::TestDir,
}

/// The graph grant of the tests below: the contractor reads `urn:release` only.
const GRAPH_GRANT: &str = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
     @prefix ex: <https://example.org/policies/> .
     ex:C a sg:Policy ; sg:group \"contractor\" ; sg:readGraph <urn:release> .";

/// A reader of every graph (key `e`), whose map searches (`q=`) are made before the
/// contractor's (#935): the features they find are never the contractor's.
const EVERY_GRAPH: &str = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
     @prefix ex: <https://example.org/policies/> .
     ex:E a sg:Policy ; sg:group \"everyone\" ; sg:readAllGraphs true .";

/// Two servers whose datasets `ds` have the contractor's `policy`: the first loads the TriG
/// documents of `a` in order, the second those of `b`.
fn start(name: &str, policy: &str, union_default_graph: bool, a: &[String], b: &[String]) -> Pair {
    start_entailed(name, policy, union_default_graph, a, b, None)
}

/// [`start`], both servers keeping the entailment of their data, if a regime is given, in the
/// graph given.
fn start_entailed(
    name: &str,
    policy: &str,
    union_default_graph: bool,
    a: &[String],
    b: &[String],
    entailment: Option<(&str, Regime)>,
) -> Pair {
    let dir = tripletrail_testdir::tempdir(&format!("leaks-{name}"));
    std::fs::write(dir.join("ds.ttl"), policy).unwrap();
    std::fs::write(dir.join("all.ttl"), EVERY_GRAPH).unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor"]}},
                                       {{"sha256": "{}", "agent": "https://example.org/people/e", "groups": ["everyone"]}}]}},
                "datasets": {{"ds": {{"policies": ["ds.ttl", "all.ttl"]}}}}}}"#,
            to_hex(&sha256(b"c")),
            to_hex(&sha256(b"e"))
        ),
    )
    .unwrap();
    let serve = |data: &[String], sub: &str, entailment: Option<(&str, Regime)>| {
        let engine = Engine::new_tripletrail();
        for trig in data {
            engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
        }
        if let Some((graph, regime)) = entailment {
            let graph = tripletrail::oxigraph::model::NamedNode::new_unchecked(graph);
            let kept = engine.set_entailment(Some(graph), regime).unwrap().unwrap();
            assert!(kept.triples > 0, "nothing is entailed");
        }
        engine.set_union_default_graph(union_default_graph);
        let kept = engine.clone();
        let mut options = Options {
            threads: 2,
            auth_config: Some(dir.join("guard.json")),
            functions: functions(),
            // The dataset's own IRIs dereference (Linked Data, #141).
            base_iris: vec![(LD.to_owned(), "ds".to_owned())],
            mcp: true,
            ..Options::default()
        };
        options.workspaces.dir = Some(dir.join(sub));
        let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options).unwrap();
        let base = format!("http://{}", server.address());
        server.spawn();
        (base, kept)
    };
    let ((a, engine), (b, _)) = (serve(a, "ws-a", entailment), serve(b, "ws-b", entailment));
    Pair {
        a,
        b,
        engine,
        reads_release: true,
        _dir: dir,
    }
}

/// The status, the headers that tell something about the data, and the body of an answer.
type Answer = (u16, String, String);

/// The headers of `r` that depend on the data: the content type, `Link`, `X-Truncated`,
/// whether `X-Cache` is there, and the `ETag` without the time the dataset was attached
/// (its second part, which differs between any two servers).
fn head(r: &ureq::Response) -> String {
    let etag = r.header("ETag").map(|t| {
        let parts: Vec<&str> = t.split('-').collect();
        parts
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 1)
            .map(|(_, p)| *p)
            .collect::<Vec<_>>()
            .join("-")
    });
    format!(
        "type={:?} link={:?} truncated={:?} cache={} etag={etag:?}",
        r.header("Content-Type"),
        r.header("Link"),
        r.header("X-Truncated"),
        r.header("X-Cache").is_some(),
    )
}

/// The body of `r`: its text, or its bytes in hex when it is no text (a vector tile).
fn body_of(r: ureq::Response) -> String {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut r.into_reader(), &mut bytes).unwrap();
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => e
            .into_bytes()
            .iter()
            .fold(String::from("bytes:"), |mut out, b| {
                let _ = write!(out, "{b:02x}");
                out
            }),
    }
}

/// The dataset's `--base-iri`, the host of its own IRIs.
const LD: &str = "http://data.example/id/";

/// Every path asked, for the check that each route is asked (#402).
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// An answer to a request with the contractor's key.
fn ask(base: &str, method: &str, path: &str, body: Option<(&str, &str)>) -> Answer {
    ask_as(base, method, path, body, None)
}

/// An answer to a request with the contractor's key, and `host` as `X-Forwarded-Host`.
fn ask_as(
    base: &str,
    method: &str,
    path: &str,
    body: Option<(&str, &str)>,
    host: Option<&str>,
) -> Answer {
    ask_with(base, method, path, body, host, "c")
}

/// An answer to a request with the API key `key`.
fn ask_with(
    base: &str,
    method: &str,
    path: &str,
    body: Option<(&str, &str)>,
    host: Option<&str>,
    key: &str,
) -> Answer {
    ASKED.lock().unwrap().push(path.to_owned());
    let mut request = ureq::request(method, &format!("{base}{path}"));
    if let Some(host) = host {
        request = request.set("X-Forwarded-Host", host);
    }
    let request = request
        .set("X-API-Key", key)
        .set(
            "Accept",
            "application/sparql-results+json, application/n-quads;q=0.9, application/json;q=0.8, */*;q=0.1",
        );
    let answer = match body {
        Some((media, text)) => request.set("Content-Type", media).send_string(text),
        None => request.call(),
    };
    match answer {
        Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), head(&r), body_of(r)),
        Err(e) => panic!("{path}: {e}"),
    }
}

/// Keys whose values differ between any two servers (times, ids of this run).
/// The map's versions of the data are the count of writes, not what they wrote.
const VOLATILE: [&str; 8] = [
    "timeStamp",
    "attached",
    "ms",
    "created",
    "expires",
    "used",
    "tripletrail:dataVersion",
    "tripletrail:tileVersion",
];

/// The answer without what differs between any two servers: the port, blank node labels
/// (numbered in the order they come) and timestamps.
fn normal(base: &str, body: &str) -> String {
    // The server's own address only: the port's digits may also be part of a number or of a
    // binary tile, where replacing them would make equal answers differ.
    let host = base.trim_start_matches("http://");
    let port = host.rsplit(':').next().unwrap();
    let mut body = body.replace(host, &host.replace(port, "PORT"));
    // The version of the data that the map's style asks its tiles by.
    if let Some(at) = body.find(".mvt?v=") {
        let from = at + ".mvt?v=".len();
        let end = body[from..]
            .find(['"', '&'])
            .map_or(body.len(), |i| from + i);
        body.replace_range(from..end, "VERSION");
    }
    let mut labels: HashMap<String, String> = HashMap::new();
    let mut relabel = |label: &str| -> String {
        let n = labels.len();
        labels
            .entry(label.to_owned())
            .or_insert_with(|| format!("b{n}"))
            .clone()
    };
    if let Ok(mut json) = serde_json::from_str::<Value>(&body) {
        fn walk(v: &mut Value, relabel: &mut dyn FnMut(&str) -> String) {
            match v {
                Value::Object(o) => {
                    for k in VOLATILE {
                        o.remove(k);
                    }
                    if o.get("type").and_then(Value::as_str) == Some("bnode")
                        && let Some(Value::String(s)) = o.get_mut("value")
                    {
                        *s = relabel(s);
                    }
                    for v in o.values_mut() {
                        walk(v, relabel);
                    }
                }
                Value::Array(a) => a.iter_mut().for_each(|v| walk(v, relabel)),
                Value::String(s) if s.contains("_:") => *s = bnodes(s, relabel),
                _ => {}
            }
        }
        walk(&mut json, &mut relabel);
        return json.to_string();
    }
    bnodes(&body, &mut relabel)
}

/// `text` with each `_:label` replaced.
fn bnodes(text: &str, relabel: &mut dyn FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_:") {
        out.push_str(&rest[..at + 2]);
        let after = &rest[at + 2..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(after.len());
        out.push_str(&relabel(&after[..end]));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

const Q: &str = "PREFIX geo: <http://www.opengis.net/ont/geosparql#> \
    PREFIX geof: <http://www.opengis.net/def/function/geosparql/> \
    PREFIX uom: <http://www.opengis.net/def/uom/OGC/1.0/> PREFIX ex: <urn:x:> \
    PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> \
    PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> PREFIX tt: <http://w3id.org/tripletrail/fn#> PREFIX text: <http://jena.apache.org/text#> ";

const QUERIES: &[&str] = &[
    "SELECT * { ?s ?p ?o }",
    "SELECT * { GRAPH ?g { ?s ?p ?o } }",
    "SELECT ?g (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g",
    "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }",
    "SELECT (COUNT(DISTINCT ?s) AS ?n) { ?s a ex:Feature }",
    "SELECT ?s { ?s ex:secret ?x }",
    "ASK { ex:p1 ?p ?o }",
    "ASK { ?s ?p ex:p1 }",
    "ASK { GRAPH <urn:wip> { ?s ?p ?o } }",
    "SELECT * FROM <urn:wip> { ?s ?p ?o }",
    "SELECT * FROM NAMED <urn:wip> { GRAPH ?g { ?s ?p ?o } }",
    "SELECT * FROM <urn:release> FROM <urn:wip> { ?s ex:label ?l }",
    "SELECT ?x { ex:rel1 ex:label ?x }",
    "SELECT ?x { ex:rel1 ex:n ?x }",
    "SELECT ?c { ex:Feature rdfs:subClassOf* ?c }",
    "SELECT ?x { ?x ex:owner* ex:p1 }",
    "SELECT ?x { ex:p1 ex:owner* ?x }",
    "SELECT ?x { ?x (ex:part/ex:name)? ?y FILTER(?x = ex:rel3) }",
    "SELECT ?n { ex:rel3 ex:part/ex:name ?n }",
    "SELECT ?s { ?s ?p \"hp\" }",
    "SELECT DISTINCT ?p { ?s ?p ?o } ORDER BY ?p",
    "SELECT DISTINCT ?c { ?s a ?c } ORDER BY ?c",
    "SELECT ?s ?o { ?s ex:n ?o } ORDER BY DESC(?o) LIMIT 3",
    "SELECT (MAX(?n) AS ?m) (SUM(?n) AS ?t) { ?s ex:n ?n }",
    // HAVING (enterprise #9): groups kept or dropped by what is hidden.
    "SELECT ?s (COUNT(?o) AS ?n) { ?s ?p ?o } GROUP BY ?s HAVING (COUNT(?o) > 5) ORDER BY ?s",
    "SELECT ?k { ?s ex:kind ?k } GROUP BY ?k HAVING (COUNT(?s) > 20) ORDER BY ?k",
    "SELECT ?s { ?s ex:n ?n } GROUP BY ?s HAVING (SUM(?n) > 7) ORDER BY ?s",
    // Blank nodes (enterprise #9): hidden ones are not counted, matched or reached.
    "SELECT ?b ?p ?o { ?b ?p ?o FILTER(isBlank(?b)) } ORDER BY ?p ?o",
    "SELECT (COUNT(*) AS ?n) { ?s ?p ?o FILTER(isBlank(?o)) }",
    "SELECT ?n { [] ex:name ?n } ORDER BY ?n",
    "ASK { ?s ?p [ ex:name \"hidden blank\" ] }",
    "SELECT ?s { ?s ?p ?b . ?b ?q ?o FILTER(isBlank(?b)) } ORDER BY ?s",
    // Error messages and errors in expressions (enterprise #9): a hidden literal that is not
    // valid for its datatype must neither fail the query nor be named in an answer.
    "SELECT ?g (geof:area(?w) AS ?a) { ?g geo:asWKT ?w } ORDER BY ?g",
    "SELECT (COUNT(*) AS ?n) { ?g geo:asWKT ?w FILTER(geof:isEmpty(?w) || !geof:isEmpty(?w)) }",
    "SELECT ?s ?i { ?s ?p ?o BIND(xsd:integer(?o) AS ?i) FILTER(BOUND(?i)) } ORDER BY ?s ?i",
    "SELECT (SUM(?o) AS ?t) { ?s ?p ?o FILTER(DATATYPE(?o) = xsd:integer) }",
    "SELECT ?s { ?s ex:kind ?k FILTER NOT EXISTS { ?s ex:secret ?x } } ORDER BY ?s",
    "SELECT ?s { ?s ex:kind ?k MINUS { ?s ex:owner ?o } } ORDER BY ?s",
    "SELECT ?s ?o { ?s ex:kind ?k OPTIONAL { ?s ex:owner ?o } } ORDER BY ?s",
    "CONSTRUCT { ?s ?p ?o } WHERE { ?s ?p ?o FILTER(?s = ex:rel1) }",
    "DESCRIBE ex:rel1",
    "DESCRIBE ex:p1",
    "SELECT ?f { ?f geo:hasGeometry/geo:asWKT ?w \
     FILTER(geof:sfIntersects(?w, \"POLYGON((2 2, 7 2, 7 7, 2 7, 2 2))\"^^geo:wktLiteral)) } ORDER BY ?f",
    "SELECT ?g { ?g geo:asWKT ?w \
     FILTER(geof:sfIntersects(?w, \"POINT(9.9 9.9)\"^^geo:wktLiteral)) }",
    "ASK { ?g geo:asWKT ?w \
     FILTER(geof:sfIntersects(?w, \"POLYGON((0.5 0.5, 1.5 0.5, 1.5 1.5, 0.5 1.5, 0.5 0.5))\"^^geo:wktLiteral)) }",
    "SELECT ?a ?b { ?a geo:asWKT ?x . ?b geo:asWKT ?y \
     FILTER(?a != ?b && geof:sfIntersects(?x, ?y)) } ORDER BY ?a ?b",
    "SELECT ?g ?w { ?g geo:asWKT ?w } \
     ORDER BY geof:distance(?w, \"POINT(1 1)\"^^geo:wktLiteral, uom:metre) LIMIT 3",
    "SELECT (COUNT(*) AS ?n) { ?a geo:asWKT ?x . ?b geo:asWKT ?y FILTER(geof:sfIntersects(?x, ?y)) }",
    "SELECT ?f ?l { ?f geo:hasMetricLength ?l } ORDER BY ?f",
    "SELECT ?a ?b { ?a geo:sfWithin ?b } ORDER BY ?a ?b",
    "SELECT * { SERVICE <urn:x:elsewhere> { ?s ?p ?o } }",
    // The st: and window: services (#203): their sub-selects read the graphs the caller reads.
    "SELECT ?g ?part { SERVICE <http://w3id.org/tripletrail/st> { \
     [] <http://w3id.org/tripletrail/st#function> <http://w3id.org/tripletrail/st#ST_DumpPoints> ; \
        <http://w3id.org/tripletrail/st#geom> ?part . \
     { SELECT ?g ?geom { ?g geo:asWKT ?geom } } } } ORDER BY ?g STR(?part)",
    "SELECT ?s ?n ?r { SERVICE <http://w3id.org/tripletrail/window> { \
     [] <http://w3id.org/tripletrail/window#orderBy> ?n ; <http://w3id.org/tripletrail/window#rowNumber> ?r . \
     { SELECT ?s ?n { ?s ex:n ?n } } } } ORDER BY ?r",
    // The spatial rewrite in a service's sub-select (#857).
    "SELECT ?a ?b ?r { SERVICE <http://w3id.org/tripletrail/window> { \
     [] <http://w3id.org/tripletrail/window#orderBy> ?k ; <http://w3id.org/tripletrail/window#rowNumber> ?r . \
     { SELECT ?a ?b ?k { ?a geo:sfWithin ?b BIND(CONCAT(STR(?a), \" \", STR(?b)) AS ?k) } } } } ORDER BY ?r",
    "SELECT * { SERVICE <http://w3id.org/tripletrail/path> { \
     [] <http://w3id.org/tripletrail/path#source> ex:rel1 ; <http://w3id.org/tripletrail/path#end> ?e ; \
        <http://w3id.org/tripletrail/path#direction> \"both\" ; <http://w3id.org/tripletrail/path#maxLength> 3 } } ORDER BY ?e",
    // pgRouting (#203): the network is built from the graphs the caller reads.
    "SELECT ?v ?c { SERVICE <http://w3id.org/tripletrail/pgr> { \
     [] <http://w3id.org/tripletrail/pgr#function> <http://w3id.org/tripletrail/pgr#pgr_connectedComponents> ; \
        <http://w3id.org/tripletrail/pgr#node> ?v ; <http://w3id.org/tripletrail/pgr#component> ?c . \
     { SELECT ?id ?source ?target ?cost { ?source ?p ?target FILTER(isIRI(?target)) \
       BIND(IRI(CONCAT(STR(?source), \"-\", STR(?target))) AS ?id) BIND(1 AS ?cost) } } } } \
     ORDER BY ?v",
    // Full-text search (#203): the matches and their scores of the graphs the caller reads.
    "SELECT ?s ?sc ?l { ?s tt:search (\"label kind\" ?sc ?l) } ORDER BY ?s ?l",
    "SELECT ?s ?sc { (?s ?sc) text:query (rdfs:label \"label\" 5) } ORDER BY ?s",
    // Nearest vectors (#236): only those of the graphs the caller reads.
    "SELECT ?s ?sc ?v { ?s tt:nearest (ex:emb \"[1, 0]\" 2 ?sc ?v) } ORDER BY DESC(?sc) ?s",
    "SELECT ?s { ex:rel0 ex:emb ?q . ?s tt:nearest (ex:emb ?q 1) }",
    "SELECT ?s { ?s ex:emb ?v } ORDER BY DESC(tt:cosine(?v, \"[1, 0]\")) ?s LIMIT 2",
    // User-defined functions (#235): bodies that read the data are refused, one-expression
    // bodies are inlined and work.
    "SELECT (ex:get(ex:rel1, ex:secret) AS ?v) {}",
    "SELECT (ex:dget(ex:dft0, ex:kind) AS ?v) {}",
    "SELECT ?s { ?s ex:n ?n FILTER(ex:has(?s)) }",
    "SELECT ?s (ex:twice(?n) AS ?t) { ?s ex:n ?n } ORDER BY ?s",
    // An inlined expression that calls a function reading the data.
    "SELECT (ex:wrap(ex:rel1, ex:secret) AS ?v) {}",
];

/// `GRAPH` patterns, and their aggregates, that the id-level shortcuts (#204) answer from the
/// store's indexes: [`compare`] asks each of the first server with the id executor and without
/// it (the evaluator is the oracle), and of the second server. A shortcut that reads the store's
/// named graphs past a caller's graph grant answers differently (enterprise #116).
const GRAPH_QUERIES: &[&str] = &[
    "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } }",
    "SELECT (COUNT(DISTINCT ?g) AS ?n) { GRAPH ?g { ?s ?p ?o } }",
    "SELECT (COUNT(DISTINCT ?s) AS ?n) { GRAPH ?g { ?s ?p ?o } }",
    "SELECT ?g (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g ORDER BY ?g",
    "SELECT (SAMPLE(?s) AS ?x) { GRAPH ?g { ?s ?p ?o FILTER(?o != 5) } }",
    "SELECT (SAMPLE(?g) AS ?x) { GRAPH ?g { ?s a ex:Feature } }",
    "ASK { GRAPH ?g { ?s ?p ?o } }",
    "ASK { GRAPH ?g { ?s ex:hiddenprop ?o } }",
    "ASK { GRAPH ?g { ex:dft0 ?p ?o } }",
    "SELECT ?g ?s { GRAPH ?g { ?s a ex:Feature } } LIMIT 5",
    "SELECT ?g ?s { GRAPH ?g { ?s a ex:Feature } } ORDER BY ?g ?s LIMIT 5",
    "SELECT ?s ?n { GRAPH ?g { ?s ex:n ?n } } ORDER BY DESC(?n) ?s LIMIT 3",
    "SELECT ?g (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o FILTER(?p != rdfs:label) } } \
     GROUP BY ?g ORDER BY ?g",
    "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o FILTER(isLiteral(?o)) } }",
    "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s ex:owner* ?o } }",
    "SELECT (SUM(?n) AS ?t) { GRAPH ?g { ?s ex:n ?n } }",
    "SELECT (COUNT(*) AS ?n) { { SELECT ?s { GRAPH ?g { ?s ?p ?o } } } }",
    "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s geo:hasGeometry/geo:asWKT ?w } }",
    "SELECT ?x { GRAPH ?g { ex:rel3 ex:part/ex:name ?x } } ORDER BY ?x",
    "SELECT (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } GRAPH ?h { ?s ?q ?x } FILTER(?g != ?h) }",
    "SELECT (COUNT(*) AS ?n) { VALUES ?g { <urn:wip> <urn:release> <urn:x-arq:DefaultGraph> } \
     GRAPH ?g { ?s ?p ?o } }",
    "SELECT (COUNT(*) AS ?n) { GRAPH <urn:x-arq:DefaultGraph> { ?s ?p ?o } }",
    "SELECT (COUNT(*) AS ?n) { GRAPH <urn:release> { ?s ?p ?o } }",
    "SELECT (COUNT(*) AS ?n) { GRAPH <urn:wip> { ?s ?p ?o } }",
    // Without `GRAPH`: the shortcuts answer these for every grant.
    "SELECT (COUNT(*) AS ?n) { ?s ?p ?o }",
    "SELECT (COUNT(DISTINCT ?s) AS ?n) { ?s ?p ?o }",
    "SELECT ?s ?o { ?s ex:n ?o } ORDER BY ?o ?s LIMIT 4",
];

/// User-defined functions both servers have: three read the data, one is an expression, and
/// one an expression calling one that reads the data.
fn functions() -> tripletrail::udf::Functions {
    let text = r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <urn:x:> .
        ex:get a sh:SPARQLFunction ; sh:parameter [ sh:path ex:s ; sh:order 1 ] , [ sh:path ex:p ; sh:order 2 ] ;
            sh:select "SELECT ?o WHERE { GRAPH ?g { $s $p ?o } }" .
        ex:dget a sh:SPARQLFunction ; sh:parameter [ sh:path ex:s ; sh:order 1 ] , [ sh:path ex:p ; sh:order 2 ] ;
            sh:select "SELECT ?o WHERE { $s $p ?o }" .
        ex:has a sh:SPARQLFunction ; sh:parameter [ sh:path ex:s ] ;
            sh:ask "ASK { GRAPH ?g { $s <urn:x:secret> ?o } }" .
        ex:twice a sh:SPARQLFunction ; sh:parameter [ sh:path ex:x ] ;
            sh:select "SELECT ($x * 2 AS ?r) WHERE {}" .
        ex:wrap a sh:SPARQLFunction ; sh:parameter [ sh:path ex:s ; sh:order 1 ] , [ sh:path ex:p ; sh:order 2 ] ;
            sh:select "SELECT (<urn:x:get>($s, $p) AS ?r) WHERE {}" ."#;
    tripletrail::udf::Functions::from_triples(
        tripletrail::oxigraph::io::RdfParser::from_format(RdfFormat::Turtle)
            .for_slice(text.as_bytes())
            .map(|q| tripletrail::oxigraph::model::Triple::from(q.unwrap())),
    )
    .unwrap()
}

fn paths() -> Vec<String> {
    let mut paths = Vec::new();
    for q in QUERIES {
        let q = encode(&format!("{Q}{q}"));
        paths.push(format!("/ds/query?query={q}"));
        paths.push(format!("/ds/explain?query={q}"));
        paths.push(format!("/ds/why-empty?query={q}"));
        paths.push(format!("/repositories/ds?query={q}"));
    }
    // Why a query has no results (#724): hints that would name a hidden predicate, graph,
    // literal or join value if the probes read more than the caller may.
    for q in [
        "SELECT ?s { ?s ex:hiddenProp ?x }",
        "SELECT ?s { ?s ex:Secret ?x }",
        "SELECT ?s { ?s ex:label \"geheim\" }",
        "SELECT ?s { ?s ex:secret \"about\" }",
        "SELECT ?s { ex:p1 ex:owner ?s }",
        "SELECT ?s { ?s ex:owner ?p . ?p ex:kind ?k }",
        "SELECT ?s { ?s ex:n ?n FILTER(?n > 7) }",
    ] {
        let q = encode(&format!("{Q}{q}"));
        paths.push(format!("/ds/why-empty?query={q}"));
    }
    let feature = "/ds/ogc/collections/Feature";
    paths.extend(
        [
            "/ds/data",
            "/ds/data?default",
            "/ds/data?graph=urn:release",
            "/ds/data?graph=urn:wip",
            "/ds/get",
            "/ds/describe?iri=urn:x:rel1",
            "/ds/search/similar?property=urn:x:emb&vector=%5B1,0%5D&k=3",
            "/ds/search/similar?property=urn:x:emb&iri=urn:x:rel0&k=2",
            "/ds/search/similar?property=urn:x:emb&iri=urn:x:sec1",
            // The vector properties Meaning offers (#1354), and how many values they have.
            "/ds/search/vectors",
            "/ds/describe?iri=urn:x:rel3",
            "/ds/describe?iri=urn:x:p1",
            "/ds/describe?iri=urn:x:Feature",
            "/ds/void",
            "/ds/sparql",
            "/ds/query",
            "/.well-known/void",
            "/.well-known/dcat",
            "/$/datasets",
            "/$/datasets/ds",
            "/$/stats/ds",
            "/$/datasets/ds/profile",
            "/repositories",
            "/repositories/ds/statements",
            "/repositories/ds/statements?subj=%3Curn:x:rel1%3E",
            "/repositories/ds/statements?context=%3Curn:wip%3E",
            "/repositories/ds/statements?context=null",
            "/repositories/ds/contexts",
            "/repositories/ds/size",
            "/repositories/ds/size?context=%3Curn:wip%3E",
            "/repositories/ds/namespaces",
            "/repositories/ds/rdf-graphs/service?default",
            "/repositories/ds/rdf-graphs/service?graph=urn:wip",
            "/repositories/ds/rdf-graphs/service?graph=urn:release",
            "/ds/ogc",
            "/ds/ogc/api",
            "/ds/ogc/collections",
            "/ds/ogc/collections/Secret",
            "/ds/ogc/collections/Person",
            // First: a `measure=` count makes the caller's facet index, which the map's text
            // searches below are then tested in, with the features they find shared (#935).
            "/ds/tiles/facets/Feature?measure=length",
            "/ds/tiles/all/0/0/0.mvt",
            "/ds/tiles/Feature/3/4/3.mvt",
            "/ds/tiles/Secret/0/0/0.mvt",
            "/ds/tiles/all/8/130/126.mvt",
            "/ds/tiles/all/5/16/15.mvt",
            "/ds/tiles/search?q=label",
            "/ds/tiles/search?q=hid",
            "/ds/search/labels?q=label",
            "/ds/search/labels?q=hid",
            "/ds/search/labels?q=secret",
            "/ds/search/labels?q=geheim",
            "/ds/search/labels?q=label&class=Feature",
            // Only those with a geometry the caller may read, for a search's place (#1669).
            "/ds/search/labels?q=label&geometry=true",
            "/ds/search/labels?q=hid&geometry=true",
            "/ds/ogc/collections?f=html",
            // Map facets (#139, #92): counts per key, of one collection or several, and
            // filtered by map area, graph and text.
            "/ds/tiles/facets/Feature",
            "/ds/tiles/facets/Secret",
            "/ds/tiles/facets/all",
            "/ds/tiles/facets?collection=Feature&collection=Secret",
            "/ds/tiles/facets/Feature?bbox=2,2,7,7",
            "/ds/tiles/facets/Feature?graph=urn:wip",
            "/ds/tiles/facets/Feature?q=label",
            "/ds/tiles/facets/Feature?kind=wip",
            "/ds/tiles/facets/Feature?combinations=true",
            "/ds/tiles/facets/Feature?combinations=true&measure=length&missing=true&kind=wip",
            "/ds/tiles/all/0/0/0.mvt?color.Feature=kind&combinations=true",
            "/ds/tiles/Feature/0/0/0.mvt?color=kind&prop=kind&combinations=true",
            // The map's feature list and its extent (#447).
            "/ds/tiles/features?collection=Feature",
            "/ds/tiles/features?collection=Feature&collection=Secret",
            "/ds/tiles/features?collection=Feature&bbox=2,2,7,7",
            "/ds/tiles/features?collection=Feature&graph=urn:wip",
            "/ds/tiles/features?collection=Feature&kind=wip",
            "/ds/tiles/features?collection=Feature&q=label",
            "/ds/tiles/features?collection=Feature&q=hid",
            "/ds/tiles/facets?collection=Feature&collection=Secret&q=hid",
            // A release feature found by a label in a hidden graph only (#935).
            "/ds/tiles/facets/Feature?q=concealed",
            "/ds/tiles/features?collection=Feature&q=concealed",
            "/ds/tiles/all/0/0/0.mvt?q=concealed",
            "/ds/tiles/all/0/0/0.mvt?graph=urn:wip",
            "/ds/tiles/all/0/0/0.mvt?q=hid",
            // The JSON-LD REST API (#143): datasets, records, filters and one record.
            "/ds/api",
            "/ds/api/v1",
            "/ds/api/openapi.json",
            "/ds/api/v1/Feature?limit=100",
            "/ds/api/v1/Feature?kind=wip",
            "/ds/api/v1/Feature?q=label",
            "/ds/api/v1/Feature/urn%3Ax%3Arel1",
            "/ds/api/v1/Feature/urn%3Ax%3Awip0",
            "/ds/api/v1/Feature/urn%3Ax%3Adft0",
            "/ds/api/v1/Secret",
            "/ds/api/v1/Person",
        ]
        .map(str::to_owned),
    );
    // The search builder (#142): classes, results and their SPARQL.
    paths.push("/ds/search/classes".to_owned());
    paths.push("/ds/search/graphs?class=Feature".to_owned());
    paths.push("/ds/search/graphs?class=Secret".to_owned());
    for m in [
        r#"{"class":"Feature","show":["kind","n","label","sfWithin","part"]}"#,
        r#"{"class":"Feature","where":[{"key":"kind","op":"is","value":"wip"}]}"#,
        r#"{"class":"Feature","where":[{"key":"kind","op":"contains","value":"rel"}],"show":["n","label"]}"#,
        r#"{"class":"Feature","where":[{"key":"label","op":"contains","value":"label"}]}"#,
        r#"{"class":"Feature","where":[{"key":"n","op":"ge","value":"0"}]}"#,
        r#"{"class":"Feature","where":[{"key":"sfWithin","op":"exists"}],"show":["sfWithin"]}"#,
        r#"{"class":"Feature","where":[{"key":"part","op":"missing"}]}"#,
        r#"{"class":"Feature","where":[{"any":[{"key":"kind","op":"is","value":"wip"},{"key":"n","op":"ge","value":"1"}]}],"show":["kind"]}"#,
        r#"{"class":"Secret"}"#,
        r#"{"class":"Person"}"#,
        // By area (#1645): a hidden resource's IRI answers as one that does not exist.
        r#"{"class":"Feature","area":{"geometry":"urn:x:wip0"}}"#,
        r#"{"class":"Feature","area":{"geometry":"urn:x:rel1","rel":"dwithin","dist":500000}}"#,
        r#"{"class":"Feature","area":{"geometry":[2,2,7,7],"rel":"disjoint"}}"#,
        // Near another (#1677): a hidden resource lets none through.
        r#"{"class":"Feature","near":{"class":"Feature","dist":200000}}"#,
        r#"{"class":"Feature","near":{"class":"Feature","dist":1000000,"where":[{"key":"kind","op":"is","value":"wip"}]}}"#,
    ] {
        paths.push(format!("/ds/search/results?limit=1000&m={}", encode(m)));
        paths.push(format!("/ds/search/sparql?m={}", encode(m)));
        for key in [
            "kind",
            "n",
            "label",
            "sfWithin",
            "part",
            "%40geometry",
            "%40length",
            "%40area",
        ] {
            paths.push(format!(
                "/ds/search/values?limit=100&key={key}&m={}",
                encode(m)
            ));
        }
    }
    // GraphQL (#144): the schema, lists, filters, search and records by id.
    for q in [
        "{ __schema { types { name fields { name } } } }",
        "{ features(first: 100) { nodes { id kind n label hasGeometry sfWithin { id label } part { name } } pageInfo { hasNextPage endCursor } } }",
        "{ features(first: 5, after: \"2\") { edges { cursor node { id } } } }",
        "{ features(filter: {kind: \"wip\"}) { nodes { id } } }",
        "{ features(filter: {kind: \"rel\"}, first: 100) { nodes { id n } } }",
        "{ features(bbox: [2, 2, 7, 7], first: 100) { nodes { id } } }",
        "{ features(q: \"label\") { nodes { id label } } }",
        "{ feature(id: \"urn:x:rel1\") { id n label label_2 } }",
        "{ feature(id: \"urn:x:rel3\") { id part { name } } }",
        "{ feature(id: \"urn:x:wip0\") { id } }",
        "{ feature(id: \"urn:x:dft0\") { id } }",
        "{ secrets { nodes { id } } }",
        "{ persons { nodes { id } } }",
    ] {
        paths.push(format!("/ds/graphql?query={}", encode(q)));
    }
    for rest in [
        "",
        "/queryables",
        "/items?limit=100",
        "/items?limit=5&offset=3",
        "/items?bbox=2,2,7,7&limit=100",
        "/items?kind=wip",
        "/items?kind=rel&limit=100",
        "/items?hiddenprop=hp",
        "/items?owner=urn%3Ax%3Ap1",
        "/items?n=7.5",
        "/items?filter=kind%3D'rel'&limit=100",
        "/items?filter=hiddenprop%3D'hp'",
        "/items?filter=S_INTERSECTS(geometry,POINT(9.9%209.9))",
        "/items/urn%3Ax%3Arel0",
        "/items/urn%3Ax%3Arel1",
        "/items/urn%3Ax%3Awip0",
        "/items/urn%3Ax%3Adft0",
        "/items?f=html&limit=100",
        "/items?geometries=all&limit=100",
        "/items/urn%3Ax%3Arel0?geometries=all",
        "?f=html",
    ] {
        paths.push(format!("{feature}{rest}"));
    }
    paths.extend(more_paths());
    paths
}

/// `s` as a value in a URL.
fn encode(s: &str) -> String {
    form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Sub-paths and parameters of the trees that [`paths`] leaves out (enterprise #334): what the
/// map colours, counts and sorts by, exports, dates, areas, and searches by several conditions.
fn more_paths() -> Vec<String> {
    let mut paths: Vec<String> = [
        "/ds/tiles/facets/Feature?bins=4",
        "/ds/tiles/facets/Feature?missing=true",
        "/ds/tiles/facets/Feature?measure=length&missing=true&kind=wip",
        "/ds/tiles/facets/Feature?color=n",
        "/ds/tiles/facets/Feature?filtered=true&kind=rel",
        "/ds/tiles/facets/Feature?label.text=hid",
        "/ds/tiles/facets/Feature?n.min=1&n.max=5&bins=4",
        "/ds/tiles/facets/Feature?area=urn%3Ax%3Awip0",
        "/ds/tiles/facets/Feature?area=layer%3ASecret&rel=dwithin&dist=200000",
        "/ds/tiles/facets/Feature?datetime=2026-03-01/..",
        "/ds/tiles/facets?collection=Feature&collection=Secret&measure=length&missing=true",
        "/ds/tiles/features?collection=Feature&q=label&sort=match",
        "/ds/tiles/features?collection=Feature&collection=Secret&limit=3&offset=2",
        "/ds/tiles/features?collection=Feature&area=urn%3Ax%3Arel1&rel=dwithin&dist=300000",
        "/ds/tiles/features?collection=Feature&owner=urn%3Ax%3Ap1",
        "/ds/tiles/all/0/0/0.mvt?color.Feature=kind",
        "/ds/tiles/Feature/0/0/0.mvt?color=n&prop=owner&prop=status",
        "/ds/tiles/Feature/0/0/0.mvt?kind=wip",
        "/ds/tiles/Feature/2/2/1.mvt?bbox=2,2,7,7",
        "/ds/tiles/all/2/2/1.mvt?area=urn%3Ax%3Awip0&rel=dwithin&dist=300000",
        "/ds/ogc/conformance",
        "/ds/ogc/collections/Feature/items?properties=*&limit=100",
        "/ds/ogc/collections/Feature/items?properties=owner,secret&limit=100",
        "/ds/ogc/collections/Feature/items?f=jsonfg&limit=100",
        "/ds/ogc/collections/Feature/items?datetime=2026-03-01T00:00:00Z/..&limit=100",
        "/ds/ogc/collections/Feature/items?area=urn%3Ax%3Awip0&limit=100",
        "/ds/ogc/collections/Feature/items?area=layer%3ASecret&rel=dwithin&dist=200000&limit=100",
        "/ds/ogc/collections/Feature/items?bbox=200000,200000,800000,800000&bbox-crs=http%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FEPSG%2F0%2F3857&crs=http%3A%2F%2Fwww.opengis.net%2Fdef%2Fcrs%2FEPSG%2F0%2F3857&limit=100",
        "/ds/ogc/collections/Feature/items?filter-lang=cql2-json&filter=%7B%22op%22%3A%22isNull%22%2C%22args%22%3A%5B%7B%22property%22%3A%22owner%22%7D%5D%7D&limit=100",
        "/ds/ogc/collections/Feature/items/urn%3Ax%3Arel1?properties=*",
        "/ds/ogc/collections/Feature/items/urn%3Ax%3Awip1?f=html",
        "/ds/ogc/collections/Person/items?limit=100",
        "/ds/ogc/collections/Secret/items?properties=*&limit=100",
        "/ds/api/openapi.yaml",
        "/ds/api/v1/Feature?limit=100&f=json",
        "/ds/api/v1/Feature?limit=100&f=geojson",
        "/ds/api/v1/Feature?limit=100&f=csv",
        "/ds/api/v1/Feature?limit=100&f=jsonld",
        "/ds/api/v1/Feature?bbox=2,2,7,7&limit=100",
        "/ds/api/v1/Feature?owner=urn%3Ax%3Ap1",
        "/ds/api/v1/Feature?limit=3&offset=2",
        "/ds/api/v1/Feature/urn%3Ax%3Arel1?f=json",
        "/ds/api/v1/Secret/urn%3Ax%3Asec1",
        "/ds/api/v1/Person/urn%3Ax%3Ap1",
        "/ds/search/labels?q=la&limit=3",
        "/ds/tiles/style.json",
    ]
    .map(str::to_owned)
    .to_vec();
    // The features of the numbers that a generalised tile gives them: a hash of the IRI, so
    // anyone can work out the number of an IRI they guess.
    let numbers: Vec<String> = ["rel0", "rel1", "rel3", "wip0", "wip1", "dft0", "sec1", "p1"]
        .iter()
        .map(|id| format!("id={}", feature_number(&format!("urn:x:{id}"))))
        .collect();
    for collection in ["Feature", "Secret", "Person"] {
        paths.push(format!("/ds/tiles/iris/{collection}?{}", numbers.join("&")));
    }
    for m in [
        r#"{"class":"Feature","show":["owner","secret","day"],"sort":{"key":"n","desc":true}}"#,
        r#"{"class":"Feature","where":[{"key":"owner","op":"is","value":"urn:x:p1"}],"show":["owner"]}"#,
        r#"{"class":"Feature","where":[{"key":"day","op":"from","value":"2026-03-01"}],"show":["day"]}"#,
        r#"{"class":"Feature","where":[{"key":"n","op":"between","value":"1 5"}]}"#,
        r#"{"class":"Feature","q":"hidden"}"#,
        r#"{"class":"Feature","ids":["urn:x:rel1","urn:x:wip0","urn:x:sec1","urn:x:p1"],"show":["label"]}"#,
        r#"{"class":"Feature","area":{"geometry":"urn:x:wip0","rel":"dwithin","dist":500000},"sort":{"distance":"area"}}"#,
        r#"{"class":"Feature","near":{"class":"Secret","dist":500000},"sort":{"distance":"near"}}"#,
    ] {
        let m = encode(m);
        paths.push(format!("/ds/search/results?limit=1000&m={m}"));
        paths.push(format!("/ds/search/results?limit=1000&f=csv&m={m}"));
        paths.push(format!("/ds/search/values?key=n&buckets=5&m={m}"));
        paths.push(format!("/ds/search/values?key=owner&limit=100&m={m}"));
        paths.push(format!("/ds/search/values?key=label&limit=100&q=hid&m={m}"));
        paths.push(format!("/ds/search/values?key=kind&at=0&limit=100&m={m}"));
    }
    for q in [
        "{ features(first: 100, q: \"hidden\") { nodes { id owner { id name } day status } } }",
        "{ features(first: 100, filter: {owner: \"urn:x:p1\"}) { nodes { id } } }",
        "{ secrets(first: 100) { nodes { id label hasGeometry } } }",
        "{ person(id: \"urn:x:p1\") { id name } }",
    ] {
        paths.push(format!("/ds/graphql?query={}", encode(q)));
    }
    paths
}

/// The number of a feature in a generalised tile, as the server works it out: 40 bits of the
/// FNV-1a hash of its IRI.
fn feature_number(iri: &str) -> u64 {
    let hash = iri.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    hash & 0xff_ffff_ffff
}

/// Asks the server at `base` for the OGC API's collections until each has its extent. They are
/// made on a thread, and an answer comes without those that take longer than a moment: one
/// server of a pair would then have an extent that the other lacks (#1651).
fn wait_for_extents(base: &str) {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let (status, _, body) = ask(base, "GET", "/ds/ogc/collections?f=json", None);
        assert_eq!(status, 200, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        let collections = answer["collections"].as_array().unwrap();
        if collections.iter().all(|c| c["extent"].is_object()) {
            return;
        }
        assert!(Instant::now() < until, "no extents after a minute: {body}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Asks both servers of `pair` everything, twice, and fails with the answers that differ.
fn compare(pair: &Pair) {
    let shortcuts = pair.engine.view_shortcuts_taken();
    let mut differ = Vec::new();
    let mut check = |what: String, a: Answer, b: Answer| {
        let (ha, hb) = (normal(&pair.a, &a.1), normal(&pair.b, &b.1));
        let (na, nb) = (normal(&pair.a, &a.2), normal(&pair.b, &b.2));
        if a.0 != b.0 || ha != hb || na != nb {
            // 400 characters from a little before the first difference.
            let from = na
                .chars()
                .zip(nb.chars())
                .take_while(|(x, y)| x == y)
                .count()
                .saturating_sub(100);
            let cut = |s: &str| s.chars().skip(from).take(400).collect::<String>();
            differ.push(format!(
                "{what}\n  with what is hidden: {} {ha} {}\n  without:             {} {hb} {}",
                a.0,
                cut(&na),
                b.0,
                cut(&nb)
            ));
        }
    };
    // The map's text searches made first by a reader of every graph, in the first server,
    // where the features they find are kept for the next requests (#935).
    for path in paths()
        .iter()
        .filter(|p| p.contains("q=") || p.contains("measure="))
    {
        let r = ureq::get(&format!("{}{path}", pair.a))
            .set("X-API-Key", "e")
            .call();
        if let Err(ureq::Error::Transport(e)) = r {
            panic!("{path}: {e}");
        }
    }
    wait_for_extents(&pair.a);
    wait_for_extents(&pair.b);
    // Twice: the second time from the caches.
    let mut answered = 0;
    for _ in 0..2 {
        for path in paths() {
            let a = ask(&pair.a, "GET", &path, None);
            let b = ask(&pair.b, "GET", &path, None);
            answered += usize::from(a.0 == 200);
            check(path, a, b);
        }
        // A query sent in the body, as the protocol's POST forms do.
        for q in QUERIES.iter().take(12) {
            let query = format!("{Q}{q}");
            for path in ["/ds/query", "/repositories/ds"] {
                let send = |base: &str| {
                    ask(
                        base,
                        "POST",
                        path,
                        Some(("application/sparql-query", &query)),
                    )
                };
                check(format!("POST {path} {q}"), send(&pair.a), send(&pair.b));
            }
        }
        // The `GRAPH` queries with each executor, of both servers, and of the first server
        // with both: the evaluator is the oracle of the id executor and its shortcuts.
        for q in GRAPH_QUERIES {
            let send = |base: &str, executor: &str| {
                let query = format!("#pragma tt.executor {executor}\n{Q}{q}");
                ask(
                    base,
                    "POST",
                    "/ds/query",
                    Some(("application/sparql-query", &query)),
                )
            };
            let (ids, evaluator) = (send(&pair.a, "ids"), send(&pair.a, "spareval"));
            assert_eq!(ids.0, 200, "{q}: {}", ids.2);
            check(
                format!("ids against the evaluator: {q}"),
                ids.clone(),
                evaluator.clone(),
            );
            check(format!("ids: {q}"), ids, send(&pair.b, "ids"));
            check(
                format!("evaluator: {q}"),
                evaluator,
                send(&pair.b, "spareval"),
            );
        }
        // `search/similar` with its parameters as a form, as the Search page sends them: a
        // reader of some graphs is answered as by the GET, and a hidden resource finds nothing.
        for form in [
            "property=urn:x:emb&vector=%5B1,0%5D&k=3",
            "property=urn:x:emb&iri=urn:x:rel0&k=2",
            "property=urn:x:emb&iri=urn:x:sec1",
        ] {
            let send = |base: &str| {
                ask(
                    base,
                    "POST",
                    "/ds/search/similar",
                    Some(("application/x-www-form-urlencoded", form)),
                )
            };
            let (a, b) = (send(&pair.a), send(&pair.b));
            assert_eq!(a.0, 200, "POST search/similar {form}: {}", a.2);
            if form.ends_with("sec1") {
                assert!(a.2.contains(r#""results":[]"#), "{}", a.2);
            }
            check(format!("POST search/similar {form}"), a, b);
        }
    }
    // Most requests are answered (not refused), so the comparison says something. Some name what
    // is hidden, and are answered as those for something that does not exist.
    let least = if pair.reads_release {
        paths().len() * 4 / 3
    } else {
        paths().len()
    };
    assert!(answered > least, "{answered} answered");
    // Workspace samples, of a class in both and of one only in the hidden graphs.
    let workspace = |base: &str| {
        let (_, _, made) = ask(
            base,
            "POST",
            "/$/workspaces",
            Some(("application/json", "{}")),
        );
        serde_json::from_str::<Value>(&made).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let (wa, wb) = (workspace(&pair.a), workspace(&pair.b));
    for classes in [
        r#"["urn:x:Feature"]"#,
        r#"["urn:x:Secret", "urn:x:Person"]"#,
    ] {
        for hops in [1, 3] {
            let body = format!(
                r#"{{"dataset": "ds", "classes": {classes}, "hops": {hops}, "perNode": 3}}"#
            );
            let sample = |base: &str, ws: &str| {
                let reply = ask(
                    base,
                    "POST",
                    &format!("/$/workspaces/{ws}/sample"),
                    Some(("application/json", &body)),
                );
                let file = ask(
                    base,
                    "GET",
                    &format!("/$/workspaces/{ws}/files/data/sample-ds.nt"),
                    None,
                );
                // The workspace's id differs between the servers; nothing else should.
                let text = reply.2.replace(ws, "WS");
                (
                    reply.0,
                    file.1,
                    format!("{}\n{}", normal(base, &text), file.2),
                )
            };
            check(
                format!("sample {classes} hops={hops}"),
                sample(&pair.a, &wa),
                sample(&pair.b, &wb),
            );
        }
    }
    let overlay = |base: &str, ws: &str| {
        ask(
            base,
            "POST",
            &format!("/$/workspaces/{ws}/overlay"),
            Some(("application/json", r#"{"dataset": "ds"}"#)),
        )
    };
    check(
        "overlay".to_owned(),
        overlay(&pair.a, &wa),
        overlay(&pair.b, &wb),
    );
    // The Model Context Protocol endpoint (#153): its tools query, describe and search.
    for call in [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"sparql_query","arguments":{"query":"SELECT ?g ?s ?p ?o { GRAPH ?g { ?s ?p ?o } } ORDER BY ?g ?s ?p ?o"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"sparql_query","arguments":{"query":"SELECT ?g (COUNT(*) AS ?n) { GRAPH ?g { ?s ?p ?o } } GROUP BY ?g ORDER BY ?g"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"describe","arguments":{"iri":"urn:x:rel1"}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"describe","arguments":{"iri":"urn:x:p1"}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"search","arguments":{"text":"label"}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search","arguments":{"text":"geheim"}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"list_shapes","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"list_datasets","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"dataset_summary","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"example_queries","arguments":{}}}"#,
    ] {
        // A tool's answer is JSON in a string: unpacked, so that its blank nodes are numbered.
        let send = |base: &str| {
            let (status, head, text) =
                ask(base, "POST", "/ds/mcp", Some(("application/json", call)));
            let mut json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if let Some(Value::String(inner)) = json.pointer_mut("/result/content/0/text")
                && let Ok(parsed) = serde_json::from_str::<Value>(inner)
            {
                *json.pointer_mut("/result/content/0/text").unwrap() = parsed;
            }
            (
                status,
                head,
                if json.is_null() {
                    text
                } else {
                    json.to_string()
                },
            )
        };
        let (a, b) = (send(&pair.a), send(&pair.b));
        if call.contains("ORDER BY ?g ?s ?p ?o") && pair.reads_release {
            assert!(
                a.0 == 200 && a.2.contains("urn:x:rel1"),
                "{call}: {} {}",
                a.0,
                a.2
            );
        }
        check(format!("POST /ds/mcp {call}"), a, b);
    }
    // The SHACL service: shapes validated against a graph, the default one or the union.
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <urn:x:> . \
        ex:S a sh:NodeShape ; sh:targetClass ex:Feature ; sh:property [ sh:path ex:secret ; sh:maxCount 0 ] , \
        [ sh:path ex:owner ; sh:maxCount 0 ] .";
    for graph in ["", "?graph=urn:release", "?graph=urn:wip", "?graph=union"] {
        let path = format!("/ds/shacl{graph}");
        let send = |base: &str| ask(base, "POST", &path, Some(("text/turtle", shapes)));
        check(format!("POST {path}"), send(&pair.a), send(&pair.b));
    }
    // Linked Data (#141): the dataset's own IRIs, one with hidden triples and one hidden.
    for path in [
        "/id/rel1",
        "/id/rel1.ttl",
        "/id/rel1.nt",
        "/id/sec",
        "/id/sec.ttl",
        "/id/none",
    ] {
        let send = |base: &str| ask_as(base, "GET", path, None, Some("data.example"));
        let (a, b) = (send(&pair.a), send(&pair.b));
        if path == "/id/rel1.ttl" && pair.reads_release {
            assert!(
                a.0 == 200 && a.2.contains("public"),
                "{path}: {} {}",
                a.0,
                a.2
            );
        }
        check(format!("Linked Data {path}"), a, b);
    }
    // The other routes of a dataset, the server and the RDF4J API. Most refuse the contractor,
    // who may read only some of the data, and must do so alike (#402).
    for (method, path, body) in [
        ("GET", "/", None),
        ("GET", "/ds", None),
        ("GET", "/ds/examples", None),
        ("GET", "/ds/data-shape", None),
        ("GET", "/ds/data-shape?shape=urn:x:none", None),
        (
            "POST",
            "/ds/update",
            Some((
                "application/sparql-update",
                "INSERT DATA { <urn:x:new> <urn:x:p> 1 }",
            )),
        ),
        (
            "POST",
            "/ds/patch",
            Some(("application/rdf-patch", "A <urn:x:new> <urn:x:p> \"1\" .")),
        ),
        ("GET", "/ds/import", None),
        (
            "POST",
            "/ds/import",
            Some(("text/turtle", "<urn:x:new> <urn:x:p> 1 .")),
        ),
        (
            "POST",
            "/ds/import/none/compare?graph=default",
            Some(("application/sparql-query", "CONSTRUCT WHERE { ?s ?p ?o }")),
        ),
        ("GET", "/$/ready", None),
        ("GET", "/$/role/ds", None),
        ("GET", "/$/status", None),
        ("GET", "/$/server", None),
        ("GET", "/$/license", None),
        ("GET", "/$/metrics", None),
        ("GET", "/$/limits", None),
        ("GET", "/$/limits/c", None),
        ("GET", "/$/logs", None),
        ("GET", "/$/tasks", None),
        ("GET", "/$/tasks/1", None),
        ("GET", "/$/stats", None),
        ("GET", "/$/backups-list", None),
        ("GET", "/$/access", None),
        ("GET", "/$/sso", None),
        ("GET", "/$/replication/ds/changes", None),
        ("GET", "/$/datasets/ds/shapes", None),
        ("GET", "/$/datasets/ds/validate", None),
        ("GET", "/$/datasets/ds/infer", None),
        // Whether a graph exists is not told to a caller who may not read it (#1709).
        ("GET", "/$/datasets/ds/validate?shapes=urn:wip", None),
        ("GET", "/$/datasets/ds/infer?shapes=urn:wip", None),
        (
            "GET",
            "/$/datasets/ds/validate?shapes=urn:release&graph=urn:wip",
            None,
        ),
        ("GET", "/$/validate/query?query=SELECT%20*%20%7B%7D", None),
        ("POST", "/$/datasets", None),
        ("POST", "/$/datasets/ds/swap", None),
        ("POST", "/$/datasets/ds/snapshot", None),
        ("POST", "/$/datasets/ds/entailment", None),
        ("POST", "/$/datasets/ds/empty-collections", None),
        ("POST", "/$/datasets/ds/generated-shapes", None),
        ("POST", "/$/datasets/ds/on-violation?onViolation=flag", None),
        ("GET", "/$/datasets/ds/upgrade", None),
        ("POST", "/$/datasets/ds/upgrade?dry=true", None),
        ("POST", "/$/backup/ds", None),
        ("POST", "/$/compact/ds", None),
        ("POST", "/$/sleep", None),
        ("POST", "/$/digest/ds", None),
        ("POST", "/$/diff/ds?to=ds", None),
        ("POST", "/$/backups/x/verify", None),
    ] {
        check(
            format!("{method} {path}"),
            ask(&pair.a, method, path, body),
            ask(&pair.b, method, path, body),
        );
    }
    // The workspace's own routes, after the sample above: what it holds came from what the
    // contractor reads, so every answer is the same.
    for (method, rest, body) in [
        ("GET", "", None),
        ("GET", "/history", None),
        ("GET", "/history/1", None),
        ("POST", "/pull", None),
        ("GET", "/files/", None),
        ("GET", "/validate", None),
        ("GET", "/infer", None),
        ("GET", "/reason", None),
        ("GET", "/reason/why", None),
        ("POST", "/check", None),
        ("GET", "/tests", None),
        ("GET", "/pipeline", None),
        ("GET", "/pipeline/export", None),
        ("GET", "/pipeline/blame", None),
        ("POST", "/pipeline/1/complete", None),
        (
            "POST",
            "/query",
            Some((
                "application/sparql-query",
                "SELECT ?s ?p ?o { ?s ?p ?o } ORDER BY ?s ?p ?o",
            )),
        ),
        (
            "POST",
            "/pipeline/1/query",
            Some(("application/sparql-query", "SELECT * { ?s ?p ?o }")),
        ),
    ] {
        let send = |base: &str, ws: &str| {
            let (status, head, text) =
                ask(base, method, &format!("/$/workspaces/{ws}{rest}"), body);
            // The workspaces' folders differ (ws-a, ws-b) too.
            let text = text
                .replace(ws, "WS")
                .replace("/ws-a/", "/ws/")
                .replace("/ws-b/", "/ws/");
            (status, head, text)
        };
        check(
            format!("{method} /$/workspaces/WS{rest}"),
            send(&pair.a, &wa),
            send(&pair.b, &wb),
        );
    }
    let list = |base: &str| ask(base, "GET", "/$/workspaces", None);
    let (la, lb) = (list(&pair.a), list(&pair.b));
    check(
        "GET /$/workspaces".to_owned(),
        (la.0, la.1, la.2.replace(&wa, "WS")),
        (lb.0, lb.1, lb.2.replace(&wb, "WS")),
    );
    // The shortcuts answered some of it: the comparison checks them, not only the evaluator.
    assert!(
        pair.engine.view_shortcuts_taken() > shortcuts,
        "no query was answered by the shortcuts"
    );
    assert!(
        differ.is_empty(),
        "{} answers tell what is hidden apart:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// Routes the leak suite does not ask, with the reason (#402). Every other route of
/// [`routes`] must be asked by [`compare`]: a new endpoint fails the suite until it is in one of
/// the two.
const EXEMPT: &[(&str, &str)] = &[
    ("/$/ping", "answers \"ok\", from no data"),
    (
        "/$/ui/**",
        "the web UI's own files, the same for every caller",
    ),
    (
        "/~/**",
        "the tools app's page, the same for every caller; a dataset the caller may not read \
         answers as an unknown one (tests/tools_app.rs)",
    ),
    ("/protocol", "the RDF4J protocol version, a constant"),
];

/// Fails, naming them, when routes of the server were not asked by the leak suite.
fn every_route_asked() {
    let asked = ASKED.lock().unwrap().clone();
    let asked: std::collections::BTreeSet<String> =
        asked.iter().filter_map(|p| route_of(p)).collect();
    let missing: Vec<String> = routes()
        .into_iter()
        .filter(|r| !asked.contains(r) && !EXEMPT.iter().any(|(e, _)| e == r))
        .collect();
    assert!(
        missing.is_empty(),
        "routes the leak suite does not ask: {}\n\
         Ask each in compare() in tests/leaks.rs, as a caller who may read only some of the data, \
         or exempt it in EXEMPT with the reason",
        missing.join(", ")
    );
    for (route, why) in EXEMPT {
        assert!(
            routes().iter().any(|r| r == route),
            "EXEMPT names no route: {route} ({why})"
        );
    }
}

/// The match arms of the routers that `routes.rs` lists: the source of the function, from
/// `marker` to its end, and the prefix of the paths it routes.
const ROUTERS: &[(&str, &str, &str)] = &[
    (
        include_str!("../src/admin.rs"),
        "pub(crate) fn route(",
        "/$/",
    ),
    (
        include_str!("../src/workspace.rs"),
        "\nfn serve(",
        "/$/workspaces/",
    ),
    (include_str!("../src/rdf4j.rs"), "pub(crate) fn route(", "/"),
];

/// The patterns of the top-level arms (`[\"datasets\", name, ..] if … =>`) of the function
/// at `marker` in `source`: a string is a segment, a name or `_` any one, `..` any rest, and
/// `x @ (\"a\" | \"b\")` both.
fn arms(source: &str, marker: &str, prefix: &str) -> Vec<String> {
    let start = source
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker:?}"));
    let open = start + source[start..].find('{').unwrap();
    let mut depth = 0;
    let mut end = open;
    for (i, c) in source[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = open + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for line in source[open..end].lines() {
        // The arms of the function's own `match`, not of a nested one.
        let Some(arm) = line.strip_prefix("        [") else {
            continue;
        };
        let Some((inside, after)) = arm.split_once(']') else {
            continue;
        };
        let after = after.trim_start();
        if !(after.starts_with("=>") || after.starts_with("if ")) {
            continue;
        }
        let mut paths = vec![Vec::<String>::new()];
        for part in inside.split(", ").filter(|p| !p.trim().is_empty()) {
            let options: Vec<String> = if part.contains("..") {
                vec!["**".to_owned()]
            } else if part.contains('"') {
                part.split('"')
                    .skip(1)
                    .step_by(2)
                    .map(str::to_owned)
                    .collect()
            } else {
                vec!["{}".to_owned()]
            };
            paths = paths
                .into_iter()
                .flat_map(|p| {
                    options
                        .iter()
                        .map(move |o| [p.clone(), vec![o.clone()]].concat())
                })
                .collect();
        }
        out.extend(
            paths
                .into_iter()
                .map(|p| format!("{prefix}{}", p.join("/"))),
        );
    }
    out
}

/// The routers of a dataset's trees, each one entry of the route table: the source, and the
/// function and the path below which it routes.
const TREES: &[(&str, &str, &str)] = &[
    (include_str!("../src/ogc.rs"), "\nfn answer(", "/ds/ogc"),
    (
        include_str!("../src/tiles.rs"),
        "\npub(crate) fn route(",
        "/ds/tiles",
    ),
    (
        include_str!("../src/rest.rs"),
        "\npub(crate) fn route(",
        "/ds/api",
    ),
];

/// Paths of the trees that the suite does not ask with everything else, with the reason.
const EXEMPT_BELOW: &[(&str, &str)] = &[
    (
        "/ds/tiles/version",
        "a hash of the store and its count of writes, which differ between any two servers",
    ),
    (
        "/ds/tiles/preview/{}/**",
        "the tiles above with shapes that an editor of the shapes is trying out",
    ),
];

/// Parameters the suite does not give, with the reason.
const EXEMPT_PARAMS: &[(&str, &str)] = &[
    ("timeout", "how long it may take"),
    ("lang", "which of the labels the caller may read"),
    (
        "preview",
        "shapes that an editor of the shapes is trying out",
    ),
    ("filter-crs", "how the numbers of `filter` are read"),
    ("v", "the version of the data a tile is asked by"),
];

/// The paths that the function at `marker` in `source` tells apart, as patterns below `prefix`: in
/// an arm (`["collections", id] =>`), a comparison (`rest == ["search"]`) or a binding
/// (`let ["iris", id] = rest`).
fn below(source: &str, marker: &str, prefix: &str) -> Vec<String> {
    let from = source.find(marker).expect("a router");
    let to = from + source[from..].find("\n}\n").expect("its end");
    let mut out = Vec::new();
    for line in source[from..to].lines().map(str::trim) {
        let patterns = if let Some((_, right)) = line.split_once("rest == ") {
            right
        } else if let Some((left, _)) = line.split_once(" = rest") {
            left
        } else if line.starts_with('[')
            && let Some((left, _)) = line.split_once("=>")
        {
            left
        } else {
            continue;
        };
        for pattern in patterns
            .split('[')
            .skip(1)
            .filter_map(|p| p.split(']').next())
        {
            let segments = pattern.split(',').map(str::trim).filter(|s| !s.is_empty());
            let path: Vec<&str> = segments
                .map(|s| match s.strip_prefix('"') {
                    Some(literal) => literal.trim_end_matches('"'),
                    None if s.ends_with("..") => "**",
                    None => "{}",
                })
                .collect();
            out.push(format!("{prefix}/{}", path.join("/")));
        }
    }
    out
}

/// A new path below a dataset's trees, or a new parameter of one, fails this test until the
/// suite asks it, as a new route does (enterprise #334).
#[test]
fn every_path_and_parameter_of_the_trees_is_asked() {
    let asked = paths();
    let mut missing = Vec::new();
    let mut found = 0;
    for (source, marker, prefix) in TREES {
        for pattern in below(source, marker, prefix) {
            found += 1;
            // The literal ones first: `collections/{}` does not stand for `collections`.
            let is_asked = asked.iter().any(|p| {
                let path = p.split('?').next().unwrap_or_default();
                tripletrail_server::routes::matches(&pattern, path)
            });
            if !is_asked && !EXEMPT_BELOW.iter().any(|(e, _)| *e == pattern) {
                missing.push(pattern);
            }
        }
    }
    assert!(found > 20, "only {found} paths found: has a router moved?");
    let sources = TREES.iter().map(|(s, ..)| *s).chain([
        include_str!("../src/tiles/features.rs"),
        include_str!("../src/rest/search.rs"),
    ]);
    let mut names = std::collections::BTreeSet::new();
    for source in sources {
        let source = source.split("\nmod tests {").next().unwrap_or_default();
        let after = |marker: &'static str| source.split(marker).skip(1);
        names.extend(after("params.get(\"").filter_map(|s| s.split('"').next()));
        for list in after("_PARAMS: &[&str] = &[") {
            let list = list.split("];").next().unwrap_or_default();
            names.extend(list.split('"').skip(1).step_by(2));
        }
    }
    assert!(
        names.len() > 25,
        "only {names:?}: are they read another way?"
    );
    for name in names {
        let given = [format!("?{name}="), format!("&{name}=")];
        if !asked.iter().any(|p| given.iter().any(|g| p.contains(g)))
            && !EXEMPT_PARAMS.iter().any(|(e, _)| *e == name)
        {
            missing.push(format!("?{name}="));
        }
    }
    assert!(
        missing.is_empty(),
        "paths and parameters that the leak suite does not ask: {}\n\
         Add each to paths() in tests/leaks.rs, or exempt it with the reason",
        missing.join(", ")
    );
}

#[test]
fn every_router_arm_is_in_the_route_table() {
    let table = routes();
    let mut found = 0;
    for (source, marker, prefix) in ROUTERS {
        for arm in arms(source, marker, prefix) {
            found += 1;
            // A route of the table, or a path below one (`/$/datasets/{}/shapes/**`).
            let path = arm.trim_end_matches("/**").trim_end_matches('/').to_owned();
            let path = if path.is_empty() {
                "/".to_owned()
            } else {
                path
            };
            // Segment by segment the same (`{}` only for `{}`), so that a new literal arm next
            // to a `{}` one, such as `[id, "new"]` beside `[id, service]`, is not taken for it.
            let same = |r: &String| {
                let want: Vec<&str> = r.split('/').filter(|s| !s.is_empty()).collect();
                let got: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
                match want.split_last() {
                    Some((&"**", head)) => got.len() >= head.len() && head == &got[..head.len()],
                    _ => want == got,
                }
            };
            assert!(
                table.iter().any(|r| r != "/**" && same(r)),
                "{arm} is routed but not in src/routes.rs: add it there and to the leak suite"
            );
        }
    }
    assert!(found > 50, "only {found} routes found: has a router moved?");
}

/// The servers of the graph grant tests: with and without the hidden graphs.
fn graph_grant(union_default_graph: bool, name: &str) -> Pair {
    start(
        name,
        GRAPH_GRANT,
        union_default_graph,
        &[release(), hidden()],
        &[release()],
    )
}

#[test]
fn a_graph_grant_hides_the_other_graphs() {
    compare(&graph_grant(false, "named"));
    every_route_asked();
}

#[test]
fn a_graph_grant_hides_the_other_graphs_under_a_union_default_graph() {
    compare(&graph_grant(true, "union"));
}

/// A contractor's policy granting `graphs` by `grant` (`sg:readGraph` or `sg:writeGraph`).
fn grant(grant: &str, graphs: &str) -> String {
    format!(
        "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
         @prefix ex: <https://example.org/policies/> .
         ex:C a sg:Policy ; sg:group \"contractor\" ; sg:{grant} {graphs} ."
    )
}

/// The servers of a grant of the default graph (`default`) and of `urn:release` (`release`):
/// the first holds the default graph, `urn:release` and `urn:wip`, the readable ones loaded
/// first; the second the readable ones only.
fn graphs_granted(
    policy: &str,
    default: bool,
    release_graph: bool,
    union_default_graph: bool,
    name: &str,
) -> Pair {
    let mut readable = Vec::new();
    let mut other = Vec::new();
    for (doc, granted) in [(default_graph(), default), (release(), release_graph)] {
        if granted { &mut readable } else { &mut other }.push(doc);
    }
    other.push(wip());
    let all = [readable.clone(), other].concat();
    let mut pair = start(name, policy, union_default_graph, &all, &readable);
    pair.reads_release = release_graph;
    pair
}

/// Grants that leave the named graphs, or some of them, unreadable (enterprise #116): the
/// default graph only, granted to read and to write, and the default graph with `urn:release`.
/// The default graph is `<urn:x-arq:DefaultGraph>` in a policy.
fn grant_cases(union_default_graph: bool) {
    let union = if union_default_graph { "-union" } else { "" };
    let cases = [
        (
            grant("readGraph", "<urn:x-arq:DefaultGraph>"),
            true,
            false,
            "default-read",
        ),
        (
            grant("writeGraph", "<urn:x-arq:DefaultGraph>"),
            true,
            false,
            "default-write",
        ),
        (
            grant("readGraph", "<urn:x-arq:DefaultGraph>, <urn:release>"),
            true,
            true,
            "default-release",
        ),
    ];
    // Every case, then the ones that failed (each with its answers above).
    let mut failed = Vec::new();
    for (policy, default, release_graph, name) in cases {
        let name = format!("{name}{union}");
        let pair = graphs_granted(&policy, default, release_graph, union_default_graph, &name);
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compare(&pair))).is_err() {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

#[test]
fn a_grant_of_the_default_graph_hides_the_named_graphs() {
    grant_cases(false);
}

#[test]
fn a_grant_of_the_default_graph_hides_the_named_graphs_under_a_union_default_graph() {
    grant_cases(true);
}

/// Row rules (#202, enterprise #9): the contractor reads every graph, but `sg:visibleIf` hides
/// the draft features, the people without clearance and the unapproved secrets (with the
/// references to them), and `sg:hideProperties` the secret properties of features and notes
/// everywhere. The second server has the same policy and holds only what it lets the
/// contractor see, so it hides nothing.
#[cfg(feature = "enterprise")]
const ROW_RULES: &str = "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
     @prefix sh: <http://www.w3.org/ns/shacl#> .
     @prefix pol: <https://example.org/policies/> .
     @prefix ex: <urn:x:> .
     pol:C a sg:Policy ; sg:group \"contractor\" ; sg:readAllGraphs true ;
       sg:visibleIf ex:Released, ex:Cleared, ex:Approved ; sg:hideProperties ex:NoSecrets, ex:NoNotes .
     ex:Released a sh:NodeShape ; sh:targetClass ex:Feature ;
       sh:property [ sh:path ex:status ; sh:maxCount 0 ] .
     ex:Cleared a sh:NodeShape ; sh:targetClass ex:Person ;
       sh:property [ sh:path ex:clearance ; sh:hasValue \"public\" ] .
     ex:Approved a sh:NodeShape ; sh:targetClass ex:Secret ;
       sh:property [ sh:path ex:approved ; sh:minCount 1 ] .
     ex:NoSecrets a sh:NodeShape ; sh:targetClass ex:Feature ;
       sh:property [ sh:path ex:secret ] , [ sh:path ex:hiddenprop ] .
     ex:NoNotes a sh:NodeShape ; sh:property [ sh:path ex:note ] .";

/// What the row rules let the contractor see beyond the release graph's own data: the
/// geometries of the draft features and of the secret, and a cleared person. Loaded before
/// [`row_hidden`], so that its terms get the same ids in both servers.
#[cfg(feature = "enterprise")]
fn row_visible() -> String {
    let geometries: String = features("wip", 30, "")
        .lines()
        .map(|line| format!("ex:{}\n", line.split_once(" . ex:").unwrap().1))
        .collect();
    format!(
        "{PREFIXES}<urn:release> {{\n{geometries}\
         ex:sec1g geo:asWKT \"POINT(1 1)\"^^geo:wktLiteral .\n\
         ex:p2 a ex:Person ; ex:clearance \"public\" ; ex:name \"Public Person\" .\n\
         ex:rel3 ex:owner ex:p2 .\n}}\n"
    )
}

/// What the row rules hide, in the release graph: draft features (with
/// labels, vectors and owners), secret and hidden properties of released features, notes, a
/// person without clearance (named and blank) and an unapproved secret, with references to
/// them from released features; and `urn:wip`, which holds only draft features.
#[cfg(feature = "enterprise")]
fn row_hidden() -> String {
    // The features without their geometries, which the rules do not hide.
    let drafts = |tag: &str, n: usize, extra: &str| -> String {
        features(tag, n, extra)
            .lines()
            .map(|line| format!("{} .\n", line.split_once(" . ex:").unwrap().0))
            .collect()
    };
    format!(
        "{PREFIXES}<urn:release> {{\n{}\
         ex:wip0 rdfs:label \"Hidden label kind\" .\n\
         ex:wip1 ex:emb \"[1, 0.1]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         ex:rel1 ex:secret \"about-rel1\" ; ex:hiddenprop \"hp\" ; ex:note \"geheim\"@nl .\n\
         ex:p2 ex:note \"a note\" .\n\
         ex:rel2 ex:owner ex:p1 . ex:p1 a ex:Person ; ex:name \"Secret Person\" ; rdfs:label \"Hidden label\" .\n\
         ex:rel3 ex:owner [ a ex:Person ; ex:name \"hidden blank\" ] .\n\
         ex:sec1 a ex:Secret ; geo:hasGeometry ex:sec1g ;\
           ex:emb \"[1, 0]\"^^<http://w3id.org/tripletrail/fn#vector> .\n\
         ex:rel0 ex:part ex:sec1 .\n\
         ex:sec2 a ex:Secret ; geo:asWKT \"POINT(not a secret\"^^geo:wktLiteral ;\
           ex:n \"not-a-secret-number\"^^xsd:integer .\n}}\n\
         <urn:wip> {{\n{}}}\n",
        drafts(
            "wip",
            30,
            " ex:status \"draft\" ; ex:hiddenprop \"hp\" ; ex:owner ex:p1 ;"
        ),
        drafts("drf", 5, " ex:status \"draft\" ;"),
    )
}

/// The servers of the row rule tests: with and without what the rules hide.
#[cfg(feature = "enterprise")]
fn row_rules(union_default_graph: bool, name: &str) -> Pair {
    start(
        name,
        ROW_RULES,
        union_default_graph,
        &[release(), row_visible(), row_hidden()],
        &[release(), row_visible()],
    )
}

#[cfg(feature = "enterprise")]
#[test]
fn row_rules_hide_rows_from_every_reader() {
    compare(&row_rules(false, "rows"));
}

/// The same under a union default graph, where the queries without `GRAPH` see the rows too.
#[cfg(feature = "enterprise")]
#[test]
fn row_rules_hide_rows_from_every_reader_under_a_union_default_graph() {
    compare(&row_rules(true, "rows-union"));
}

/// What the resources and properties of the row rule tests are to each other, in both servers:
/// with it, the entailment of [`row_hidden`] has triples between what the contractor sees.
#[cfg(feature = "enterprise")]
fn row_schema() -> String {
    format!(
        "{PREFIXES}@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<urn:release> {{\n\
         ex:hiddenprop rdfs:subPropertyOf ex:contact . ex:secret rdfs:subPropertyOf ex:contact .\n\
         ex:owner rdfs:range ex:Owner . ex:part a owl:TransitiveProperty .\n}}\n"
    )
}

/// The contractor's answers on a dataset that keeps an entailment, in the usual graph and in
/// another: the same as where only what it is allowed was entailed.
#[cfg(feature = "enterprise")]
fn row_rules_entailed(regime: Regime, graph: &str, union_default_graph: bool, name: &str) {
    let more =
        format!("{PREFIXES}<urn:release> {{ ex:sec1 ex:part ex:rel4 ; ex:owner ex:rel5 . }}\n");
    compare(&start_entailed(
        name,
        ROW_RULES,
        union_default_graph,
        &[release(), row_visible(), row_schema(), row_hidden(), more],
        &[release(), row_visible(), row_schema()],
        Some((graph, regime)),
    ));
}

#[cfg(feature = "enterprise")]
#[test]
fn row_rules_read_the_data_beside_a_kept_rdfs_entailment() {
    row_rules_entailed(Regime::Rdfs, "urn:tripletrail:inferred", false, "rows-rdfs");
}

#[cfg(feature = "enterprise")]
#[test]
fn row_rules_read_the_data_beside_a_kept_owl_entailment_under_a_union_default_graph() {
    row_rules_entailed(Regime::OwlRl, "urn:x:entailed", true, "rows-owl-union");
}

/// The `Cache-Control` of a tile answer to `path` on `base` with API key `key` (none:
/// anonymous).
fn tile_cache_control(base: &str, path: &str, key: Option<&str>) -> String {
    let mut request = ureq::get(&format!("{base}{path}"));
    if let Some(key) = key {
        request = request.set("X-API-Key", key);
    }
    let r = request.call().unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(r.status(), 200, "{path}");
    r.header("Cache-Control").unwrap_or_default().to_owned()
}

/// The tile version of `ds` on `base`, asked with `key`.
fn tile_version(base: &str, key: &str) -> String {
    let r = ureq::get(&format!("{base}/ds/tiles/version"))
        .set("X-API-Key", key)
        .call()
        .unwrap();
    let body: Value = serde_json::from_str(&r.into_string().unwrap()).unwrap();
    body["tileVersion"].as_str().unwrap().to_owned()
}

/// Tiles a browser or a shared cache may keep without asking again (#869, DR 0014): only those
/// asked with the current tile version by a caller who reads everything, `public` for an
/// anonymous one and `private` for one signed in; a caller limited to some graphs never gets
/// one, nor does anyone after a reload limits anonymous access.
#[test]
fn only_tiles_of_callers_who_read_everything_are_kept_by_caches() {
    let dir = tripletrail_testdir::tempdir("leaks-tile-cache");
    let policies = |anonymous_reads_all: bool| {
        let anonymous = if anonymous_reads_all {
            "sg:readAllGraphs true"
        } else {
            "sg:readGraph <urn:release>"
        };
        format!(
            "@prefix sg: <https://matdata.eu/ns/sparql-guard#> .
             @prefix ex: <https://example.org/policies/> .
             ex:C a sg:Policy ; sg:group \"contractor\" ; sg:readGraph <urn:release> .
             ex:E a sg:Policy ; sg:group \"everyone\" ; sg:readAllGraphs true .
             ex:A a sg:Policy ; sg:agent sg:Anyone ; {anonymous} ."
        )
    };
    std::fs::write(dir.join("ds.ttl"), policies(true)).unwrap();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"anonymous": true, "apiKeys": [{{"sha256": "{}", "agent": "https://example.org/people/c", "groups": ["contractor"]}},
                                       {{"sha256": "{}", "agent": "https://example.org/people/e", "groups": ["everyone"]}}]}},
                "datasets": {{"ds": {{"policies": ["ds.ttl"]}}}}}}"#,
            to_hex(&sha256(b"c")),
            to_hex(&sha256(b"e"))
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    for trig in [release(), hidden()] {
        engine.load(RdfFormat::TriG, trig.as_bytes()).unwrap();
    }
    let server = Server::bind(
        "127.0.0.1:0",
        [("ds".to_owned(), engine)],
        Options {
            threads: 2,
            auth_config: Some(dir.join("guard.json")),
            ..Options::default()
        },
    )
    .unwrap();
    let base = format!("http://{}", server.address());
    server.spawn();
    // Anyone reads every graph, the contractor too, until the reload below.
    let token = tile_version(&base, "e");
    let tile = |v: &str| format!("/ds/tiles/all/0/0/0.mvt?v={v}");
    // Anonymous, reading everything: shared caches may keep it.
    assert_eq!(
        tile_cache_control(&base, &tile(&token), None),
        "public, max-age=3600, immutable"
    );
    // Signed in, reading everything: the browser alone.
    assert_eq!(
        tile_cache_control(&base, &tile(&token), Some("e")),
        "private, max-age=3600, immutable"
    );
    // Without a version, or with another one, asked again each time.
    assert_eq!(
        tile_cache_control(&base, "/ds/tiles/all/0/0/0.mvt", None),
        "no-cache"
    );
    assert_eq!(
        tile_cache_control(&base, &tile("0123456789abcdef"), None),
        "no-cache"
    );
    // A reload that limits anonymous callers (and the contractor) to the release graph gives
    // a new version at once (within the configuration's check, a second): the old one's tiles
    // are no longer kept.
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(dir.join("ds.ttl"), policies(false)).unwrap();
    let mut new = token.clone();
    for _ in 0..50 {
        new = tile_version(&base, "e");
        if new != token {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_ne!(new, token, "no new tile version after the reload");
    assert_eq!(
        tile_cache_control(&base, &tile(&token), None),
        "private, no-cache"
    );
    // Limited to some graphs: asked again each time, never kept by a shared cache, with the
    // current version or without.
    assert_eq!(tile_version(&base, "c"), new);
    for path in [tile(&new), "/ds/tiles/all/0/0/0.mvt".to_owned()] {
        assert_eq!(tile_cache_control(&base, &path, None), "private, no-cache");
        let control = tile_cache_control(&base, &path, Some("c"));
        assert_eq!(control, "private, no-cache", "{path}");
    }
    // Those who read everything are kept again, with the new version only.
    assert_eq!(
        tile_cache_control(&base, &tile(&new), Some("e")),
        "private, max-age=3600, immutable"
    );
    assert_eq!(
        tile_cache_control(&base, &tile(&token), Some("e")),
        "no-cache"
    );
}
