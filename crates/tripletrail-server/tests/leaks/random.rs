//! The leak suite on random data and random policies (enterprise #334). For a seed: a small
//! network with resources, links, labels, geometries and blank nodes over the default graph
//! and two named graphs, and for two callers a policy each (graph grants and, in the
//! enterprise build, row rules). One server holds everything, and for each caller another
//! holds only what that caller may see, worked out here from the policy, without the engine.
//! Every way of reading must answer the same, the callers asked in turn so that one never
//! gets what was kept for the other, and again after a write.
//!
//! `LEAKS_SEEDS=1..200` runs those seeds with every request, instead of the few that CI runs with
//! a part of the requests.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tripletrail::Replace;
use tripletrail::oxigraph::io::RdfParser;
use tripletrail::oxigraph::model as rdf;

/// A small generator: the same numbers for a seed everywhere.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// True in `percent` of the cases.
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn pick<'a, T: ?Sized>(&mut self, of: &[&'a T]) -> &'a T {
        of[self.below(of.len())]
    }
}

/// A quad, its terms as Turtle with [`PREFIXES`]; the graph is empty for the default graph.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Quad {
    g: &'static str,
    s: String,
    p: &'static str,
    o: String,
}

const GRAPHS: [&str; 3] = ["", "<urn:release>", "<urn:wip>"];
const FEATURES: [&str; 3] = ["rel", "wip", "dft"];

/// Random quads about `s`.
fn about(r: &mut Random, s: &str, class: &str, out: &mut Vec<Quad>) {
    let home = GRAPHS[r.below(3)];
    let mut put = |r: &mut Random, s: &str, p: &'static str, o: String| {
        // Mostly in one graph; some statements in another, or in two.
        let g = if r.chance(85) {
            home
        } else {
            GRAPHS[r.below(3)]
        };
        out.push(Quad {
            g,
            s: s.to_owned(),
            p,
            o: o.clone(),
        });
        if r.chance(8) {
            out.push(Quad {
                g: GRAPHS[r.below(3)],
                s: s.to_owned(),
                p,
                o,
            });
        }
    };
    let person = |r: &mut Random| format!("ex:p{}", r.below(5));
    let feature = |r: &mut Random| format!("ex:{}{}", r.pick(&FEATURES), r.below(9));
    const WORDS: [&str; 8] = [
        "label",
        "hidden",
        "secret",
        "geheim",
        "concealed",
        "kind",
        "one",
        "wip",
    ];
    let words = |r: &mut Random| format!("{} {}", r.pick(&WORDS), r.pick(&WORDS));
    if r.chance(95) {
        put(r, s, "a", class.to_owned());
    }
    if r.chance(50) {
        let label = format!("\"{}\"", words(r));
        put(r, s, "rdfs:label", label);
    }
    if r.chance(40) {
        let label = format!("\"{}\"{}", words(r), r.pick(&["", "@en", "@nl"]));
        put(r, s, "ex:label", label);
    }
    if r.chance(60) {
        let kind = format!("\"{}\"", r.pick(&FEATURES));
        put(r, s, "ex:kind", kind);
    }
    if r.chance(60) {
        let n = match r.below(12) {
            0 => "\"7.5\"^^xsd:decimal".to_owned(),
            _ => r.below(12).to_string(),
        };
        put(r, s, "ex:n", n);
    }
    if r.chance(40) {
        let status = format!("\"{}\"", r.pick(&["draft", "open", "public"]));
        put(r, s, "ex:status", status);
    }
    if r.chance(35) {
        let o = person(r);
        put(r, s, "ex:owner", o);
    }
    if r.chance(15) {
        let who = r.pick(&["c", "d"]);
        put(
            r,
            s,
            "ex:account",
            format!("<https://example.org/people/{who}>"),
        );
    }
    if r.chance(20) {
        put(r, s, "ex:secret", format!("\"about {s}\""));
    }
    if r.chance(20) {
        put(r, s, "ex:hiddenprop", "\"hp\"".to_owned());
    }
    if r.chance(20) {
        let day = format!("\"2026-0{}-15\"^^xsd:date", 1 + r.below(9));
        put(r, s, "ex:day", day);
    }
    if r.chance(25) {
        let o = feature(r);
        put(r, s, "ex:part", o);
    }
    if r.chance(20) {
        let o = feature(r);
        put(r, s, "geo:sfWithin", o);
    }
    if r.chance(12) {
        let b = format!("_:b{}", s.replace(|c: char| !c.is_ascii_alphanumeric(), ""));
        put(r, s, "ex:part", b.clone());
        let name = format!("\"{} blank\"", r.pick(&WORDS));
        put(r, &b, "ex:name", name);
        if r.chance(40) {
            put(r, &b, "a", "ex:Person".to_owned());
        }
    }
    if r.chance(20) {
        let v = format!("\"[{}, {}]\"^^tt:vector", r.below(5), 1 + r.below(5));
        put(r, s, "ex:emb", v);
    }
    if class == "ex:Person" || r.chance(10) {
        let name = format!("\"{}\"", words(r));
        put(r, s, "ex:name", name);
    }
    if r.chance(if class == "ex:Person" { 10 } else { 70 }) {
        let (x, y) = (r.below(95) as f64 / 10.0, r.below(85) as f64 / 10.0);
        let wkt = match r.below(3) {
            0 => format!("POINT({x} {y})"),
            1 => format!("LINESTRING({x} {y}, {} {})", x + 1.0, y + 0.5),
            _ => format!(
                "POLYGON(({x} {y}, {} {y}, {} {}, {x} {y}))",
                x + 1.0,
                x + 1.0,
                y + 1.0
            ),
        };
        let wkt = format!("\"{wkt}\"^^geo:wktLiteral");
        if r.chance(80) {
            let g = match s.strip_suffix('>') {
                Some(iri) => format!("{iri}g>"),
                None => format!("{s}g"),
            };
            put(r, s, "geo:hasGeometry", g.clone());
            put(r, &g, "geo:asWKT", wkt);
        } else {
            put(r, s, "geo:asWKT", wkt);
        }
    }
}

fn class_of(r: &mut Random, name: &str) -> &'static str {
    match name {
        n if n.starts_with("ex:p") => "ex:Person",
        n if n.starts_with("ex:sec") => "ex:Secret",
        _ if r.chance(10) => "ex:Secret",
        _ => "ex:Feature",
    }
}

fn resources() -> Vec<String> {
    let features = FEATURES
        .iter()
        .flat_map(|t| (0..9).map(move |i| format!("ex:{t}{i}")));
    let others = (0..5)
        .map(|i| format!("ex:p{i}"))
        .chain((0..4).map(|i| format!("ex:sec{i}")));
    let own = ["rel1", "sec"].map(|n| format!("<{LD}{n}>"));
    features.chain(others).chain(own).collect()
}

/// What relates the properties of [`data`] to others, where an entailment is kept: some of what it
/// entails names no resource or property that a rule may hide.
fn schema() -> impl Iterator<Item = Quad> {
    [
        ("ex:secret", "rdfs:subPropertyOf", "ex:contact"),
        ("ex:kind", "rdfs:subPropertyOf", "ex:contact"),
        ("ex:owner", "rdfs:range", "ex:Owner"),
        ("ex:part", "rdfs:range", "ex:Part"),
    ]
    .into_iter()
    .map(|(s, p, o)| Quad {
        g: GRAPHS[0],
        s: s.to_owned(),
        p,
        o: o.to_owned(),
    })
}

