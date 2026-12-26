//! When the hidden sets of row rules are computed (enterprise #110): once for every request
//! that needs them at the same time, in the background after a write (reads are answered
//! from the previous generation meanwhile, never showing what the rules hide), and before the
//! first read when a server expects the rules. The compiler here is a stand-in for the
//! enterprise one: it hides every resource with an `ex:secret`, slowly, and counts its runs.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedNodeRef, Term};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::store::Snapshot;
use tripletrail::{
    Engine, Error, QueryOptions, RowCompiler, RowFilter, RowRule, RowRules, RowShapes,
    UpdateOptions,
};

const SECRET: NamedNodeRef<'_> = NamedNodeRef::new_unchecked("http://example.com/secret");
/// How long a compute takes.
const COMPUTE: Duration = Duration::from_millis(400);

static COMPUTES: AtomicUsize = AtomicUsize::new(0);
/// Computes take no time.
static FAST: AtomicBool = AtomicBool::new(false);
/// Computes go on until they are cancelled.
static ENDLESS: AtomicBool = AtomicBool::new(false);

struct Slow;

impl Slow {
    fn hidden(snapshot: &Snapshot, resources: Option<&[u64]>) -> RowFilter {
        let mut filter = RowFilter::new();
        for q in snapshot.quads_for_pattern(None, Some(SECRET), None, None) {
            if let Some(id) = snapshot.term_id(q.subject.as_ref().into())
                && resources.is_none_or(|r| r.contains(&id.0))
            {
                filter.hide_resource(id, true);
            }
        }
        filter
    }
}

impl RowCompiler for Slow {
    fn check(&self, _: &Graph, _: &[RowRule]) -> Result<(), String> {
        Ok(())
    }

