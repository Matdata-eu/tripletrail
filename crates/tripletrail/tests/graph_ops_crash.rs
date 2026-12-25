//! Large graph operations, checkpoints, background merges, online compaction and `kill -9`
//! together, against a model (#1607).
//!
//! A child process opens an on-disk store and runs a seeded mix of updates on it: `INSERT DATA`,
//! `DELETE DATA`, `DELETE`/`INSERT WHERE`, `COPY`, `MOVE`, `ADD`, `DROP` and `CLEAR`, also
//! several in one request. Between them it checkpoints, and compacts online on a thread of its
//! own while the updates go on. A round ends when the child has run its updates, or in a
//! `SIGKILL`: some time after an update was acknowledged, or after a compaction got to some step.
//! After every round the store is opened again and must hold exactly what a simple model holds
//! after the acknowledged updates, or after one more: the update that was running, in each of its
//! eight quad indexes. (A graph without quads is no graph to the model, so `CLEAR` and `DROP` are
//! the same to it.) The spatial
//! index must then answer box and nearest queries as a scan of the model does, and hold as many
//! geometries as an index built from scratch. The child checks the same between its updates, on
//! the index that those updates changed.
//!
//! One seed makes the life of one store: [`Size::rounds`] rounds. A failure prints the
//! command that runs that life again. The updates are then the same; the moment of a kill
//! depends on the machine, so a failure of a killed round may take a few tries.
//!
//! Merges on small data: `Store::set_runs_from(0)` makes checkpoints write runs whatever the
//! size of the store, and `Store::set_idle_merge_after` merges them after a millisecond without
//! writes. The `big` size sets neither: its store has over 2^24 quads, from where runs are
//! written and merged by the store's own rules.
//!
//! Settings, as environment variables:
//! - `TRIPLETRAIL_GRAPH_OPS_ROUNDS`: how many rounds (default 20);
//! - `TRIPLETRAIL_GRAPH_OPS_SEED`: the seed of the first store (default 1); the next has the next;
//! - `TRIPLETRAIL_GRAPH_OPS_SIZE`: `small`, `fold` (graphs of over 65,536 quads, whose copies are
//!   folded into the segments at once and logged in sorted order), `big` (about 18 million quads;
//!   needs some 5 GB of memory and of disk), or `mixed` (default: `small`, and every third `fold`).
//!
//! The long version, to run before a release (an hour or more), and one with real merges:
//!
//! ```sh
//! TRIPLETRAIL_GRAPH_OPS_ROUNDS=5000 cargo test --release -p tripletrail --test graph_ops_crash -- --nocapture
//! TRIPLETRAIL_GRAPH_OPS_SIZE=big TRIPLETRAIL_GRAPH_OPS_ROUNDS=16 \
//!   cargo test --release -p tripletrail --test graph_ops_crash -- --nocapture
//! ```

#![cfg(unix)]

use oxigraph::model::{GraphName, Literal, NamedNode, Quad, Term};
use oxigraph::sparql::QueryResults;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use tripletrail::Engine;
use tripletrail::spatial::SpatialIndex;
use tripletrail::store::Dataset;
use tripletrail_store::{GraphSelector, OnlineCompaction, OnlineOutcome, Snapshot, Store, TermId};

const EX: &str = "http://example.com/";
const SIGKILL: i32 = 9;
const GEO: &str = "http://www.opengis.net/ont/geosparql#";
const PREFIXES: &str = "PREFIX ex: <http://example.com/>
PREFIX geo: <http://www.opengis.net/ont/geosparql#>
PREFIX geof: <http://www.opengis.net/def/function/geosparql/>
PREFIX st: <http://w3id.org/tripletrail/st#>
";

/// A seeded generator (splitmix64).
struct Rng(u64);

impl Rng {
    fn new(seed: u64, stream: u64) -> Self {
        let mut rng = Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ stream);
        rng.next();
        rng
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Size {
    Small,
    Fold,
    Big,
}

impl Size {
    fn name(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Fold => "fold",
            Self::Big => "big",
        }
    }

    fn parse(name: &str) -> Self {
        match name {
            "small" => Self::Small,
            "fold" => Self::Fold,
            "big" => Self::Big,
            _ => panic!("no such size: {name}"),
        }
    }

    /// The subjects of the graphs the updates change.
    fn subjects(self) -> u64 {
        match self {
            Self::Small => 400,
            Self::Fold => 8_000,
            Self::Big => 250_000,
        }
    }

    /// How long a round may take before its child counts as hung.
    fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Self::Small | Self::Fold => 300,
            Self::Big => 3600,
        })
    }

    /// The rounds of one store's life.
    fn rounds(self) -> u64 {
        match self {
            Self::Fold => 4,
            Self::Small | Self::Big => 8,
        }
    }

    /// The most updates of one round.
    fn updates(self) -> u64 {
        match self {
            Self::Small => 40,
            Self::Fold => 6,
            Self::Big => 10,
        }
    }
}