fn data(r: &mut Random) -> Vec<Quad> {
    let mut out = Vec::new();
    for s in resources() {
        if r.chance(90) {
            let class = class_of(r, &s);
            about(r, &s, class, &mut out);
        }
    }
    // About the vocabulary itself.
    for (s, p, o) in [
        ("ex:Feature", "rdfs:subClassOf", "ex:SecretBase"),
        ("ex:Secret", "rdfs:subClassOf", "ex:SecretBase"),
        ("ex:Feature", "rdfs:label", "\"Thing label\""),
        ("ex:kind", "rdfs:label", "\"Kind label\""),
        ("ex:secret", "rdfs:label", "\"Secret label\""),
    ] {
        if r.chance(50) {
            out.push(Quad {
                g: GRAPHS[r.below(3)],
                s: s.to_owned(),
                p,
                o: o.to_owned(),
            });
        }
    }
    distinct(out)
}

fn distinct(quads: Vec<Quad>) -> Vec<Quad> {
    let mut seen = BTreeSet::new();
    quads
        .into_iter()
        .filter(|q| seen.insert(q.clone()))
        .collect()
}

fn trig<'a>(quads: impl IntoIterator<Item = &'a Quad>) -> String {
    let mut out = format!("{PREFIXES}@prefix tt: <http://w3id.org/tripletrail/fn#> .\n");
    for q in quads {
        writeln!(out, "{}", nquad(q)).unwrap();
    }
    out
}

fn nquad(q: &Quad) -> String {
    match q.g {
        "" => format!("{} {} {} .", q.s, q.p, q.o),
        g => format!("{g} {{ {} {} {} }}", q.s, q.p, q.o),
    }
}

/// `quads` as the engine has them, the blank nodes with their labels.
fn parsed<'a>(quads: impl IntoIterator<Item = &'a Quad>) -> Vec<rdf::Quad> {
    let text = trig(quads);
    RdfParser::from_format(RdfFormat::TriG)
        .for_slice(text.as_bytes())
        .map(|q| q.unwrap_or_else(|e| panic!("{e}\n{text}")))
        .collect()
}