    fn compile(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<RowFilter, Error> {
        COMPUTES.fetch_add(1, Ordering::SeqCst);
        if ENDLESS.load(Ordering::SeqCst) {
            while !cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(tripletrail::oxigraph::sparql::QueryEvaluationError::Cancelled.into());
        }
        if !FAST.load(Ordering::SeqCst) {
            std::thread::sleep(COMPUTE);
        }
        Ok(Self::hidden(snapshot, None))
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
        Ok(Self::hidden(snapshot, Some(resources)))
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

/// The tests share the counter: one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn engine(name: &str) -> (tripletrail_testdir::TestDir, Engine) {
    tripletrail::install_row_compiler(Box::new(Slow));
    let dir = tripletrail_testdir::tempdir(name);
    let engine = Engine::open_tripletrail(&*dir).unwrap();
    engine
        .update(
            "PREFIX ex: <http://example.com/>
             INSERT DATA { ex:a ex:name \"a\" . ex:b ex:name \"b\" . ex:b ex:secret true }",
        )
        .unwrap();
    (dir, engine)
}

fn rules(agent: &str) -> RowRules {
    RowRules {
        shapes: Arc::new(RowShapes::new(Graph::new())),
        rules: vec![RowRule::VisibleIf {
            shape: Term::NamedNode(NamedNode::new_unchecked("http://example.com/Shape")),
            references: true,
        }],
        agent: Some(agent.to_owned()),
        graphs: None,
    }
}

/// The names the caller under `rules` sees, sorted.
fn names(engine: &Engine, rules: &RowRules) -> Vec<String> {
    let options = QueryOptions {
        row_rules: Some(rules.clone()),
        ..QueryOptions::default()
    };
    let QueryResults::Solutions(solutions) = engine
        .query_with_options(
            "SELECT ?n WHERE { ?s <http://example.com/name> ?n }",
            options,
        )
        .unwrap()
    else {
        panic!("not solutions");
    };
    let mut out: Vec<String> = solutions
        .map(|s| match s.unwrap().get("n") {
            Some(Term::Literal(l)) => l.value().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect();
    out.sort();
    out
}

/// Waits until `f` holds, for up to ten computes.
fn eventually(f: impl Fn() -> bool) {
    let deadline = Instant::now() + COMPUTE * 10;
    while !f() {
        assert!(Instant::now() < deadline, "not within {:?}", COMPUTE * 10);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn concurrent_first_requests_compute_once() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-compute-once");
    let rules = rules("http://example.com/concurrent");
    let before = COMPUTES.load(Ordering::SeqCst);
    let start = Arc::new(Barrier::new(8));
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let (engine, rules, start) = (engine.clone(), rules.clone(), Arc::clone(&start));
            std::thread::spawn(move || {
                start.wait();
                names(&engine, &rules)
            })
        })
        .collect();
    for r in readers {
        assert_eq!(r.join().unwrap(), ["a"]);
    }
    assert_eq!(COMPUTES.load(Ordering::SeqCst) - before, 1);
}

#[test]
fn reads_after_a_write_are_answered_from_the_previous_generation() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-previous-generation");
    let rules = rules("http://example.com/reader");
    assert_eq!(names(&engine, &rules), ["a"]);
    let before = COMPUTES.load(Ordering::SeqCst);
    // A writer without rules adds a visible and a hidden resource, and hides `a`.
    engine
        .update(
            "PREFIX ex: <http://example.com/>
             INSERT DATA { ex:c ex:name \"c\" . ex:d ex:name \"d\" . ex:d ex:secret true .
                           ex:a ex:secret true }",
        )
        .unwrap();
    // Reads meanwhile are not held up by the compute, and see the data as it was.
    let mut seen = Vec::new();
    while COMPUTES.load(Ordering::SeqCst) == before || seen.len() < 5 {
        let t = Instant::now();
        let got = names(&engine, &rules);
        assert!(t.elapsed() < COMPUTE / 2, "a read waited {:?}", t.elapsed());
        assert!(!got.contains(&"d".to_owned()) && !got.contains(&"b".to_owned()));
        seen.push(got);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen[0], ["a"]);
    // Then the new generation, with one compute for all those reads.
    eventually(|| names(&engine, &rules) == ["c"]);
    assert_eq!(COMPUTES.load(Ordering::SeqCst) - before, 1);
    // A describe reads the same way.
    let view = engine.row_view(&rules).unwrap();
    assert!(
        view.quads_for_pattern(
            Some(NamedNodeRef::new_unchecked("http://example.com/d").into()),
            None,
            None,
            None
        )
        .next()
        .is_none()
    );
}

#[test]
fn a_writer_under_rules_reads_its_write() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-read-your-write");
    let rules = rules("http://example.com/writer");
    assert_eq!(names(&engine, &rules), ["a"]);
    engine
        .update_with_options(
            "INSERT DATA { <http://example.com/e> <http://example.com/name> \"e\" }",
            &UpdateOptions {
                row_rules: Some(rules.clone()),
                ..UpdateOptions::default()
            },
        )
        .unwrap();
    assert_eq!(names(&engine, &rules), ["a", "e"]);
}

#[test]
fn warmed_rules_are_ready_for_the_first_read() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-warm");
    let rules = rules("http://example.com/warm");
    let before = COMPUTES.load(Ordering::SeqCst);
    engine.warm_row_rules(rules.clone());
    eventually(|| COMPUTES.load(Ordering::SeqCst) > before);
    // The first read joins the compute or takes its filter.
    assert_eq!(names(&engine, &rules), ["a"]);
    std::thread::sleep(COMPUTE);
    assert_eq!(COMPUTES.load(Ordering::SeqCst) - before, 1);
    let t = Instant::now();
    assert_eq!(names(&engine, &rules), ["a"]);
    assert!(t.elapsed() < COMPUTE / 2);
}

#[test]
fn a_short_recompute_is_waited_for() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-short-recompute");
    let rules = rules("http://example.com/short");
    assert_eq!(names(&engine, &rules), ["a"]);
    FAST.store(true, Ordering::SeqCst);
    // Another caller's write is read right after it.
    engine
        .update("INSERT DATA { <http://example.com/f> <http://example.com/name> \"f\" }")
        .unwrap();
    let got = names(&engine, &rules);
    FAST.store(false, Ordering::SeqCst);
    assert_eq!(got, ["a", "f"]);
}

