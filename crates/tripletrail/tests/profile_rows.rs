//! The profile of a view under row rules is brought up to date after a write from what the
//! write touched (enterprise#360): after any writes it is the one made from scratch. The
//! compiler is a stand-in for the enterprise one: it hides every resource with an `ex:secret`,
//! and the geometry link and the kind of those with an `ex:private`.

use std::fmt::Write as _;
use std::sync::Arc;
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedNodeRef, Term};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::store::{Dataset, Snapshot};
use tripletrail::{
    DatasetProfile, Engine, Error, ProfileOptions, QueryOptions, ReadableGraphs, RowCompiler,
    RowFilter, RowRule, RowRules, RowShapes,
};

const PREFIXES: &str = "PREFIX ex: <http://example.com/>
    PREFIX geo: <http://www.opengis.net/ont/geosparql#>\n";

struct Instant;

impl Instant {
    fn filter(snapshot: &Snapshot, resources: Option<&[u64]>) -> RowFilter {
        let named = |name: &str| NamedNode::new_unchecked(format!("http://example.com/{name}"));
        let link = NamedNodeRef::new_unchecked("http://www.opengis.net/ont/geosparql#hasGeometry");
        let subjects = |p: &str| {
            let p = named(p);
            let quads = snapshot.quads_for_pattern(None, Some(p.as_ref()), None, None);
            let ids = quads.filter_map(|q| snapshot.term_id(q.subject.as_ref().into()));
            ids.filter(|id| resources.is_none_or(|r| r.contains(&id.0)))
                .collect::<Vec<_>>()
        };
        let mut filter = RowFilter::new();
        for s in subjects("secret") {
            filter.hide_resource(s, true);
        }
        for s in subjects("private") {
            for p in [link, named("kind").as_ref()] {
                if let Some(p) = snapshot.term_id(p.into()) {
                    filter.hide_predicate_on(s, p);
                }
            }
        }
        filter
    }
}

impl RowCompiler for Instant {
    fn check(&self, _: &Graph, _: &[RowRule]) -> Result<(), String> {
        Ok(())
    }

    fn compile(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        _: &(dyn Fn() -> bool + Sync),
    ) -> Result<RowFilter, Error> {
        Ok(Self::filter(snapshot, None))
    }