/// A test of a resource, as a shape has it and as [`Test::holds`] works it out.
#[derive(Clone, Debug, PartialEq)]
enum Test {
    HasValue(Vec<&'static str>, String),
    In(Vec<&'static str>, Vec<String>),
    Some(Vec<&'static str>),
    None(Vec<&'static str>),
    Agent(&'static str),
    Class(&'static str, &'static str),
    Or(Vec<Test>),
    Not(Box<Test>),
}

/// What a shape is about.
#[derive(Clone, Debug, PartialEq)]
enum Target {
    Class(&'static str),
    SubjectsOf(&'static str),
    ObjectsOf(&'static str),
    Everything,
}

#[derive(Clone, Debug, PartialEq)]
enum Rule {
    VisibleIf(Target, Vec<Test>),
    Hide(Target, Vec<&'static str>),
}

/// What a caller may read.
#[derive(Clone, Debug, PartialEq)]
struct Policy {
    /// `None`: every graph.
    graphs: Option<Vec<&'static str>>,
    rules: Vec<Rule>,
    /// Whether what refers to a hidden resource is hidden too.
    references: bool,
}

fn graph_iri(g: &str) -> &str {
    if g.is_empty() {
        "<urn:x-arq:DefaultGraph>"
    } else {
        g
    }
}

impl Policy {
    fn random(r: &mut Random, rows: bool) -> Self {
        let graphs = if r.chance(if rows { 60 } else { 0 }) {
            None
        } else {
            let mut some: Vec<&'static str> = GRAPHS.into_iter().filter(|_| r.chance(50)).collect();
            if some.is_empty() || some.len() == 3 {
                some = vec![GRAPHS[r.below(3)]];
            }
            Some(some)
        };
        let rules = if rows { 1 + r.below(3) } else { 0 };
        Self {
            graphs,
            rules: (0..rules).map(|_| Rule::random(r)).collect(),
            references: r.chance(80),
        }
    }

    /// The policy of `group`, its shapes named after it.
    fn turtle(&self, group: &str) -> String {
        let mut out = format!("pol:{group} a sg:Policy ; sg:group \"{group}\" ");
        match &self.graphs {
            None => out.push_str("; sg:readAllGraphs true "),
            Some(some) => {
                let some: Vec<&str> = some.iter().map(|g| graph_iri(g)).collect();
                write!(out, "; sg:readGraph {} ", some.join(", ")).unwrap();
            }
        }
        if !self.rules.is_empty() && !self.references {
            out.push_str("; sg:hideReferences false ");
        }
        let mut shapes = String::new();
        for (i, rule) in self.rules.iter().enumerate() {
            let id = format!("pol:{group}{i}");
            let (kind, target, body) = match rule {
                Rule::VisibleIf(target, tests) => {
                    let tests: Vec<String> = tests.iter().map(Test::turtle).collect();
                    ("visibleIf", target, tests.join(" ; "))
                }
                Rule::Hide(target, properties) => {
                    let some: Vec<String> = properties
                        .iter()
                        .map(|p| format!("[ sh:path {} ]", full(p)))
                        .collect();
                    (
                        "hideProperties",
                        target,
                        format!("sh:property {}", some.join(", ")),
                    )
                }
            };
            write!(out, "; sg:{kind} {id} ").unwrap();
            let target = match target {
                Target::Class(c) => format!("sh:targetClass {c} ; "),
                Target::SubjectsOf(p) => format!("sh:targetSubjectsOf {p} ; "),
                Target::ObjectsOf(p) => format!("sh:targetObjectsOf {p} ; "),
                Target::Everything => String::new(),
            };
            writeln!(shapes, "{id} a sh:NodeShape ; {target}{body} .").unwrap();
        }
        format!("{out}.\n{shapes}")
    }

    /// The quads of `all` that `agent` may see, in their order.
    fn view(&self, all: &[Quad], agent: &str) -> Vec<Quad> {
        let readable: Vec<Quad> = all
            .iter()
            .filter(|q| self.graphs.as_ref().is_none_or(|g| g.contains(&q.g)))
            .cloned()
            .collect();
        let data = Data(&readable);
        let mut hidden: BTreeSet<String> = BTreeSet::new();
        let mut without: BTreeSet<(String, &str)> = BTreeSet::new();
        let mut everywhere: BTreeSet<&str> = BTreeSet::new();
        for rule in &self.rules {
            match rule {
                Rule::VisibleIf(target, tests) => hidden.extend(
                    data.targets(target)
                        .into_iter()
                        .filter(|s| !tests.iter().all(|t| t.holds(&data, s, agent))),
                ),
                Rule::Hide(Target::Everything, properties) => everywhere.extend(properties),
                Rule::Hide(target, properties) => {
                    for s in data.targets(target) {
                        without.extend(properties.iter().map(|p| (s.clone(), *p)));
                    }
                }
            }
        }
        readable
            .iter()
            .filter(|q| {
                !hidden.contains(&q.s)
                    && !(self.references && hidden.contains(&q.o))
                    && !everywhere.contains(q.p)
                    && !without.contains(&(q.s.clone(), q.p))
            })
            .cloned()
            .collect()
    }
}

fn full(p: &str) -> &str {
    if p == "a" { "rdf:type" } else { p }
}

impl Rule {
    fn random(r: &mut Random) -> Self {
        let class = |r: &mut Random| {
            Target::Class(r.pick(&["ex:Feature", "ex:Person", "ex:Secret", "ex:SecretBase"]))
        };
        if r.chance(65) {
            let target = match r.below(10) {
                0 => Target::SubjectsOf(r.pick(&["ex:owner", "ex:status", "ex:secret"])),
                1 => Target::ObjectsOf(r.pick(&["ex:owner", "ex:part", "geo:hasGeometry"])),
                _ => class(r),
            };
            let tests = (0..1 + r.below(2)).map(|_| Test::random(r, 2)).collect();
            Self::VisibleIf(target, tests)
        } else {
            let target = if r.chance(40) {
                Target::Everything
            } else {
                class(r)
            };
            const SOME: [&str; 12] = [
                "ex:secret",
                "ex:hiddenprop",
                "ex:label",
                "rdfs:label",
                "ex:n",
                "ex:kind",
                "ex:owner",
                "ex:part",
                "geo:hasGeometry",
                "ex:emb",
                "ex:name",
                "a",
            ];
            let mut properties: Vec<&'static str> =
                (0..1 + r.below(3)).map(|_| r.pick(&SOME)).collect();
            properties.sort_unstable();
            properties.dedup();
            Self::Hide(target, properties)
        }
    }
}

impl Test {
    fn random(r: &mut Random, deep: usize) -> Self {
        const PATHS: [&[&str]; 6] = [
            &["ex:status"],
            &["ex:kind"],
            &["ex:owner"],
            &["ex:secret"],
            &["ex:part", "ex:kind"],
            &["ex:owner", "ex:status"],
        ];
        let path = PATHS[r.below(PATHS.len())].to_vec();
        let value = |r: &mut Random| {
            format!(
                "\"{}\"",
                match *path.last().unwrap() {
                    "ex:kind" => r.pick(&FEATURES),
                    _ => r.pick(&["draft", "open", "public"]),
                }
            )
        };
        match r.below(if deep > 0 { 10 } else { 7 }) {
            0 | 1 => {
                let v = value(r);
                Self::HasValue(path, v)
            }
            2 => {
                let v = vec![value(r), value(r)];
                Self::In(path, distinct_text(v))
            }
            3 => Self::Some(path),
            4 => Self::None(path),
            5 => Self::Agent("ex:account"),
            6 => Self::Class("ex:owner", "ex:Person"),
            7 | 8 => Self::Or((0..2).map(|_| Self::random(r, deep - 1)).collect()),
            _ => Self::Not(Box::new(Self::random(r, deep - 1))),
        }
    }

    fn turtle(&self) -> String {
        let property = |path: &[&str], rest: String| {
            let path = match path {
                [one] => (*one).to_owned(),
                more => format!("( {} )", more.join(" ")),
            };
            format!("sh:property [ sh:path {path} ; {rest} ]")
        };
        match self {
            Self::HasValue(p, v) => property(p, format!("sh:hasValue {v}")),
            Self::In(p, vs) => property(p, format!("sh:in ( {} )", vs.join(" "))),
            Self::Some(p) => property(p, "sh:minCount 1".to_owned()),
            Self::None(p) => property(p, "sh:maxCount 0".to_owned()),
            Self::Agent(p) => property(&[p], "sh:hasValue sg:requestingAgent".to_owned()),
            Self::Class(p, c) => property(&[p], format!("sh:class {c}")),
            Self::Or(tests) => {
                let tests: Vec<String> = tests
                    .iter()
                    .map(|t| format!("[ {} ]", t.turtle()))
                    .collect();
                format!("sh:or ( {} )", tests.join(" "))
            }
            Self::Not(t) => format!("sh:not [ {} ]", t.turtle()),
        }
    }

    fn holds(&self, data: &Data, s: &str, agent: &str) -> bool {
        match self {
            Self::HasValue(p, v) => data.values(s, p).contains(v),
            Self::In(p, vs) => data.values(s, p).iter().all(|v| vs.contains(v)),
            Self::Some(p) => !data.values(s, p).is_empty(),
            Self::None(p) => data.values(s, p).is_empty(),
            Self::Agent(p) => data.values(s, &[p]).contains(agent),
            Self::Class(p, c) => data.values(s, &[p]).iter().all(|v| data.is_a(v, c)),
            Self::Or(tests) => tests.iter().any(|t| t.holds(data, s, agent)),
            Self::Not(t) => !t.holds(data, s, agent),
        }
    }
}

fn distinct_text(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v.dedup();
    v
}

/// The quads a caller's shapes are judged over.
struct Data<'a>(&'a [Quad]);

impl Data<'_> {
    fn values(&self, s: &str, path: &[&str]) -> BTreeSet<String> {
        path.iter()
            .fold([s.to_owned()].into(), |at: BTreeSet<String>, p| {
                self.0
                    .iter()
                    .filter(|q| q.p == *p && at.contains(&q.s))
                    .map(|q| q.o.clone())
                    .collect()
            })
    }
    fn is_a(&self, s: &str, class: &str) -> bool {
        self.0.iter().any(|q| {
            q.s == s
                && q.p == "a"
                && (q.o == class || self.values(&q.o, &["rdfs:subClassOf"]).contains(class))
        })
    }
    fn targets(&self, target: &Target) -> BTreeSet<String> {
        let is_resource =
            |t: &String| !t.starts_with('"') && !t.starts_with(|c: char| c.is_ascii_digit());
        match target {
            Target::Class(c) => self
                .0
                .iter()
                .map(|q| &q.s)
                .filter(|s| self.is_a(s, c))
                .cloned()
                .collect(),
            Target::SubjectsOf(p) => self
                .0
                .iter()
                .filter(|q| q.p == *p)
                .map(|q| q.s.clone())
                .collect(),
            Target::ObjectsOf(p) => self
                .0
                .iter()
                .filter(|q| q.p == *p)
                .map(|q| q.o.clone())
                .filter(is_resource)
                .collect(),
            Target::Everything => self
                .0
                .iter()
                .flat_map(|q| [&q.s, &q.o])
                .filter(|t| is_resource(t))
                .cloned()
                .collect(),
        }
    }
}

/// The two callers: the API key, the group and the agent.
const CALLERS: [(&str, &str, &str); 2] = [
    ("c", "contractor", "<https://example.org/people/c>"),
    ("d", "second", "<https://example.org/people/d>"),
];

struct Running {
    base: String,
    engine: Engine,
    handle: Handle,
    serving: Option<std::thread::JoinHandle<()>>,
    _dir: tripletrail_testdir::TestDir,
}

/// Each seed starts four servers. One that is not stopped keeps its data, its indexes and its
/// threads until the process ends, and a night asks hundreds of seeds.
impl Drop for Running {
    fn drop(&mut self) {
        self.handle.stop();
        if let Some(serving) = self.serving.take() {
            let _ = serving.join();
        }
    }
}

/// A server with `quads` (loaded in their order) and `policies`; key `w` may write everything.
fn serve(
    name: &str,
    quads: &[Quad],
    policies: &str,
    union: bool,
    together: bool,
    entailment: Option<Regime>,
) -> Running {
    let dir = tripletrail_testdir::tempdir(&format!("leaks-random-{name}"));
    std::fs::write(
        dir.join("ds.ttl"),
        format!(
            "@prefix sg: <https://matdata.eu/ns/sparql-guard#> . @prefix sh: <http://www.w3.org/ns/shacl#> .
             @prefix pol: <https://example.org/policies/> . @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
             {PREFIXES}{policies}"
        ),
    )
    .unwrap();
    let keys: Vec<String> = CALLERS
        .iter()
        .chain([&("w", "tripletrail:admin", "<https://example.org/people/w>")])
        .map(|(key, group, agent)| {
            let group = if together && *key == "d" {
                CALLERS[0].1
            } else {
                group
            };
            format!(
                r#"{{"sha256": "{}", "agent": "{}", "groups": ["{group}"]}}"#,
                to_hex(&sha256(key.as_bytes())),
                agent.trim_matches(['<', '>'])
            )
        })
        .collect();
    std::fs::write(
        dir.join("guard.json"),
        format!(
            r#"{{"auth": {{"apiKeys": [{}]}}, "datasets": {{"ds": {{"policies": ["ds.ttl"]}}}}}}"#,
            keys.join(", ")
        ),
    )
    .unwrap();
    let engine = Engine::new_tripletrail();
    engine.write_quads(Replace::Nothing, parsed(quads)).unwrap();
    engine.set_union_default_graph(union);
    if let Some(regime) = entailment {
        let graph = rdf::NamedNode::new_unchecked(tripletrail::INFERRED_GRAPH);
        engine.set_entailment(Some(graph), regime).unwrap();
    }
    let kept = engine.clone();
    let mut options = Options {
        threads: 4,
        auth_config: Some(dir.join("guard.json")),
        functions: functions(),
        base_iris: vec![(LD.to_owned(), "ds".to_owned())],
        mcp: true,
        ..Options::default()
    };
    options.workspaces.dir = Some(dir.join("ws"));
    let server = Server::bind("127.0.0.1:0", [("ds".to_owned(), engine)], options)
        .unwrap_or_else(|e| panic!("{e}\n{policies}"));
    let base = format!("http://{}", server.address());
    let handle = server.handle();
    let serving = std::thread::spawn(move || server.run_until_stopped());
    Running {
        base,
        engine: kept,
        handle,
        serving: Some(serving),
        _dir: dir,
    }
}

/// A request: the method, the path, and the body with its media type.
type Request = (&'static str, String, Option<(&'static str, String)>);

/// The requests of the leak suite that read data.
fn requests() -> Vec<Request> {
    let mut all: Vec<Request> = paths().into_iter().map(|p| ("GET", p, None)).collect();
    for q in GRAPH_QUERIES {
        for executor in ["ids", "spareval"] {
            let query = format!("#pragma tt.executor {executor}\n{Q}{q}");
            all.push((
                "POST",
                "/ds/query".to_owned(),
                Some(("application/sparql-query", query)),
            ));
        }
    }
    let shapes = "@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix ex: <urn:x:> . \
        ex:S a sh:NodeShape ; sh:targetClass ex:Feature ; sh:property [ sh:path ex:secret ; sh:maxCount 0 ] , \
        [ sh:path ex:owner ; sh:maxCount 0 ] .";
    for graph in ["", "?graph=urn:release", "?graph=urn:wip", "?graph=union"] {
        all.push((
            "POST",
            format!("/ds/shacl{graph}"),
            Some(("text/turtle", shapes.to_owned())),
        ));
    }
    all
}

/// An answer of `base` to `request` with the API key `key`, ready to compare.
fn answer(base: &str, key: &str, (method, path, body): &Request) -> Answer {
    let body = body.as_ref().map(|(media, text)| (*media, text.as_str()));
    let (status, head, text) = ask_with(base, method, path, body, None, key);
    (status, normal(base, &head), normal(base, &text))
}

/// `text` with the members of its JSON arrays, its elements or its lines in an order of their
/// own: an index with more in it may come across the same things in another order.
fn unordered(text: &str) -> String {
    fn sort(v: &mut Value) {
        match v {
            Value::Object(o) => o.values_mut().for_each(sort),
            Value::Array(a) => {
                a.iter_mut().for_each(sort);
                a.sort_by_cached_key(Value::to_string);
            }
            // The SPARQL of an answer names what an index found.
            Value::String(s) if s.contains("VALUES") => {
                let mut words: Vec<&str> = s.split_whitespace().collect();
                words.sort_unstable();
                *s = words.join(" ");
            }
            _ => {}
        }
    }
    if let Ok(mut json) = serde_json::from_str::<Value>(text) {
        sort(&mut json);
        return json.to_string();
    }
    let text = text.replace("><", ">\n<");
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    lines.join("\n")
}

/// Whether `request` asks for some of many without saying which: a page in the order of the
/// spatial index, which depends on what else is in it.
fn any_of_many((_, path, _): &Request) -> bool {
    path.contains("/items?limit=5&offset=3")
}

fn same(got: &Answer, expected: &Answer) -> bool {
    got == expected
        || (got.0 == expected.0
            && got.1 == expected.1
            && unordered(&got.2) == unordered(&expected.2))
}

/// What `answer` says that neither `old` nor `new` does, nor `seen`: a value of its JSON, or a
/// line, or a text in a tile. An answer from just after a write may mix what the caller saw before it with what
/// it sees now, such as the places of the features before it and their names now, and count
/// over the two: the counts and boxes are left out, and only have to be right a moment
/// later. `seen` has the resources, literals and positions the caller could read before or can
/// now, and there is no `old` for a caller who gets nothing from before the write.
fn says_more(
    answer: &Answer,
    old: Option<&Answer>,
    new: &Answer,
    seen: &BTreeSet<String>,
) -> Option<String> {
    const COUNTS: [&str; 16] = [
        "stale",
        "count",
        "withValue",
        "features",
        "unlocated",
        "total",
        "km",
        "bbox",
        "query",
        "upTo",
        "more",
        "text",
        "numberMatched",
        "numberReturned",
        "lat",
        "lon",
    ];
    /// Each value with its key, and as [`value`] has it.
    fn leaves(v: &Value, key: &str, out: &mut BTreeMap<String, String>) {
        match v {
            Value::Object(o) => {
                let told = |k: &str, v: &Value| !COUNTS.contains(&k) || v.is_array();
                for (k, v) in o.iter().filter(|(k, v)| told(k, v) && *k != "bbox") {
                    leaves(v, k, out);
                }
            }
            // A position is one value: a number of it alone may be in many others.
            Value::Array(a) if key == "coordinates" && a.iter().all(Value::is_number) => {
                let numbers: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
                out.insert(format!("{key}: {v}"), position(&numbers));
            }
            Value::Array(a) => a.iter().for_each(|v| leaves(v, key, out)),
            // Says that there is no value.
            Value::Null => {}
            v => {
                let text = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                let text = match key {
                    "href" => goes_to(&text),
                    _ => text,
                };
                out.insert(format!("{key}: {v}"), value(&text));
            }
        }
    }
    let said = |(_, _, text): &Answer| -> BTreeMap<String, String> {
        // A tile, in hex: the text in it, IRIs and names.
        if let Some(hex) = text.strip_prefix("bytes:") {
            let bytes = (0..hex.len() / 2).filter_map(|i| hex.get(2 * i..2 * i + 2));
            let bytes = bytes.filter_map(|b| u8::from_str_radix(b, 16).ok());
            let shown = |b: u8| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '\n'
                }
            };
            let words: String = bytes.map(shown).collect();
            let words = words.lines().filter(|w| w.len() > 4);
            return words.map(|w| (w.to_owned(), value(w))).collect();
        }
        // A page: its texts, and where its links go. The text of a link may be the end of the
        // IRI it goes to, and says no more than that.
        if text.starts_with("<!doctype html") {
            let mut out = BTreeMap::new();
            for piece in text.split('<') {
                let (tag, shown) = piece.split_once('>').unwrap_or(("", piece));
                let link = tag.strip_prefix("a href=\"");
                let link = link.map(|l| l.split('"').next().unwrap_or_default());
                let to = link.map(goes_to);
                if let (Some(link), Some(to)) = (link, &to) {
                    out.insert(link.to_owned(), value(to));
                }
                let end = to.as_ref().and_then(|l| l.rsplit(['/', '#', ':']).next());
                if !shown.trim().is_empty() && end != Some(shown) {
                    out.insert(shown.to_owned(), value(shown));
                }
            }
            return out;
        }
        match serde_json::from_str::<Value>(text) {
            Ok(json) => {
                let mut out = BTreeMap::new();
                leaves(&json, "", &mut out);
                out
            }
            Err(_) => {
                let text = text.replace("><", ">\n<");
                text.lines().map(|l| (l.to_owned(), value(l))).collect()
            }
        }
    };
    let (old, new) = (old.map(said).unwrap_or_default(), said(new));
    said(answer)
        .into_iter()
        .find(|(s, v)| !old.contains_key(s) && !new.contains_key(s) && !seen.contains(v))
        .map(|(s, _)| s)
}

/// The text of a literal, a number always written alike.
fn value(text: &str) -> String {
    match text.parse::<f64>() {
        Ok(n) => format!("value {n}"),
        Err(_) => format!("value {text}"),
    }
}

/// Where a link goes: one to a feature says the feature's IRI and no more.
fn goes_to(link: &str) -> String {
    let iri = link.split_once("/items/").map(|(_, iri)| iri);
    let iri = iri.and_then(|iri| form_urlencoded::parse(iri.as_bytes()).next());
    iri.map_or_else(|| link.to_owned(), |(iri, _)| iri.into_owned())
}

/// A position on the map, as [`values`] has those of the geometries.
fn position(numbers: &[f64]) -> String {
    format!("position {numbers:?}")
}

/// The resources and literals in `views`, as [`value`] writes them, and the positions and the
/// GeoJSON types of the geometries among them.
fn values(views: [&[Quad]; 2]) -> BTreeSet<String> {
    let text = |t: &String| match t.strip_prefix('"') {
        Some(rest) => value(rest.split('"').next().unwrap_or_default()),
        None => value(&t.trim_matches(['<', '>']).replace("ex:", "urn:x:")),
    };
    const TYPES: [&str; 7] = [
        "Point",
        "LineString",
        "Polygon",
        "MultiPoint",
        "MultiLineString",
        "MultiPolygon",
        "GeometryCollection",
    ];
    let quads = views.concat();
    let geometries = || quads.iter().filter(|q| q.o.ends_with("wktLiteral"));
    let types = geometries().filter_map(|q| {
        let name = q.o.trim_start_matches('"').split('(').next()?.trim();
        let known = TYPES.iter().find(|t| t.eq_ignore_ascii_case(name));
        known.map(|t| value(t))
    });
    let positions = geometries().flat_map(|q| {
        let points = q.o.split(['(', ')', ',']);
        points.filter_map(|p| {
            let numbers: Result<Vec<f64>, _> = p.split_whitespace().map(str::parse).collect();
            numbers.ok().filter(|n| n.len() > 1).map(|n| position(&n))
        })
    });
    let texts = quads.iter().flat_map(|q| [text(&q.s), text(&q.o)]);
    texts.chain(positions).chain(types).collect()
}

/// The names of the properties that resources of each class have in `views`, by class, as
/// [`value`] writes them. Of two properties with one local name, one is called `label` and the
/// other `label_2`, and a write may turn that round: the numbers are among the names, as far as
/// a view has so many of them.
fn properties(views: [&[Quad]; 2]) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for view in views {
        let mut of: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for class in view.iter().filter(|q| q.p == "a") {
            let its = view.iter().filter(|q| q.s == class.s).map(|q| q.p);
            let name = class.o.trim_start_matches("ex:").to_owned();
            of.entry(name).or_default().extend(its);
        }
        for (class, properties) in of {
            let names = out.entry(class).or_default();
            let mut same: BTreeMap<&str, usize> = BTreeMap::new();
            for p in properties {
                let local = p.rsplit(':').next().unwrap_or_default();
                let n = same.entry(local).or_default();
                *n += 1;
                names.insert(value(&match *n {
                    1 => local.to_owned(),
                    n => format!("{local}_{n}"),
                }));
            }
        }
    }
    out
}

/// What each caller got, by the request's place in the list.
type Answers = BTreeMap<(usize, usize), Answer>;

/// What a caller may be told: the resources, literals and positions it can read, and the names of
/// the properties of each class: a request refused before the write, for a class that was not
/// there, has no earlier answer to name them.
struct Readable {
    seen: BTreeSet<String>,
    properties: BTreeMap<String, BTreeSet<String>>,
}

impl Readable {
    fn of(views: [&[Quad]; 2]) -> Self {
        Self {
            seen: values(views),
            properties: properties(views),
        }
    }
}

/// Before a write: what the callers got, and what each could read before it or can now.
struct Before {
    answers: Answers,
    either: [Readable; 2],
    /// What each can read now. That alone counts for a caller with row rules once its queries
    /// see the write (`sees`): it gets nothing that is kept from before.
    now: [Readable; 2],
    sees: [AtomicBool; 2],
}

/// The differences between the server with everything and those with each caller's view, and
/// what the callers got. After a write, with what they got `before` it, an answer may for a
/// moment still be from before (the map's counts are, without row rules), and say nothing that is
/// in neither.
fn differences(
    all: &Running,
    views: &[Running],
    requests: &[Request],
    before: Option<&Before>,
) -> (Vec<String>, Answers) {
    let next = AtomicUsize::new(0);
    let out = Mutex::new((Vec::new(), Answers::new()));
    // Several at once, as a server has them. After the write the other way round: the paths
    // begin with those that make the map's indexes anew.
    let place = || {
        let n = next.fetch_add(1, Ordering::Relaxed);
        (n < requests.len()).then(|| match before {
            Some(_) => requests.len() - 1 - n,
            None => n,
        })
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(place) = place() {
                    // The first caller again last: what the second one asked must not be what
                    // it gets.
                    for i in [0, 1, 0] {
                        let old = before.and_then(|b| {
                            let answer = b.answers.get(&(i, place))?;
                            // Read before the request is sent.
                            let sees = b.sees[i].load(Ordering::SeqCst);
                            let told = if sees { &b.now[i] } else { &b.either[i] };
                            let mut seen = told.seen.clone();
                            if answer.0 != 200 {
                                let path = decoded(&requests[place].1);
                                let path = path.replace(['/', '='], " ") + " ";
                                let asked = |class: &str| path.contains(&format!(" {class} "));
                                let its = told.properties.iter().filter(|(c, _)| asked(c));
                                seen.extend(its.flat_map(|(_, names)| names.clone()));
                            }
                            Some(((!sees).then_some(answer), seen))
                        });
                        let old = old.as_ref().map(|(a, seen)| (*a, seen));
                        match agreed(all, views, &requests[place], i, old) {
                            Ok(answer) => {
                                out.lock().unwrap().1.insert((i, place), answer);
                            }
                            Err(found) => {
                                out.lock().unwrap().0.push(found);
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    out.into_inner().unwrap()
}

/// The caller's answer to `request` when it is that of the server with only what the caller
/// sees, or else how they differ.
fn agreed(
    all: &Running,
    views: &[Running],
    request: &Request,
    caller: usize,
    old: Option<(Option<&Answer>, &BTreeSet<String>)>,
) -> Result<Answer, String> {
    let what = if old.is_some() {
        "after a write"
    } else {
        "at first"
    };
    let key = CALLERS[caller].0;
    let ask = || {
        (
            answer(&all.base, key, request),
            answer(&views[caller].base, key, request),
        )
    };
    let (first, mut expected) = ask();
    let mut got = first.clone();
    // The extents of the collections come a moment after the server starts.
    let settle = old.is_some() || request.1.starts_with("/ds/ogc");
    let until = Instant::now() + Duration::from_secs(5);
    while settle && !same(&got, &expected) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
        (got, expected) = ask();
    }
    if !same(&got, &expected) {
        return Err(difference(what, key, request, &got, &expected));
    }
    if let Some((old, seen)) = old
        && !same(&first, &expected)
        && let Some(more) = says_more(&first, old, &expected, seen)
    {
        let what = format!("for a moment after a write, saying {more}");
        return Err(difference(&what, key, request, &first, &expected));
    }
    Ok(got)
}

/// A path with its query string in readable form.
fn decoded(path: &str) -> String {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let given = form_urlencoded::parse(query.as_bytes()).map(|(k, v)| format!("{k}={v}"));
    format!("{path} {}", given.collect::<Vec<_>>().join(" "))
}

/// The request in readable form, and both answers from just before where they part.
fn difference(
    what: &str,
    key: &str,
    (method, path, body): &Request,
    got: &Answer,
    expected: &Answer,
) -> String {
    let (a, b) = (unordered(&got.2), unordered(&expected.2));
    let from = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    let from = from.saturating_sub(120);
    let cut = |s: &str| {
        let rest = String::from_utf8_lossy(&s.as_bytes()[from.min(s.len())..]).into_owned();
        rest.chars().take(500).collect::<String>()
    };
    let path = decoded(path);
    let body = body.as_ref().map_or("", |(_, text)| text);
    format!(
        "{what}, caller {key}: {method} {path} {body}\n  with everything: {} {} {}\n  with the view:   {} {} {}",
        got.0,
        got.1,
        cut(&a),
        expected.0,
        expected.1,
        cut(&b)
    )
}

/// Random changes to `quads`: what is new, and what goes.
fn changes(r: &mut Random, quads: &[Quad]) -> (Vec<Quad>, Vec<Quad>) {
    let mut new = Vec::new();
    for s in resources() {
        if r.chance(10) {
            let class = class_of(r, &s);
            about(r, &s, class, &mut new);
        }
    }
    // Without the blank nodes, which an update could not name.
    let named = |q: &Quad| !q.s.starts_with("_:") && !q.o.starts_with("_:");
    let mut new = without(&distinct(new), quads);
    new.retain(named);
    let gone = quads
        .iter()
        .filter(|q| named(q) && r.chance(6))
        .cloned()
        .collect();
    (new, gone)
}

/// The quads of `some` that are not in `others`, in their order.
fn without(some: &[Quad], others: &[Quad]) -> Vec<Quad> {
    let others: BTreeSet<&Quad> = others.iter().collect();
    some.iter()
        .filter(|q| !others.contains(q))
        .cloned()
        .collect()
}

/// Writes on a running server: the additions, then the removals.
fn write(to: &Running, new: &[Quad], gone: &[Quad]) {
    to.engine
        .write_quads(Replace::Nothing, parsed(new))
        .unwrap();
    for q in parsed(gone) {
        to.engine.remove(&q).unwrap();
    }
}

/// The same changes as one update, so that there is no state in between.
fn update(to: &Running, new: &[Quad], gone: &[Quad]) {
    let data = |quads: &[Quad]| -> String {
        let each = quads.iter().map(|q| match q.g {
            "" => format!("{} {} {} .\n", q.s, q.p, q.o),
            g => format!("GRAPH {g} {{ {} {} {} }}\n", q.s, q.p, q.o),
        });
        each.collect()
    };
    let prefixes = trig(&[]).replace("@prefix", "PREFIX").replace(" .\n", "\n");
    let update = format!(
        "{prefixes} DELETE DATA {{ {} }} ; INSERT DATA {{ {} }}",
        data(gone),
        data(new)
    );
    to.engine
        .update(&update)
        .unwrap_or_else(|e| panic!("{e}\n{update}"));
}

/// One seed: `part` percent of the requests. The differences, with what made them.
fn run(seed: u64, part: usize) -> Vec<String> {
    let mut r = Random::new(seed);
    let rows = cfg!(feature = "enterprise") && r.chance(80);
    let union = r.chance(40);
    let mut quads = data(&mut r);
    // Every third keeps an entailment, which callers under rules don't read.
    let entailment = match seed % 6 {
        0 => Some(Regime::OwlRl),
        3 => Some(Regime::Rdfs),
        _ => None,
    };
    if entailment.is_some() {
        quads = distinct(quads.into_iter().chain(schema()).collect());
    }
    let mut policies = [(); 2].map(|()| Policy::random(&mut r, rows));
    // Often one policy for both, whose rules may name the caller: the same rules then hide
    // something else from each.
    if r.chance(40) {
        policies[1] = policies[0].clone();
        let by_account = vec![Test::Agent("ex:account")];
        for p in policies.iter_mut().filter(|p| !p.rules.is_empty()) {
            let of = Target::SubjectsOf("ex:account");
            p.rules.push(Rule::VisibleIf(of, by_account.clone()));
        }
    }
    let together = policies[0] == policies[1];
    let written = |policies: &[Policy; 2]| -> String {
        if together {
            // One group: the second caller is in the first one's too.
            return policies[0].turtle(CALLERS[0].1);
        }
        let each = CALLERS.iter().zip(policies);
        each.map(|((_, group, _), p)| p.turtle(group)).collect()
    };
    let text = written(&policies);
    let views: Vec<Vec<Quad>> = CALLERS
        .iter()
        .zip(&policies)
        .map(|((.., agent), p)| p.view(&quads, agent))
        .collect();
    // The first caller's view first, then the rest: its terms get the same numbers in a server
    // that has only the view. The second caller's server had everything and lost the rest.
    let ordered = [views[0].clone(), without(&quads, &views[0])].concat();
    // The view's server has the same grants, and a rule that hides nothing where there are rules:
    // a caller limited in the same way, with nothing to hide.
    let plain = written(&policies.clone().map(|p| Policy {
        rules: match p.rules.is_empty() {
            true => vec![],
            false => vec![Rule::VisibleIf(
                Target::Class("ex:Nothing"),
                vec![Test::Some(vec!["ex:nothing"])],
            )],
        },
        references: true,
        ..p
    }));
    let serve = |name: String, quads: &[Quad], policies: &str| {
        let name = format!("{seed}-{name}");
        serve(&name, quads, policies, union, together, entailment)
    };
    let all = serve("all".to_owned(), &ordered, &text);
    let only = serve("only".to_owned(), &views[0], &plain);
    let rest = serve("rest".to_owned(), &ordered, &plain);
    write(&rest, &[], &without(&ordered, &views[1]));
    let some: Vec<Request> = requests()
        .into_iter()
        .filter(|q| !any_of_many(q) && r.chance(part))
        .collect();
    let mut servers = [only, rest];
    let (mut out, answers) = differences(&all, &servers, &some, None);

    // A write, and the same on servers that lose what is hidden after it.
    let (new, gone) = changes(&mut r, &ordered);
    let now = [without(&ordered, &gone), new.clone()].concat();
    servers[0] = serve("again".to_owned(), &ordered, &plain);
    for (i, server) in servers.iter().enumerate() {
        let view = policies[i].view(&now, CALLERS[i].2);
        let had = [
            if i == 0 { &ordered } else { &views[1] }.clone(),
            new.clone(),
        ]
        .concat();
        // The new ones in the same order, then what became visible.
        write(server, &new, &[]);
        write(server, &without(&view, &had), &without(&had, &view));
    }
    let after = [0, 1].map(|i| policies[i].view(&now, CALLERS[i].2));
    let before = Before {
        answers,
        either: [0, 1].map(|i| Readable::of([&views[i], &after[i]])),
        now: [0, 1].map(|i| Readable::of([&after[i], &after[i]])),
        sees: Default::default(),
    };
    let query = "SELECT * { { ?s ?p ?o } UNION { GRAPH ?g { ?s ?p ?o } } \
                 FILTER(!isBlank(?s) && !isBlank(?o)) }";
    let query: Request = (
        "POST",
        "/ds/query".to_owned(),
        Some(("application/sparql-query", query.to_owned())),
    );
    update(&all, &new, &gone);
    // The requests are asked at once. Meanwhile, until what the rules hide is worked out for the
    // new data, the queries of a caller with rules read the data before it.
    let found = std::thread::scope(|scope| {
        for i in [0, 1]
            .into_iter()
            .filter(|i| !policies[*i].rules.is_empty())
        {
            let (all, server, query, sees) = (&all, &servers[i], &query, &before.sees[i]);
            scope.spawn(move || {
                let ask = |base: &str| answer(base, CALLERS[i].0, query);
                let until = Instant::now() + Duration::from_secs(5);
                while Instant::now() < until {
                    if same(&ask(&all.base), &ask(&server.base)) {
                        sees.store(true, Ordering::SeqCst);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
        }
        differences(&all, &servers, &some, Some(&before)).0
    });
    out.extend(found);
    if !out.is_empty() {
        let about = format!(
            "seed {seed}, union default graph: {union}, entailment: {entailment:?}\n{text}"
        );
        out.insert(0, about);
    }
    out
}

/// What the check for an answer from just after a write takes for known, and what not.
#[test]
fn a_link_to_a_feature_says_its_iri() {
    let answer = |text: &str| -> Answer { (200, String::new(), text.to_owned()) };
    let href = "http://127.0.0.1:PORT/ds/ogc/collections/Feature/items/urn%3Ax%3Arel8";
    let json = format!(r#"{{"links": [{{"href": "{href}"}}]}}"#);
    let page = format!(r#"<!doctype html><a href="{href}">rel8</a>"#);
    let new = answer("");
    for text in [json, page] {
        let more = |seen: &str| says_more(&answer(&text), None, &new, &[value(seen)].into());
        assert_eq!(more("urn:x:rel8"), None, "{text}");
        assert!(more("urn:x:rel9").is_some(), "{text}");
    }
}

/// The type of a geometry is known to a caller who can read one of that type, and to no other.
#[test]
fn the_type_of_a_geometry_is_known_from_those_read() {
    let point = Quad {
        g: "",
        s: "ex:g".to_owned(),
        p: "geo:asWKT",
        o: "\"POINT(6.7 1.6)\"^^geo:wktLiteral".to_owned(),
    };
    let seen = values([&[], &[point]]);
    let more = |geometry: &str| {
        let text = format!(r#"{{"geometry": {{"type": "{geometry}"}}}}"#);
        says_more(
            &(200, String::new(), text),
            None,
            &(400, String::new(), String::new()),
            &seen,
        )
    };
    assert_eq!(more("Point"), None);
    assert!(more("Polygon").is_some());
}

/// A caller may be told the numbered name of a property it reads, and no name of another one.
#[test]
fn a_number_in_a_name_is_known_for_as_many_properties() {
    let quad = |s: &str, p: &'static str, o: &str| Quad {
        g: "",
        s: s.to_owned(),
        p,
        o: o.to_owned(),
    };
    let one = [
        quad("ex:a", "a", "ex:Feature"),
        quad("ex:a", "ex:label", "\"x\""),
    ];
    let two = [&one[..], &[quad("ex:a", "rdfs:label", "\"y\"")]].concat();
    let page = |name: &str| -> Answer {
        let text = format!("<!doctype html><th>{name}</th>");
        (200, String::new(), text)
    };
    let new = page("n");
    let told = |views: [&[Quad]; 2], name: &str| {
        let seen = &properties(views)["Feature"];
        says_more(&page(name), None, &new, seen).is_none()
    };
    assert!(told([&one, &two], "label"));
    assert!(told([&one, &two], "label_2"));
    assert!(told([&two, &one], "label_2"));
    // Once each in two views is one property, and what no view has is not told.
    assert!(!told([&one, &one], "label_2"));
    assert!(!told([&two, &two], "label_3"));
    assert!(!told([&two, &two], "hiddenprop"));
}

#[test]
fn random_policies_hide_the_same_from_every_reader() {
    let (seeds, part) = match std::env::var("LEAKS_SEEDS") {
        Ok(s) => {
            let (a, b) = s.split_once("..").expect("LEAKS_SEEDS is like 1..200");
            (a.parse().unwrap()..b.parse().unwrap(), 100)
        }
        Err(_) => (1..4, 15),
    };
    let mut failed = Vec::new();
    for seed in seeds {
        let found = run(seed, part);
        if !found.is_empty() {
            eprintln!("{}", found.join("\n"));
            failed.push((seed, found.len() - 1));
        } else {
            eprintln!("seed {seed}: the same");
        }
    }
    assert!(
        failed.is_empty(),
        "seeds with answers that differ, and how many: {failed:?}"
    );
}

/// Writes that make a rule hide more: from the first query that sees one, no answer has what is
/// hidden now, however it was asked before and during the write.
#[cfg(feature = "enterprise")]
#[test]
fn what_a_write_hides_is_in_no_answer_after_it() {
    let q = |s: &str, p: &'static str, o: &str| Quad {
        s: s.to_owned(),
        p,
        o: o.to_owned(),
        g: "",
    };
    let mut quads = data(&mut Random::new(5));
    // In a chain that the rule follows from each, both ways: what it hides takes a moment to work out when
    // all of them change.
    let bulk: Vec<String> = (0..400).map(|i| format!("ex:bulk{i}")).collect();
    for (i, s) in bulk.iter().enumerate() {
        let at = format!("\"POINT({} 1)\"^^geo:wktLiteral", i as f64 / 1000.0);
        quads.extend([
            q(s, "a", "ex:Feature"),
            q(s, "ex:kind", &format!("\"k{}\"", i % 7)),
            q(s, "geo:hasGeometry", &format!("{s}g")),
            q(&format!("{s}g"), "geo:asWKT", &at),
            q(s, "ex:next", &format!("ex:bulk{}", i + 1)),
        ]);
    }
    // What the two writes hide: a resource each, with values of its own, and a property and a
    // class that nothing else has.
    let hidden = [
        ("zzfirst", "ex:zzfirstprop", "ex:Zzfirstclass"),
        ("zzsecond", "ex:zzsecondprop", "ex:Zzsecondclass"),
    ];
    for (name, own, class) in hidden {
        let (s, other) = (format!("ex:{name}"), format!("ex:{name}other"));
        let text = |what: &str| format!("\"{name} {what}\"");
        quads.extend([
            q(&s, "a", "ex:Feature"),
            q(&s, "rdfs:label", &text("label")),
            q(&s, "ex:label", &format!("{}@en", text("name"))),
            q(&s, "ex:kind", &text("kind")),
            q(&s, "ex:status", &text("status")),
            q(&s, own, &text("value")),
            q(&s, "geo:hasGeometry", &format!("{s}g")),
            q(
                &format!("{s}g"),
                "geo:asWKT",
                "\"POINT(5.5 5.5)\"^^geo:wktLiteral",
            ),
            q(&other, "a", class),
            q(&other, "ex:kind", &text("other kind")),
            q(&other, "geo:hasGeometry", &format!("{other}g")),
            q(
                &format!("{other}g"),
                "geo:asWKT",
                "\"POINT(5.6 5.6)\"^^geo:wktLiteral",
            ),
        ]);
    }
    let policies = "pol:contractor a sg:Policy ; sg:group \"contractor\" ; sg:readAllGraphs true ;
          sg:visibleIf pol:shown .
        pol:shown a sh:NodeShape ; sh:targetSubjectsOf ex:kind ;
          sh:property [ sh:path ex:hide ; sh:maxCount 0 ] ,
            [ sh:path [ sh:oneOrMorePath ex:next ] ; sh:maxCount 1000 ] ,
            [ sh:path [ sh:zeroOrMorePath ex:next ] ; sh:maxCount 1000 ] ,
            [ sh:path [ sh:oneOrMorePath [ sh:inversePath ex:next ] ] ; sh:maxCount 1000 ] ,
            [ sh:path [ sh:zeroOrMorePath [ sh:inversePath ex:next ] ] ; sh:maxCount 1000 ] .
        pol:second a sg:Policy ; sg:group \"second\" ; sg:readAllGraphs true .";
    let server = serve("written", &quads, policies, false, false, None);
    // Whether the answer has the name, also in the bytes of a tile.
    let shows = |r: &Request, name: &str| {
        let (code, _, text) = answer(&server.base, "c", r);
        let text = match text.strip_prefix("bytes:") {
            Some(hex) => {
                let byte = |i: usize| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
                let bytes: Vec<u8> = (0..hex.len() / 2).map(byte).collect();
                String::from_utf8_lossy(&bytes).into_owned()
            }
            None => text,
        };
        code == 200 && text.to_lowercase().contains(name)
    };
    let showing = |some: &[Request], name: &str| -> Vec<Request> {
        let next = AtomicUsize::new(0);
        let found = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while let Some(r) = some.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if shows(r, name) {
                            found.lock().unwrap().push(r.clone());
                        }
                    }
                });
            }
        });
        found.into_inner().unwrap()
    };
    // The services that keep what they make; of the searches, whose answers are not kept and slow
    // with this many, those near a place. The map's first: what it keeps is made again soonest.
    let kept = |r: &Request| {
        let path = decoded(&r.1);
        let map = ["/ds/tiles", "/ds/ogc", "/ds/rest", "/ds/search/classes"];
        map.iter().any(|m| path.starts_with(m))
            || path.starts_with("/ds/search")
                && path.contains("\"near\"")
                && !path.contains("key=@")
    };
    let mut asked = requests();
    asked.retain(|r| kept(r) && !any_of_many(r));
    asked.sort_by_key(|r| !r.1.starts_with("/ds/tiles"));
    let query: Request = (
        "GET",
        "/ds/sparql?query=SELECT%20*%20%7B%3Fs%20%3Curn:x:kind%3E%20%3Fo%7D".to_owned(),
        None,
    );
    for (name, ..) in hidden {
        let had = showing(&asked, name);
        for part in ["/tiles/facets", "/tiles/features", "/ogc/", "/search/"] {
            assert!(had.iter().any(|r| r.1.contains(part)), "{name}: {part}");
        }
        let mut new = vec![
            q(&format!("ex:{name}"), "ex:hide", "true"),
            q(&format!("ex:{name}other"), "ex:hide", "true"),
        ];
        let many = name == "zzsecond";
        if many {
            new.extend(bulk.iter().map(|s| q(s, "ex:n", "7")));
        }
        assert!(shows(&query, name));
        update(&server, &new, &[]);
        // While what is hidden is worked out, reads are of the data before the write, and must
        // not be kept for the data after it.
        let until = Instant::now() + Duration::from_secs(60);
        // Lists and counts that are kept per version of the data.
        let quick: Vec<Request> = had
            .iter()
            .filter(|r| {
                ["/facets/Feature", "/classes", "/collections"]
                    .iter()
                    .any(|e| r.1.ends_with(e))
            })
            .cloned()
            .collect();
        while shows(&query, name) {
            assert!(Instant::now() < until, "queries never see the write");
            if many {
                showing(&quick, name);
            }
        }
        let after: Vec<String> = showing(&had, name)
            .iter()
            .map(|r| format!("{} {}", r.0, decoded(&r.1)))
            .collect();
        assert!(
            after.is_empty(),
            "{name}: {} answers of {} still have it:\n{}",
            after.len(),
            had.len(),
            after.join("\n")
        );
    }
}