/// The default graph (0), the graphs that every update may change, and one that only small
/// updates change: the bulk of a `big` store.
const GRAPHS: usize = 7;
const BULK: usize = GRAPHS - 1;

/// A triple as a number: subject, predicate and value, which [`object`] writes as a term.
type Id = u64;
const TYPE: u64 = 0;
const N: u64 = 1;
const LABEL: u64 = 2;
const LINK: u64 = 3;
const WKT: u64 = 4;
/// Geometries under a predicate of our own, some of which are no WKT.
const SHAPE: u64 = 5;
const PREDICATES: [&str; 6] = [
    "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
    "http://example.com/n",
    "http://example.com/label",
    "http://example.com/link",
    "http://www.opengis.net/ont/geosparql#asWKT",
    "http://example.com/shape",
];
const VALUE_BITS: u32 = 32;

fn id(s: u64, p: u64, v: u64) -> Id {
    debug_assert!(p < 8 && v < 1 << VALUE_BITS);
    s << (VALUE_BITS + 3) | p << VALUE_BITS | v
}

fn parts(id: Id) -> (u64, u64, u64) {
    (
        id >> (VALUE_BITS + 3),
        id >> VALUE_BITS & 7,
        id & ((1 << VALUE_BITS) - 1),
    )
}

/// A geometry's value: a kind (0 a point, 1 a square, 2 text that is no WKT) and a cell of a
/// grid of 1000 by 1000.
fn cell(v: u64) -> (u64, u64, u64) {
    (v / 1_000_000, v % 1000, v / 1000 % 1000)
}

const LON: f64 = 4.0;
const LAT: f64 = 50.0;
const STEP: f64 = 0.001;
/// The side of a square, in cells.
const SIDE: f64 = 0.6;

fn corner(v: u64) -> (f64, f64) {
    let (_, x, y) = cell(v);
    (LON + x as f64 * STEP, LAT + y as f64 * STEP)
}

fn wkt(v: u64) -> String {
    let (x, y) = corner(v);
    let (a, b) = (x + SIDE * STEP, y + SIDE * STEP);
    match cell(v).0 {
        0 => format!("POINT({x:.4} {y:.4})"),
        1 => format!(
            "POLYGON(({x:.4} {y:.4}, {a:.4} {y:.4}, {a:.4} {b:.4}, {x:.4} {b:.4}, {x:.4} {y:.4}))"
        ),
        _ => format!("NOT WKT {v}"),
    }
}

fn iri(local: impl std::fmt::Display) -> NamedNode {
    NamedNode::new_unchecked(format!("{EX}{local}"))
}

fn object(p: u64, v: u64) -> Term {
    match p {
        TYPE => iri(format_args!("C{v}")).into(),
        N => Literal::from(v as i64).into(),
        LABEL if v % 2 == 1 => {
            Literal::new_language_tagged_literal_unchecked(format!("label {v}"), "nl").into()
        }
        LABEL => Literal::new_simple_literal(format!("label {v}")).into(),
        LINK => iri(format_args!("s{v}")).into(),
        _ => {
            Literal::new_typed_literal(wkt(v), NamedNode::new_unchecked(format!("{GEO}wktLiteral")))
                .into()
        }
    }
}

fn graph_name(g: usize) -> GraphName {
    match g {
        0 => GraphName::DefaultGraph,
        _ => iri(format_args!("g{g}")).into(),
    }
}

fn quad(g: usize, t: Id) -> Quad {
    let (s, p, v) = parts(t);
    Quad::new(
        iri(format_args!("s{s}")),
        NamedNode::new_unchecked(PREDICATES[p as usize]),
        object(p, v),
        graph_name(g),
    )
}

/// The graph and number of a quad of the store. Anything [`quad`] does not write is invented.
fn number(q: &Quad) -> (usize, Id) {
    let read = || -> Option<(usize, Id)> {
        let after = |text: &str, start: &str| text.strip_prefix(start)?.parse::<u64>().ok();
        let s = after(
            q.subject.to_string().trim_matches(['<', '>']),
            &format!("{EX}s"),
        )?;
        let p = PREDICATES.iter().position(|p| *p == q.predicate.as_str())? as u64;
        let v = match (&q.object, p) {
            (Term::NamedNode(o), TYPE) => after(o.as_str(), &format!("{EX}C"))?,
            (Term::NamedNode(o), LINK) => after(o.as_str(), &format!("{EX}s"))?,
            (Term::Literal(o), N) => o.value().parse().ok()?,
            (Term::Literal(o), LABEL) => after(o.value(), "label ")?,
            (Term::Literal(o), WKT | SHAPE) => {
                if let Some(v) = after(o.value(), "NOT WKT ") {
                    v
                } else {
                    let polygon = o.value().starts_with("POLYGON");
                    let mut at = o
                        .value()
                        .trim_start_matches(|c: char| !c.is_ascii_digit())
                        .split([' ', ',', ')']);
                    let mut axis = |from: f64| -> Option<u64> {
                        let c: f64 = at.next()?.parse().ok()?;
                        Some(((c - from) / STEP).round() as u64)
                    };
                    let (x, y) = (axis(LON)?, axis(LAT)?);
                    u64::from(polygon) * 1_000_000 + y * 1000 + x
                }
            }
            _ => return None,
        };
        let g = match &q.graph_name {
            GraphName::DefaultGraph => 0,
            GraphName::NamedNode(g) => after(g.as_str(), &format!("{EX}g"))? as usize,
            GraphName::BlankNode(_) => return None,
        };
        (g < GRAPHS && v < 1 << VALUE_BITS).then(|| (g, id(s, p, v)))
    };
    let (g, t) = read().unwrap_or_else(|| panic!("a quad that was never written: {q}"));
    // The term as written, not only its value.
    assert_eq!(*q, quad(g, t), "a quad that was never written");
    (g, t)
}

