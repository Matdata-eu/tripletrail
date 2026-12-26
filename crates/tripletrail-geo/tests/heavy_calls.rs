//! Every function stops soon after its query's timeout and within its memory, however heavy the
//! value it is called with (enterprise #288). A new function is covered as it is registered.
//!
//! `TRIPLETRAIL_HEAVY=ST_Union,ST_3D* cargo test --release -p tripletrail-geo --test heavy_calls`
//! makes every call of some functions (`*` for all), one at a time, and checks their memory too.
//! Run that after a change to a function that loops: the limits of a debug build are wide.

use oxigraph::model::{Literal, NamedNode, Term};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tripletrail_geo::cancel::{Budget, Check, Control};
use tripletrail_geo::limited;

/// Counts the bytes that are held.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: the system's allocator, with a count beside it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let held = HELD.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(held, Relaxed);
        // SAFETY: as the caller promises.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Relaxed);
        // SAFETY: as the caller promises.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The timeout of a call, and how long after it the call may end.
const TIMEOUT: Duration = Duration::from_millis(50);
const SOON: Duration = Duration::from_millis(if cfg!(debug_assertions) {
    20_000
} else {
    1_500
});
/// A run over all functions gives each of them one in so many of the calls, others than its
/// neighbours: all of them take a quarter of an hour of computing.
const PART: usize = 11;
/// The memory of a query.
const MEMORY: usize = 200_000_000;

type Points = Vec<(f64, f64)>;

fn list(points: &[(f64, f64)]) -> String {
    let mut text = String::new();
    for (i, (x, y)) in points.iter().enumerate() {
        write!(text, "{}{x:.6} {y:.6}", if i > 0 { "," } else { "" }).unwrap();
    }
    text
}

/// Lines up and down (or bars, as one ring), `n` of them, or the same lying on their side.
fn comb(n: usize, lying: bool, ring: bool) -> String {
    let top = n as f64;
    let mut points = Points::new();
    for i in 0..n {
        let i = i as f64;
        points.extend([(i, 0.0), (i, top), (i + 0.5, top), (i + 0.5, 0.0)]);
    }
    if ring {
        points.extend([(top, -1.0), (0.0, -1.0), (0.0, 0.0)]);
    }
    for (x, y) in &mut points {
        (*x, *y) = (*x / 1000.0, *y / 1000.0);
        if lying {
            (*x, *y) = (*y + 0.000_01, *x + 0.000_013);
        }
    }
    list(&points)
}

fn squares(corners: impl Iterator<Item = (f64, f64)>, side: f64) -> String {
    let all: Vec<String> = corners
        .map(|(x, y)| {
            let (a, b) = (x + side, y + side);
            format!("(({}))", list(&[(x, y), (a, y), (a, b), (x, b), (x, y)]))
        })
        .collect();
    format!("MULTIPOLYGON({})", all.join(","))
}

/// The heavy geometries, by a short name.
fn geometries() -> Vec<(&'static str, String)> {
    let mut seed = 3_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % 1_000_000) as f64 / 200_000.0
    };
    let points: Points = (0..100_000).map(|_| (random(), random())).collect();
    let flipped: Points = points[..50_000].iter().map(|&(x, y)| (y, x)).collect();
    let crossing: Vec<String> = points[..6_000]
        .iter()
        .map(|&(x, y)| format!("({})", list(&[(x, y), (5.0 - y, x)])))
        .collect();
    vec![
        ("line", format!("LINESTRING({})", comb(2_000, false, false))),
        (
            "line across",
            format!("LINESTRING({})", comb(2_000, true, false)),
        ),
        ("bars", format!("POLYGON(({}))", comb(1_500, false, true))),
        (
            "bars across",
            format!("POLYGON(({}))", comb(1_500, true, true)),
        ),
        ("points", format!("MULTIPOINT({})", list(&points))),
        ("points flipped", format!("MULTIPOINT({})", list(&flipped))),
        (
            "overlapping squares",
            squares(points[..4_000].iter().copied(), 1.0),
        ),
        (
            "loose squares",
            squares(
                (0..10_000).map(|i| (f64::from(i % 100) / 20.0, f64::from(i / 100) / 20.0)),
                0.03,
            ),
        ),
        (
            "crossing lines",
            format!("MULTILINESTRING({})", crossing.join(",")),
        ),
        ("tangle", format!("LINESTRING({})", list(&points[..20_000]))),
    ]
}