#[test]
fn each_reader_sees_a_write_within_one_compute_of_its_own_rules() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-many-rule-sets");
    // Eight agents with rules of their own, each kept for the next write.
    let agents: Vec<RowRules> = (0..8)
        .map(|i| rules(&format!("http://example.com/agent{i}")))
        .collect();
    let readers: Vec<_> = agents
        .iter()
        .map(|r| {
            let (engine, r) = (engine.clone(), r.clone());
            std::thread::spawn(move || names(&engine, &r))
        })
        .collect();
    for r in readers {
        assert_eq!(r.join().unwrap(), ["a"]);
    }
    engine
        .update("INSERT DATA { <http://example.com/a> <http://example.com/secret> true }")
        .unwrap();
    let start = Instant::now();
    // Each agent asks until it sees the write (`a` hidden): every one within about one compute
    // of its own rules, not after the others' in turn.
    let readers: Vec<_> = agents
        .into_iter()
        .map(|r| {
            let engine = engine.clone();
            std::thread::spawn(move || {
                while names(&engine, &r) != Vec::<String>::new() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                start.elapsed()
            })
        })
        .collect();
    for r in readers {
        let took = r.join().unwrap();
        assert!(took < COMPUTE * 2, "a reader saw the write after {took:?}");
    }
}

#[test]
fn steady_writes_keep_the_computes_of_one_reader_bounded() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-steady-writes");
    let rules = rules("http://example.com/steady");
    assert_eq!(names(&engine, &rules), ["a"]);
    let before = COMPUTES.load(Ordering::SeqCst);
    let run = COMPUTE * 5;
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (engine, stop) = (engine.clone(), Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut i = 0;
            while !stop.load(Ordering::SeqCst) {
                engine
                    .update(&format!(
                        "INSERT DATA {{ <http://example.com/w{i}> <http://example.com/n> {i} }}"
                    ))
                    .unwrap();
                i += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };
    let start = Instant::now();
    let mut reads = 0;
    while start.elapsed() < run {
        assert_eq!(names(&engine, &rules), ["a"]);
        reads += 1;
    }
    stop.store(true, Ordering::SeqCst);
    writer.join().unwrap();
    // At most one compute a read started and one of the refresh after writes run at a time:
    // about two per compute's length, not one per read.
    let computes = COMPUTES.load(Ordering::SeqCst) - before;
    assert!(computes <= 12, "{computes} computes for {reads} reads");
    assert!(reads > 20, "{reads}");
    // Let the last computes land before the next test counts.
    std::thread::sleep(COMPUTE * 2);
}

#[test]
fn a_background_compute_that_takes_too_long_stops_and_is_not_repeated() {
    let _serial = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_dir, engine) = engine("rows-too-long");
    let rules = rules("http://example.com/endless");
    assert_eq!(names(&engine, &rules), ["a"]);
    let before = COMPUTES.load(Ordering::SeqCst);
    let limit = Duration::from_secs(2);
    tripletrail::set_background_row_rules_limit(limit);
    ENDLESS.store(true, Ordering::SeqCst);
    let add = |name: &str| {
        engine
            .update(&format!(
                "PREFIX ex: <http://example.com/> INSERT DATA {{ ex:{name} ex:name \"{name}\" }}"
            ))
            .unwrap();
    };
    add("c");
    eventually(|| COMPUTES.load(Ordering::SeqCst) > before);
    std::thread::sleep(limit + Duration::from_millis(300));
    // It stopped: neither a write nor a read starts it again, and reads are answered.
    add("d");
    let started = COMPUTES.load(Ordering::SeqCst);
    assert_eq!(names(&engine, &rules), ["a"]);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(COMPUTES.load(Ordering::SeqCst), started);
    // After as long again it is tried once more, for a read.
    ENDLESS.store(false, Ordering::SeqCst);
    std::thread::sleep(limit);
    eventually(|| names(&engine, &rules) == ["a", "c", "d"]);
    tripletrail::set_background_row_rules_limit(Duration::from_secs(1800));
}