/// What the store should hold: the triples of every graph.
#[derive(Clone, PartialEq)]
struct Model([BTreeSet<Id>; GRAPHS]);

impl Model {
    /// What the store holds, after checking that its eight quad indexes hold the same.
    fn read(store: &Store) -> Self {
        let snapshot = store.snapshot();
        check_permutations(&snapshot);
        let mut graphs: [Vec<Id>; GRAPHS] = Default::default();
        for q in snapshot.quads_for_pattern(None, None, None, None) {
            let (g, t) = number(&q);
            graphs[g].push(t);
        }
        Self(graphs.map(|ids| {
            let n = ids.len();
            let set: BTreeSet<Id> = ids.into_iter().collect();
            assert_eq!(set.len(), n, "the store lists a quad twice");
            set
        }))
    }

    fn len(&self) -> usize {
        self.0.iter().map(BTreeSet::len).sum()
    }

    /// What `other` lacks and what it has more, a few of each.
    fn difference(&self, other: &Self) -> String {
        let mut text = String::new();
        for (g, (ours, theirs)) in self.0.iter().zip(&other.0).enumerate() {
            for (what, a, b) in [("lacks", ours, theirs), ("has too many", theirs, ours)] {
                let n = a.difference(b).count();
                if n > 0 {
                    text += &format!("\n  graph {g} {what} {n} quads of {}:", ours.len());
                    for t in a.difference(b).take(3) {
                        text += &format!("\n    {}", quad(g, *t));
                    }
                }
            }
        }
        text
    }
}

/// Checks that every quad index holds the quads of the first one (SPOG), each once and in its
/// own order: a merge, a compaction or a replay writes each of them apart, and a query reads
/// one of them.
fn check_permutations(snapshot: &Snapshot) {
    use GraphSelector::{All, Default, Graph};
    const SPOG: [usize; 4] = [0, 1, 2, 3];
    // The terms may be gone from the dictionary, and then no quad has them.
    let predicates: Vec<TermId> = (PREDICATES.iter())
        .filter_map(|p| snapshot.term_id(NamedNode::new_unchecked(*p).as_ref().into()))
        .collect();
    let graphs: Vec<GraphSelector> = std::iter::once(Default)
        .chain((1..GRAPHS).filter_map(|g| {
            let g = iri(format_args!("g{g}"));
            snapshot.term_id(g.as_ref().into()).map(Graph)
        }))
        .collect();
    // The quads of an index, read in parts that are each in its order.
    let read = |name: &str,
                order: [usize; 4],
                graphs: &[GraphSelector],
                predicates: &[Option<TermId>],
                by: usize| {
        let mut quads: Vec<[TermId; 4]> = Vec::new();
        for &graph in graphs {
            for &p in predicates {
                let from = quads.len();
                quads.extend(snapshot.quad_ids_sorted(None, p, None, graph, by));
                assert!(
                    quads[from..].is_sorted_by_key(|q| order.map(|i| q[i])),
                    "{name} is not in its order: another index was read, or this one is damaged"
                );
            }
        }
        quads.sort_unstable();
        quads
    };
    let each: Vec<Option<TermId>> = predicates.into_iter().map(Some).collect();
    let spog = read("SPOG", SPOG, &[All], &[None], 0);
    for (name, order, graphs, predicates, by) in [
        ("POSG", [1, 2, 0, 3], &[All][..], &[None][..], 1),
        ("OSPG", [2, 0, 1, 3], &[All], &[None], 2),
        ("PSOG", [1, 0, 2, 3], &[All], &each, 0),
        ("GSPO", [3, 0, 1, 2], &graphs, &[None], 0),
        ("GPOS", [3, 1, 2, 0], &graphs, &[None], 1),
        ("GOSP", [3, 2, 0, 1], &graphs, &[None], 2),
        ("GPSO", [3, 1, 0, 2], &graphs, &each, 0),
    ] {
        let quads = read(name, order, graphs, predicates, by);
        if quads != spog {
            let (held, all): (BTreeSet<_>, BTreeSet<_>) = (
                quads.iter().copied().collect(),
                spog.iter().copied().collect(),
            );
            let some = |a: &BTreeSet<[TermId; 4]>, b: &BTreeSet<[TermId; 4]>| {
                let terms = |q: &[TermId; 4]| q.map(|t| snapshot.term(t));
                let first: Vec<_> = a.difference(b).take(3).map(terms).collect();
                format!("{}: {first:?}", a.difference(b).count())
            };
            panic!(
                "{name} holds {} quads and SPOG {}; it lacks {}\nand has too many {}",
                quads.len(),
                spog.len(),
                some(&all, &held),
                some(&held, &all)
            );
        }
    }
}