    fn compile_incremental(
        &self,
        _: &Snapshot,
        _: &RowRules,
        _: &RowFilter,
        _: &[u64],
        _: &[u64],
        _: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<RowFilter>, Error> {
        Ok(None)
    }

    fn judge(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        resources: &[u64],
        _: &(dyn Fn() -> bool + Sync),
    ) -> Result<RowFilter, Error> {
        Ok(Self::filter(snapshot, Some(resources)))
    }

    fn judge_editable(
        &self,
        _: &Snapshot,
        _: &RowRules,
        _: &[u64],
        _: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<RowFilter>, Error> {
        Ok(None)
    }
}

/// The rules with shapes of their own: what is kept for others' is not theirs.
fn rules() -> RowRules {
    RowRules {
        shapes: Arc::new(RowShapes::new(Graph::new())),
        rules: vec![RowRule::VisibleIf {
            shape: Term::NamedNode(NamedNode::new_unchecked("http://example.com/Shape")),
            references: true,
        }],
        agent: None,
        graphs: None,
    }
}

/// Small samples, so that most is told from the whole classes.
const OPTIONS: ProfileOptions = ProfileOptions {
    sample: 4,
    path_sample: 2,
    max_classes: 100,
};

/// The profile of the data as it is under `rules`: for those asked for before it follows the
/// writes, for new ones it is made from scratch.
fn profile(
    engine: &Engine,
    rules: &RowRules,
    readable: Option<&ReadableGraphs>,
    generation: Option<u64>,
) -> Arc<DatasetProfile> {
    loop {
        let profile = engine
            .dataset_profile_of(OPTIONS, readable, Some(rules))
            .unwrap();
        // A read may be of the data before the last write, until its rules are judged.
        if generation.is_none() || profile.generation == generation {
            return profile;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Instances per class as a query counts them.
fn counted(engine: &Engine, rules: &RowRules) -> Vec<(String, u64)> {
    let options = QueryOptions {
        row_rules: Some(rules.clone()),
        ..QueryOptions::default()
    };
    let query = "SELECT ?c (COUNT(DISTINCT ?s) AS ?n) {
        { ?s a ?c } UNION { GRAPH ?g { ?s a ?c } } } GROUP BY ?c";
    let Ok(QueryResults::Solutions(rows)) = engine.query_with_options(query, options) else {
        panic!("no rows")
    };
    let mut out: Vec<(String, u64)> = rows
        .map(|r| {
            let r = r.unwrap();
            let Some(Term::Literal(n)) = r.get("n") else {
                panic!("no count")
            };
            (r.get("c").unwrap().to_string(), n.value().parse().unwrap())
        })
        .collect();
    out.sort();
    out
}

#[test]
fn a_profile_after_any_writes_is_the_one_made_from_scratch() {
    tripletrail::install_row_compiler(Box::new(Instant));
    let seeds: Vec<u64> = match std::env::var("SEEDS") {
        Ok(n) => (1..=n.parse().unwrap()).collect(),
        Err(_) => (1..=6).collect(),
    };
    let mut followed = 0;
    for seed in seeds {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut random = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % n
        };
        let engine = Engine::new_tripletrail();
        let mut data = String::new();
        // Features with one code each, a class above theirs, and a geometry node each.
        for i in 0..40 {
            let _ = writeln!(
                data,
                "ex:f{i} a ex:C{}, ex:All ; ex:kind \"k{}\" ; ex:n {i} ; geo:hasGeometry ex:g{i} .
                 ex:g{i} a geo:Geometry ; geo:asWKT \"POINT({i} 1)\"^^geo:wktLiteral .",
                i % 2,
                i % 3
            );
        }
        engine
            .update(&format!("{PREFIXES} INSERT DATA {{ {data} }}"))
            .unwrap();
        let graphs = ReadableGraphs {
            default_graph: true,
            named: vec![NamedNode::new_unchecked("http://example.com/h0")],
        };
        let caller = rules();
        profile(&engine, &caller, None, None);
        profile(&engine, &caller, Some(&graphs), None);
        for round in 0..40 {
            let mut update = PREFIXES.to_owned();
            for _ in 0..=random(3) {
                let (f, g) = (random(44), random(44));
                let triple = match random(14) {
                    0 => format!("ex:f{f} ex:secret true"),
                    1 => format!("ex:f{f} ex:private true"),
                    2 => format!("ex:f{f} ex:kind \"k{}\"", random(3)),
                    3 => format!("ex:f{f} ex:kind \"new{}\"", random(30)),
                    4 => format!("ex:f{f} ex:n {}", random(44)),
                    5 => format!("ex:f{f} a ex:C{}", random(3)),
                    6 => format!("ex:f{f} a ex:All"),
                    7 => format!("ex:f{f} geo:hasGeometry ex:g{g}"),
                    8 => format!("ex:g{g} a geo:Geometry"),
                    9 => format!("ex:g{g} ex:secret true"),
                    10 => format!("ex:f{f} ex:kind \"{}\"", "long".repeat(80)),
                    11 => format!("ex:f{f} a ex:C0 , ex:All ; ex:kind \"k1\" ; ex:n {f}"),
                    12 => format!("ex:C{} ex:secret true", random(3)),
                    _ => format!("ex:f{f} a ex:Wider"),
                };
                let data = match random(4) {
                    0 => format!("GRAPH ex:h{} {{ {triple} }}", random(2)),
                    _ => triple,
                };
                let _ = match random(5) {
                    0 | 1 => writeln!(update, "INSERT DATA {{ {data} }} ;"),
                    2 | 3 => writeln!(update, "DELETE DATA {{ {data} }} ;"),
                    // All a feature or a geometry says of one property.
                    _ => {
                        let p = ["ex:kind", "a", "geo:hasGeometry", "ex:secret", "ex:private"];
                        let p = p[random(5) as usize];
                        writeln!(update, "DELETE WHERE {{ ex:f{f} {p} ?o }} ;")
                    }
                };
            }
            engine.update(&update).unwrap();
            let Dataset::TripleTrail(store) = engine.store() else {
                panic!("the tripletrail store")
            };
            let generation = Some(store.generation());
            for readable in [None, Some(&graphs)] {
                let before = engine.dataset_profiles_followed();
                let kept = profile(&engine, &caller, readable, generation);
                followed += engine.dataset_profiles_followed() - before;
                let fresh = profile(&engine, &rules(), readable, generation);
                assert_eq!(
                    format!("{kept:#?}"),
                    format!("{fresh:#?}"),
                    "seed {seed}, round {round}, after {update}"
                );
                if readable.is_none() {
                    let mut classes: Vec<(String, u64)> = kept
                        .classes
                        .iter()
                        .map(|c| (c.class.to_string(), c.instances))
                        .collect();
                    classes.sort();
                    assert_eq!(
                        classes,
                        counted(&engine, &caller),
                        "seed {seed}, round {round}"
                    );
                }
            }
        }
    }
    assert!(followed > 100, "only {followed} profiles followed a write");
}

/// A class is no umbrella any more once a class of its instances outgrows it, though no write
/// touched one of them.
#[test]
fn an_umbrella_ends_when_a_class_below_it_outgrows_it() {
    tripletrail::install_row_compiler(Box::new(Instant));
    let engine = Engine::new_tripletrail();
    let insert = |classes: &str, from: usize, to: usize| {
        let data: String = (from..to)
            .map(|i| {
                format!(
                    "ex:f{i} a {} . ",
                    classes.replace('#', &(i % 2).to_string())
                )
            })
            .collect();
        let update = format!("{PREFIXES} INSERT DATA {{ {data} }}");
        engine.update(&update).unwrap();
    };
    insert("ex:All, ex:C#", 0, 10);
    let caller = rules();
    let umbrella = || {
        let Dataset::TripleTrail(store) = engine.store() else {
            panic!("the tripletrail store")
        };
        let profile = profile(&engine, &caller, None, Some(store.generation()));
        let all = profile
            .classes
            .iter()
            .find(|c| c.class.as_str().ends_with("All"));
        all.unwrap().umbrella
    };
    assert!(umbrella());
    // A class that the sample has no instance of.
    insert("ex:All, ex:Late", 10, 12);
    assert!(umbrella());
    insert("ex:Late", 12, 30);
    assert!(!umbrella());
    assert_eq!(engine.dataset_profiles_followed(), 2);
}

/// A value that only a feature now hidden has leaves the code list of a profile that follows
/// the write, and comes back when the feature is shown again or goes when it is deleted.
#[test]
fn a_value_of_a_hidden_feature_leaves_a_kept_code_list() {
    tripletrail::install_row_compiler(Box::new(Instant));
    let engine = Engine::new_tripletrail();
    let mut data = String::new();
    for i in 0..40 {
        let _ = writeln!(data, "ex:f{i} a ex:C0 ; ex:kind \"k{}\" .", i % 2);
    }
    data.push_str("ex:f30 ex:kind \"rare\" .");
    engine
        .update(&format!("{PREFIXES} INSERT DATA {{ {data} }}"))
        .unwrap();
    let caller = rules();
    let Dataset::TripleTrail(store) = engine.store() else {
        panic!("the tripletrail store")
    };
    let listed = |rare: bool, what: &str| {
        let generation = Some(store.generation());
        let kept = format!("{:#?}", profile(&engine, &caller, None, generation));
        let fresh = format!("{:#?}", profile(&engine, &rules(), None, generation));
        assert_eq!(kept, fresh, "{what}");
        assert!(
            kept.contains("\\\"k1\\\"") || kept.contains("\"k1\""),
            "{what}: {kept}"
        );
        assert_eq!(kept.contains("rare"), rare, "{what}: {kept}");
    };
    listed(true, "at first");
    for (update, rare) in [
        ("INSERT DATA { ex:f30 ex:secret true }", false),
        ("DELETE DATA { ex:f30 ex:secret true }", true),
        ("DELETE DATA { ex:f30 ex:kind \"rare\" }", false),
    ] {
        engine.update(&format!("{PREFIXES} {update}")).unwrap();
        listed(rare, update);
    }
    assert_eq!(engine.dataset_profiles_followed(), 3);
}