/// What every function is called with.
fn calls() -> Vec<(String, Vec<Term>)> {
    let wkt = NamedNode::new_unchecked("http://www.opengis.net/ont/geosparql#wktLiteral");
    let geometries: Vec<(&str, Term)> = geometries()
        .into_iter()
        .map(|(name, text)| (name, Literal::new_typed_literal(text, wkt.clone()).into()))
        .collect();
    let g = |name: &str| {
        geometries
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap()
            .1
            .clone()
    };
    let number = |n: f64| -> Term { Literal::from(n).into() };
    let mut calls = Vec::new();
    for (name, geometry) in &geometries {
        calls.push(((*name).to_owned(), vec![geometry.clone()]));
    }
    for (a, b) in [
        ("line", "line across"),
        ("bars", "bars across"),
        ("points", "points flipped"),
        ("overlapping squares", "bars"),
        ("loose squares", "overlapping squares"),
        ("crossing lines", "line"),
        ("tangle", "line across"),
        ("points", "bars"),
        ("points", "tangle"),
    ] {
        calls.push((format!("{a}; {b}"), vec![g(a), g(b)]));
        calls.push((
            format!("{a}; {b}; 0.0001"),
            vec![g(a), g(b), number(0.0001)],
        ));
    }
    for name in ["line", "bars", "points"] {
        for n in [1e-9, 1e-4, 1e6, 1e11] {
            for more in 1..=3 {
                let mut arguments = vec![g(name)];
                arguments.extend([n, n, 1.0][..more].iter().map(|&n| number(n)));
                calls.push((format!("{name}; {n:e} and {more} numbers"), arguments));
            }
        }
    }
    let text = Literal::new_simple_literal("Ag8@".repeat(20_000));
    calls.push(("a long text".to_owned(), vec![text.into()]));
    calls
}

#[test]
fn every_function_stops_with_its_query() {
    let only = std::env::var("TRIPLETRAIL_HEAVY").ok();
    let wanted = |name: &str| {
        only.as_ref().is_none_or(|only| {
            only.split(',').any(|o| match o.strip_suffix('*') {
                Some(start) => name.starts_with(start),
                None => name == o,
            })
        })
    };
    let mut functions: Vec<_> = tripletrail_geo::function_table()
        .into_iter()
        .map(|(iri, f)| {
            let space = if iri.as_str().contains("opengis") {
                "geof:"
            } else {
                ""
            };
            let local = iri.as_str().rsplit(['/', '#']).next().unwrap();
            (format!("{space}{local}"), f)
        })
        .filter(|(name, _)| wanted(name))
        .collect();
    // An aggregate is called with all of its values at once.
    for (iri, make) in tripletrail_geo::aggregate_functions() {
        let name = format!(
            "aggregate:{}",
            iri.as_str().rsplit(['/', '#']).next().unwrap()
        );
        if wanted(&name) {
            let call = move |values: &[Term]| {
                let mut aggregate = make();
                for value in values {
                    aggregate.accumulate(value.clone());
                }
                aggregate.finish()
            };
            functions.push((name, Arc::new(call)));
        }
    }
    functions.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!functions.is_empty());
    let calls = calls();
    let late = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    let threads = if only.is_some() {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    };
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let number = next.fetch_add(1, Relaxed);
                    let Some((name, f)) = functions.get(number) else {
                        break;
                    };
                    let part = if only.is_some() { 1 } else { PART };
                    for (label, arguments) in calls.iter().skip(number % part).step_by(part) {
                        if only.is_some() {
                            println!("CALL {name}({label})");
                        }
                        let start = Instant::now();
                        let check: Check = Arc::new(move || start.elapsed() > TIMEOUT);
                        let budget = Budget::new(MEMORY);
                        let control = Control::new(check).with_budget(Arc::clone(&budget));
                        let before = HELD.load(Relaxed);
                        PEAK.store(before, Relaxed);
                        limited(control, || f(arguments));
                        let took = start.elapsed();
                        let megabytes = PEAK.load(Relaxed).saturating_sub(before) / 1_000_000;
                        let too_much = threads == 1 && megabytes > 2 * MEMORY / 1_000_000;
                        if took > TIMEOUT + SOON || too_much {
                            let line = format!("{name}({label}): {took:.1?}, {megabytes} MB");
                            if only.is_some() {
                                println!("LATE {line}");
                            }
                            late.lock().unwrap().push(line);
                        }
                    }
                }
            });
        }
    });
    let late = late.into_inner().unwrap();
    assert!(late.is_empty(), "{}", late.join("\n"));
}