fn random_triple(rng: &mut Rng, size: Size) -> Id {
    let s = rng.below(size.subjects());
    let grid = rng.below(1_000_000);
    let (p, v) = match rng.below(8) {
        0 => (TYPE, rng.below(5)),
        1 | 2 => (N, rng.below(100_000)),
        3 => (LABEL, rng.below(size.subjects() * 4)),
        4 => (LINK, rng.below(size.subjects())),
        5 | 6 => (WKT, rng.below(2) * 1_000_000 + grid),
        _ => (SHAPE, rng.below(3) * 1_000_000 + grid),
    };
    id(s, p, v)
}

/// The data a store starts with.
fn base(seed: u64, size: Size) -> Model {
    let mut rng = Rng::new(seed, u64::MAX);
    let mut graphs: [BTreeSet<Id>; GRAPHS] = Default::default();
    for (g, n) in [(0, 3), (1, 5), (2, 1)] {
        graphs[g] = (0..size.subjects() * n)
            .map(|_| random_triple(&mut rng, size))
            .collect();
    }
    let bulk = match size {
        Size::Big => 17_000_000,
        _ => size.subjects() * 10,
    };
    graphs[BULK] = (0..bulk)
        .map(|i| match i % 16 {
            0 => random_triple(&mut rng, size),
            _ => id(i / 4, N, i % 4 * 1000 + rng.below(1000)),
        })
        .collect();
    Model(graphs)
}

/// `{ … }` around triples, in the graph `g`.
fn within(g: usize, triples: &str) -> String {
    match g {
        0 => format!("{triples} "),
        _ => format!("GRAPH ex:g{g} {{ {triples} }} "),
    }
}

fn data(g: usize, ids: &[Id]) -> String {
    let mut text = String::new();
    for t in ids {
        let q = quad(g, *t);
        text += &format!("{} {} {} . ", q.subject, q.predicate, q.object);
    }
    within(g, &text)
}

/// Update `i` of a store's life, as one request, applied to `model`.
fn update(seed: u64, i: u64, size: Size, model: &mut Model) -> String {
    let mut rng = Rng::new(seed, i);
    let operations = if rng.one_in(4) { 2 + rng.below(2) } else { 1 };
    let text: Vec<String> = (0..operations)
        .map(|_| operation(&mut rng, size, model))
        .collect();
    text.join(" ;\n")
}

fn operation(rng: &mut Rng, size: Size, Model(graphs): &mut Model) -> String {
    // The graphs that may be copied and dropped whole.
    let (a, b) = (rng.below(6) as usize, rng.below(6) as usize);
    let any = rng.below(GRAPHS as u64) as usize;
    let name = |g: usize| match g {
        0 => "DEFAULT".to_owned(),
        _ => format!("GRAPH ex:g{g}"),
    };
    let held: usize = graphs[..BULK].iter().map(BTreeSet::len).sum();
    // Drops and moves empty the graphs in the long run: fill them up again.
    let kind = if (held as u64) < size.subjects() * 2 {
        0
    } else {
        1 + rng.below(15)
    };
    match kind {
        0..=2 => {
            let (g, n) = match kind {
                0 => (a, size.subjects().min(60_000) * 2),
                1 if rng.one_in(3) => (any, 500 + rng.below(2500)),
                _ => (any, 1 + rng.below(30)),
            };
            let ids: Vec<Id> = (0..n).map(|_| random_triple(rng, size)).collect();
            graphs[g].extend(&ids);
            format!("INSERT DATA {{ {} }}", data(g, &ids))
        }
        3 | 4 => {
            // Quads of the graph, and now and then one it may not have.
            let n = 1 + rng.below(60);
            let ids: Vec<Id> = (0..n)
                .map(|_| {
                    let t = random_triple(rng, size);
                    match graphs[any].range(t..).next() {
                        Some(&held) if !rng.one_in(8) => held,
                        _ => t,
                    }
                })
                .collect();
            for t in &ids {
                graphs[any].remove(t);
            }
            format!("DELETE DATA {{ {} }}", data(any, &ids))
        }
        5 | 6 => {
            // Numbers below a limit get higher: the new ones may be there already.
            let (limit, by) = (rng.below(100_000), 1 + rng.below(3000));
            let g = if size == Size::Big { a } else { any };
            let old: Vec<Id> = (graphs[g].iter().copied())
                .filter(|t| parts(*t).1 == N && parts(*t).2 < limit)
                .collect();
            for t in &old {
                graphs[g].remove(t);
            }
            graphs[g].extend(old.iter().map(|t| t + by));
            format!(
                "DELETE {{ {} }} INSERT {{ {} }} WHERE {{ {} FILTER(?v < {limit}) BIND(?v + {by} AS ?w) }}",
                within(g, "?s ex:n ?v"),
                within(g, "?s ex:n ?w"),
                within(g, "?s ex:n ?v"),
            )
        }
        7 | 8 => {
            // Geometries of a class go to another graph, under another predicate.
            let class = rng.below(5);
            let moved: Vec<Id> = (graphs[a].iter().copied())
                .filter(|t| {
                    let (s, p, _) = parts(*t);
                    p == WKT && graphs[a].contains(&id(s, TYPE, class))
                })
                .collect();
            for t in &moved {
                graphs[a].remove(t);
            }
            graphs[b].extend(moved.iter().map(|t| {
                let (s, _, v) = parts(*t);
                id(s, SHAPE, v)
            }));
            format!(
                "DELETE {{ {} }} INSERT {{ {} }} WHERE {{ {} }}",
                within(a, "?s geo:asWKT ?w"),
                within(b, "?s ex:shape ?w"),
                within(a, &format!("?s a ex:C{class} ; geo:asWKT ?w")),
            )
        }
        9 | 10 => {
            // A named graph without triples does not exist: `b` stays as it is (#2077).
            if a != b && (a == 0 || !graphs[a].is_empty()) {
                graphs[b] = graphs[a].clone();
            }
            format!("COPY SILENT {} TO {}", name(a), name(b))
        }
        11 | 12 => {
            if a != b && (a == 0 || !graphs[a].is_empty()) {
                graphs[b] = std::mem::take(&mut graphs[a]);
            }
            format!("MOVE SILENT {} TO {}", name(a), name(b))
        }
        13 | 14 => {
            let from = graphs[a].clone();
            graphs[b].extend(from);
            format!("ADD SILENT {} TO {}", name(a), name(b))
        }
        _ => {
            graphs[a].clear();
            let verb = if rng.one_in(2) { "DROP" } else { "CLEAR" };
            format!("{verb} SILENT {}", name(a))
        }
    }
}

fn store(engine: &Engine) -> &Store {
    match engine.store() {
        Dataset::TripleTrail(s) => s,
        _ => unreachable!("a tripletrail store"),
    }
}

/// The first variable of every solution.
fn column(engine: &Engine, query: &str) -> Vec<Term> {
    let QueryResults::Solutions(solutions) = engine
        .query(&format!("{PREFIXES}{query}"))
        .unwrap_or_else(|e| panic!("{query}: {e}"))
    else {
        panic!("not a SELECT: {query}")
    };
    solutions.map(|s| s.unwrap()[0].clone()).collect()
}

/// The distance of a geometry to a point, in degrees.
fn distance(v: u64, (px, py): (f64, f64)) -> f64 {
    let (x, y) = corner(v);
    let side = if cell(v).0 == 1 { SIDE * STEP } else { 0.0 };
    let off = |p: f64, from: f64| (from - p).max(p - from - side).max(0.0);
    off(px, x).hypot(off(py, y))
}

/// Checks box and nearest queries on the spatial index against a scan of the model, and the
/// index's size against one built from scratch. Returns how many box queries the index answered.
fn check_index(engine: &Engine, model: &Model, rng: &mut Rng) -> u64 {
    let index = engine.spatial_index().unwrap();
    let fresh = {
        // It looks the ids of a snapshot up in the store: no compaction may replace it now.
        let _reading = store(engine).reading();
        SpatialIndex::build(engine.store()).unwrap()
    };
    let count = |i: &SpatialIndex| (i.stats().geometries, i.stats().skipped);
    assert_eq!(
        count(&index),
        count(&fresh),
        "geometries and literals left out, of the index and of one built from scratch"
    );
    let mut by_index = 0;
    for g in 0..GRAPHS {
        let geometries = |predicate: u64| {
            (model.0[g].iter())
                .map(|t| parts(*t))
                .filter(move |(_, p, v)| *p == predicate && cell(*v).0 < 2)
        };
        // Boxes whose edges are between the cells' geometries, so that nothing is on an edge.
        let side = 1 + rng.below(400);
        let (x0, y0) = (rng.below(1000), rng.below(1000));
        let (x1, y1) = (x0 + side, y0 + side);
        let edge = |from: f64, c: f64| format!("{:.6}", from + c * STEP);
        let (w, e) = (edge(LON, x0 as f64 - 0.25), edge(LON, x1 as f64 + 0.25));
        let (s, n) = (edge(LAT, y0 as f64 - 0.25), edge(LAT, y1 as f64 + 0.25));
        for (p, name) in [(WKT, "geo:asWKT"), (SHAPE, "ex:shape")] {
            let query = format!(
                "SELECT ?s WHERE {{ {} FILTER(geof:sfIntersects(?w, \"POLYGON(({w} {s}, {e} {s}, {e} {n}, {w} {n}, {w} {s}))\"^^geo:wktLiteral)) }}",
                within(g, &format!("?s {name} ?w"))
            );
            let mut found: Vec<String> =
                column(engine, &query).iter().map(Term::to_string).collect();
            // Also when it left the test to the filter, as cheaper: counted in the summary.
            if engine.last_spatial_stats().filters > 0 {
                by_index += 1;
            }
            let mut expected: Vec<String> = geometries(p)
                .filter(|(_, _, v)| {
                    let (_, x, y) = cell(*v);
                    (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
                })
                .map(|(s, _, _)| iri(format_args!("s{s}")).to_string())
                .collect();
            found.sort();
            expected.sort();
            assert!(
                found == expected,
                "graph {g}: {} subjects found and {} expected by {query}",
                found.len(),
                expected.len()
            );
        }
        // The nearest ones, by distance: several geometries can be equally far.
        let point = (
            LON + (rng.below(1000) as f64 + 0.31) * STEP,
            LAT + (rng.below(1000) as f64 + 0.77) * STEP,
        );
        let query = format!(
            "SELECT ?w WHERE {{ {} }} ORDER BY (st:ST_Distance(?w, \"POINT({:.6} {:.6})\"^^geo:wktLiteral)) LIMIT 8",
            within(g, "?s geo:asWKT ?w"),
            point.0,
            point.1
        );
        let found: Vec<f64> = column(engine, &query)
            .into_iter()
            .map(|w| {
                let q = Quad::new(
                    iri("s0"),
                    NamedNode::new_unchecked(PREDICATES[WKT as usize]),
                    w,
                    GraphName::DefaultGraph,
                );
                distance(parts(number(&q).1).2, point)
            })
            .collect();
        let mut expected: Vec<f64> = geometries(WKT)
            .map(|(_, _, v)| distance(v, point))
            .collect();
        expected.sort_by(f64::total_cmp);
        expected.truncate(8);
        assert!(
            found.len() == expected.len()
                && found
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| (a - b).abs() < 1e-9),
            "graph {g}: distances {found:?}, expected {expected:?}, by {query}"
        );
    }
    by_index
}

fn check(engine: &Engine, model: &Model, rng: &mut Rng) -> u64 {
    let held = Model::read(store(engine));
    assert!(
        held == *model,
        "the store differs from the model: it{}",
        model.difference(&held)
    );
    check_index(engine, model, rng)
}

fn settings(size: Size) {
    if size != Size::Big {
        Store::set_runs_from(0);
        Store::set_idle_merge_after(Duration::from_millis(1));
    }
}

/// Prints a line for the parent: whole, and at once.
fn tell(line: &str) {
    let mut out = std::io::stdout().lock();
    out.write_all(format!("\n@{line}\n").as_bytes()).unwrap();
    out.flush().unwrap();
}

#[test]
#[ignore = "run by graph_operations_and_kills_match_a_model as a child process"]
fn graph_ops_child() {
    let Ok(dir) = std::env::var("TRIPLETRAIL_GRAPH_OPS_DIR") else {
        return;
    };
    let number = |name: &str| -> u64 { std::env::var(name).unwrap().parse().unwrap() };
    let (seed, from) = (
        number("TRIPLETRAIL_GRAPH_OPS_SEED"),
        number("TRIPLETRAIL_GRAPH_OPS_FROM"),
    );
    let size = Size::parse(&std::env::var("TRIPLETRAIL_GRAPH_OPS_SIZE").unwrap());
    settings(size);
    let engine = Engine::open_tripletrail(&dir).unwrap();
    let store = store(&engine);
    // The parent compared it with its model.
    let mut model = Model::read(store);
    let mut rng = Rng::new(seed, from | 1 << 40);
    if rng.one_in(2) {
        // Commits that checkpoint by themselves.
        store.set_checkpoint_log_size(1 << (12 + rng.below(12)));
    }
    if !rng.one_in(4) {
        // Now, so that the updates change it; else it is built or opened at the first check.
        engine.spatial_index().unwrap();
    }
    if rng.one_in(2) {
        // As a server: an index that is dropped is built again in the background.
        engine.warm_up();
    }
    let compacting = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let mut had_runs = false;
        for i in from..from + size.updates() {
            if rng.one_in(5) && !compacting.swap(true, Ordering::SeqCst) {
                if rng.one_in(3) {
                    // The index built again and again while the data is replaced.
                    scope.spawn(|| {
                        while compacting.load(Ordering::SeqCst) {
                            engine.invalidate();
                            engine.spatial_index().unwrap();
                            // A compaction waits for a build: leave it a gap.
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    });
                }
                scope.spawn(|| {
                    let outcome = engine
                        .compact(&OnlineCompaction::default(), &mut |step| {
                            tell(&format!("step {}", step.replace('\n', " ")));
                        })
                        .unwrap();
                    if let OnlineOutcome::GaveUp(why) = &outcome {
                        tell(&format!("count gave up: {why}"));
                    }
                    tell(match outcome {
                        OnlineOutcome::Compacted(_) => "count compactions",
                        OnlineOutcome::NothingToDo(_) => "count compactions with nothing to do",
                        OnlineOutcome::GaveUp(_) => "count compactions given up",
                    });
                    compacting.store(false, Ordering::SeqCst);
                });
            }
            let text = update(seed, i, size, &mut model);
            engine
                .update(&format!("{PREFIXES}{text}"))
                .unwrap_or_else(|e| panic!("update {i}: {e}\n{:.2000}", text));
            // Acknowledged: the parent may now count on it.
            tell(&format!("done {i}"));
            if rng.one_in(6) {
                store.checkpoint().unwrap();
                tell("count checkpoints");
                if rng.one_in(2) {
                    engine.wait_for_saved_index();
                }
            }
            let runs = store.run_count() > 0;
            if had_runs && !runs {
                tell("count merges");
            }
            had_runs = runs;
            if runs && rng.one_in(3) {
                // Idle for longer than it takes a merge to start.
                std::thread::sleep(Duration::from_millis(15));
            }
            if rng.one_in(12) {
                check(&engine, &model, &mut rng);
            }
        }
    });
    check(&engine, &model, &mut rng);
    engine.wait_for_saved_index();
    tell("end");
}

/// How a round ends.
#[derive(Clone, Copy, Debug)]
enum End {
    /// The child runs all its updates.
    Itself,
    /// Killed some microseconds after this many updates.
    AfterUpdates(u64, u64),
    /// Killed some microseconds after this many steps of online compactions.
    AfterSteps(u64, u64),
}

/// Runs one round in the store `dir` from update `from`: the updates acknowledged, and whether
/// the child was killed.
fn round(
    dir: &Path,
    seed: u64,
    size: Size,
    from: u64,
    end: End,
    counts: &mut BTreeMap<String, u64>,
) -> (u64, bool) {
    let errors = tripletrail_testdir::tempdir("graph-ops-errors");
    let errors = errors.join("stderr");
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "graph_ops_child",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("TRIPLETRAIL_GRAPH_OPS_DIR", dir)
        .env("TRIPLETRAIL_GRAPH_OPS_SEED", seed.to_string())
        .env("TRIPLETRAIL_GRAPH_OPS_FROM", from.to_string())
        .env("TRIPLETRAIL_GRAPH_OPS_SIZE", size.name())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(&errors).unwrap())
        .spawn()
        .unwrap();
    let (mut done, mut steps, mut ended, mut killed) = (from, 0, false, false);
    let mut last_step = None;
    let mut kill = |child: &mut std::process::Child, after: u64| {
        std::thread::sleep(Duration::from_micros(after));
        child.kill().unwrap(); // SIGKILL
        killed = true;
    };
    if let End::AfterUpdates(0, after) = end {
        kill(&mut child, after);
    }
    // A child that hangs is killed, which ends the loop below.
    let hung = Arc::new(AtomicBool::new(false));
    let (finished, wait) = std::sync::mpsc::channel::<()>();
    let watch = std::thread::spawn({
        let (hung, pid) = (Arc::clone(&hung), child.id().to_string());
        move || {
            if wait.recv_timeout(size.limit()) == Err(RecvTimeoutError::Timeout) {
                hung.store(true, Ordering::SeqCst);
                let _ = Command::new("kill").args(["-9", &pid]).status();
            }
        }
    });
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // To the end, also after a kill: what the child wrote before it counts.
    for line in lines.map_while(Result::ok) {
        let Some(line) = line.strip_prefix('@') else {
            continue;
        };
        if let Some(i) = line.strip_prefix("done ") {
            done = i.parse::<u64>().unwrap() + 1;
            if let End::AfterUpdates(n, after) = end
                && done == from + n
            {
                kill(&mut child, after);
            }
        } else if let Some(step) = line.strip_prefix("step ") {
            steps += 1;
            last_step = Some(step.to_owned());
            if let End::AfterSteps(n, after) = end
                && steps == n
            {
                kill(&mut child, after);
            }
        } else if let Some(what) = line.strip_prefix("count ") {
            *counts.entry(what.to_owned()).or_default() += 1;
            if what.starts_with("compactions") {
                last_step = None;
            }
        } else if line == "end" {
            ended = true;
        }
    }
    // Before the child is waited for: until then no other process can have its number.
    drop(finished);
    watch.join().unwrap();
    let status = child.wait().unwrap();
    // A panic of a thread in the background fails the round too.
    let errors = std::fs::read_to_string(&errors).unwrap_or_default();
    assert!(
        (status.success() && ended || killed && status.signal() == Some(SIGKILL))
            && !hung.load(Ordering::SeqCst)
            && !errors.contains("panicked at"),
        "the child failed{} after update {done} ({status}):\n{errors}",
        if hung.load(Ordering::SeqCst) {
            " to end in time"
        } else {
            ""
        }
    );
    // It may have ended before the kill.
    let killed = killed && status.signal() == Some(SIGKILL);
    if killed {
        *counts.entry("kills".into()).or_default() += 1;
        if last_step.is_some() {
            *counts
                .entry("kills during a compaction".into())
                .or_default() += 1;
        }
    }
    (done, killed)
}

/// The life of one store: loaded, then `rounds` rounds.
fn life(seed: u64, size: Size, rounds: u64, counts: &mut BTreeMap<String, u64>) {
    settings(size);
    let dir = tripletrail_testdir::tempdir("graph-ops");
    let mut model = base(seed, size);
    {
        let engine = Engine::open_tripletrail(&dir).unwrap();
        let quads = (0..GRAPHS).flat_map(|g| model.0[g].iter().map(move |t| quad(g, *t)));
        store(&engine).bulk_load_quads(quads).unwrap();
        store(&engine).checkpoint().unwrap();
    }
    let mut rng = Rng::new(seed, 1 << 41);
    let mut from = 0;
    for r in 0..rounds {
        // Up to 30 ms after an event, half of them within one.
        let most = if rng.one_in(2) { 1000 } else { 30_000 };
        let after = rng.below(most);
        let after = if size == Size::Small {
            after
        } else {
            after * 20
        };
        let end = match rng.below(4) {
            0 => End::Itself,
            1 => End::AfterSteps(1 + rng.below(6), after),
            _ => End::AfterUpdates(rng.below(size.updates()), after),
        };
        eprintln!(
            "seed {seed} ({}), round {r}: from update {from}, {} quads, {end:?}",
            size.name(),
            model.len()
        );
        let (done, killed) = round(&dir, seed, size, from, end, counts);
        for i in from..done {
            let before = (size != Size::Small).then(|| model.0[..BULK].to_vec());
            update(seed, i, size, &mut model);
            let changes = before.map_or(0, |b| {
                (b.iter().zip(&model.0))
                    .map(|(b, a)| b.symmetric_difference(a).count())
                    .sum()
            });
            if changes >= 1 << 16 {
                *counts
                    .entry("updates of over 65,536 quads".into())
                    .or_default() += 1;
            }
        }
        from = done;
        let engine = Engine::open_tripletrail(&dir).expect("the store opens after a round");
        let held = Model::read(store(&engine));
        if held != model {
            let lost = model.difference(&held);
            assert!(
                killed,
                "after {done} updates, all acknowledged, the store{lost}"
            );
            // The update that was running may be whole in the log.
            let text = update(seed, done, size, &mut model);
            assert!(
                held == model,
                "after {done} acknowledged updates the store{lost}\nand with the one that was \
                 running it{}\nwhich was {text:.500}",
                model.difference(&held)
            );
            from += 1;
            *counts
                .entry("updates kept that no one was told of".into())
                .or_default() += 1;
        }
        *counts.entry("box queries by the index".into()).or_default() +=
            check_index(&engine, &model, &mut rng);
        *counts.entry("rounds".into()).or_default() += 1;
    }
    *counts.entry("updates".into()).or_default() += from;
}

#[test]
fn graph_operations_and_kills_match_a_model() {
    if std::env::var("TRIPLETRAIL_STORE").as_deref() == Ok("oxigraph") {
        // The run of all tests on Oxigraph's store: this one is about ours alone.
        return;
    }
    let setting = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |v| v.parse().expect("a number"))
    };
    let rounds = setting("TRIPLETRAIL_GRAPH_OPS_ROUNDS", 20);
    let first = setting("TRIPLETRAIL_GRAPH_OPS_SEED", 1);
    let size = std::env::var("TRIPLETRAIL_GRAPH_OPS_SIZE").unwrap_or_else(|_| "mixed".into());
    let mut counts = BTreeMap::new();
    let (mut seed, mut left) = (first, rounds);
    while left > 0 {
        let size = match size.as_str() {
            "mixed" if seed.is_multiple_of(3) => Size::Fold,
            "mixed" => Size::Small,
            name => Size::parse(name),
        };
        let rounds = size.rounds().min(left);
        let lived = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            life(seed, size, rounds, &mut counts);
        }));
        if let Err(e) = lived {
            eprintln!(
                "seed {seed} failed; to run it again: TRIPLETRAIL_GRAPH_OPS_SEED={seed} \
                 TRIPLETRAIL_GRAPH_OPS_SIZE={} TRIPLETRAIL_GRAPH_OPS_ROUNDS={} \
                 cargo test -p tripletrail --test graph_ops_crash",
                size.name(),
                size.rounds()
            );
            std::panic::resume_unwind(e);
        }
        seed += 1;
        left -= rounds;
    }
    eprintln!("seeds {first} to {}: {counts:?}", seed - 1);
    if rounds >= 20 {
        // The run met what it is for.
        for what in [
            "kills",
            "checkpoints",
            "merges",
            "compactions",
            "box queries by the index",
        ] {
            assert!(
                counts.get(what).is_some_and(|n| *n > 0),
                "no {what} in {counts:?}"
            );
        }
    }
}
