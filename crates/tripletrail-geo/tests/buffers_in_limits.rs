//! The buffers of lines that meet in many places keep to the memory and the timeout of their query
//! (enterprise #321), and so do these lines cut where they meet, and the areas between them
//! (enterprise #288).

use oxigraph::model::{Literal, NamedNode, Term};
use std::alloc::{GlobalAlloc, Layout, System};
use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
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

fn wkt(kind: &str, text: &str) -> Term {
    let datatype = NamedNode::new("http://www.opengis.net/ont/geosparql#wktLiteral").unwrap();
    Literal::new_typed_literal(format!("{kind}({text})"), datatype).into()
}

fn list(points: impl IntoIterator<Item = (f64, f64)>) -> String {
    let points = points.into_iter().map(|(x, y)| format!("{x:.6} {y:.6}"));
    points.collect::<Vec<_>>().join(",")
}

/// The streets around `n` times `n` blocks of about 100 m, in parts from crossing to crossing.
fn streets(n: usize) -> Term {
    let corner = |x: usize, y: usize| {
        let off = |k: usize| (k * 7919 % 101) as f64 / 500.0;
        let (a, b) = (off(x * 31 + y * 17), off(x * 13 + y * 37));
        (
            4.0 + (x as f64 + a) * 0.0014,
            50.0 + (y as f64 + b) * 0.0009,
        )
    };
    let mut parts = Vec::new();
    for a in 0..n {
        for b in 0..=n {
            parts.push(format!("({})", list([corner(a, b), corner(a + 1, b)])));
            parts.push(format!("({})", list([corner(b, a), corner(b, a + 1)])));
        }
    }
    wkt("MULTILINESTRING", &parts.join(","))
}

/// `n` lines that nearly all cross each other.
fn crossing(n: usize) -> Term {
    let parts: Vec<String> = (0..n)
        .map(|i| {
            let y = |k: usize| (i * k % 9973) as f64 / 2000.0;
            format!("({})", list([(0.0, y(7919)), (5.0, 5.0 - y(7907))]))
        })
        .collect();
    wkt("MULTILINESTRING", &parts.join(","))
}

/// `n` squares, each over many others.
fn squares(n: usize) -> Term {
    let parts: Vec<String> = (0..n)
        .map(|i| {
            let (x, y) = (
                (i * 7919 % 9973) as f64 / 2000.0,
                (i * 7907 % 9967) as f64 / 2000.0,
            );
            let (a, b) = (x + 1.0, y + 1.0);
            format!("(({}))", list([(x, y), (a, y), (a, b), (x, b), (x, y)]))
        })
        .collect();
    wkt("MULTIPOLYGON", &parts.join(","))
}

/// A line through groups of `k` segments that all cross.
fn knots(n: usize, k: usize) -> Term {
    wkt(
        "LINESTRING",
        &list((0..n).map(|i| {
            let (group, turn) = (i / k, (i % k) as f64 * PI * (1.0 + 1.0 / k as f64));
            let (x, y) = ((group % 30) as f64 * 0.03, (group / 30) as f64 * 0.03);
            (x + 0.01 * turn.cos(), y + 0.01 * turn.sin())
        })),
    )
}

/// Areas of these sizes around one place, with `n` corners in the border of each.
fn towns(n: usize, sizes: &[f64]) -> Term {
    let area = |size: &f64| {
        let corner = |i: usize| {
            let turn = 2.0 * PI * (i % n) as f64 / n as f64;
            let r = size * (1.0 + 0.02 * (i % n % 2) as f64);
            (4.0 + r * turn.cos(), 50.0 + r * turn.sin())
        };
        format!("(({}))", list((0..=n).map(corner)))
    };
    let areas: Vec<_> = sizes.iter().map(area).collect();
    wkt("MULTIPOLYGON", &areas.join(","))
}

/// A line to and fro over most of the globe.
fn zigzag(n: usize) -> Term {
    wkt(
        "LINESTRING",
        &list((0..n).map(|i| {
            let x = if i % 2 == 0 { -170.0 } else { 170.0 };
            (x, -80.0 + 160.0 * i as f64 / n as f64)
        })),
    )
}

struct Run {
    value: Option<Term>,
    took: Duration,
    /// Whether it needed more memory than it might hold.
    over: bool,
    held: usize,
}

fn metres(g: &Term, r: f64) -> [Term; 3] {
    let metre = NamedNode::new("http://www.opengis.net/def/uom/OGC/1.0/metre").unwrap();
    [g.clone(), Literal::from(r).into(), metre.into()]
}

fn run(name: &str, arguments: &[Term], memory: usize, timeout: Duration) -> Run {
    let functions = tripletrail_geo::function_table();
    let (_, f) = functions
        .into_iter()
        .find(|(iri, _)| iri.as_str().ends_with(name))
        .unwrap();
    let start = Instant::now();
    let check: Check = Arc::new(move || start.elapsed() > timeout);
    let budget = Budget::new(memory);
    let control = Control::new(check).with_budget(Arc::clone(&budget));
    let before = HELD.load(Relaxed);
    PEAK.store(before, Relaxed);
    let value = limited(control, || f(arguments)).flatten();
    Run {
        value,
        took: start.elapsed(),
        over: budget.is_over(),
        held: PEAK.load(Relaxed) - before,
    }
}

const LONG: Duration = Duration::from_secs(600);

fn area(g: Term) -> f64 {
    let area = run("/metricArea", &[g], usize::MAX, LONG).value.unwrap();
    let Term::Literal(area) = area else { panic!() };
    area.value().parse().unwrap()
}

/// One test, since the memory of the whole process is counted.
#[test]
fn a_buffer_of_lines_that_meet_keeps_to_its_limits() {
    // With enough memory it is made at once, with less in parts, and the area is the same.
    let some = metres(&streets(24), 40.0);
    let whole = run("geosparql/buffer", &some, 1 << 30, LONG);
    let parts = run("geosparql/buffer", &some, 24 << 20, LONG);
    assert!(!whole.over && !parts.over);
    assert!(parts.held < 48 << 20, "{} bytes", parts.held);
    let (whole, parts) = (area(whole.value.unwrap()), area(parts.value.unwrap()));
    assert!((whole / parts - 1.0).abs() < 1e-4, "{whole} {parts}");

    // An area that lies in a larger one takes nothing from it.
    let smaller = |sizes: &[f64]| {
        let areas = metres(&towns(20_000, sizes), -1000.0);
        let run = run("geosparql/buffer", &areas, 1 << 30, LONG);
        area(run.value.expect("with enough memory"))
    };
    let (one, two) = (smaller(&[0.5]), smaller(&[0.5, 0.2]));
    assert!((one / two - 1.0).abs() < 1e-6, "{one} {two}");

    let soon = Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 2 });
    let timeout = Duration::from_millis(if cfg!(debug_assertions) { 2_000 } else { 500 });
    let degrees = |g: Term| vec![g, Literal::from(0.0005).into()];
    for (what, name, arguments) in [
        (
            "streets",
            "geosparql/buffer",
            metres(&streets(60), 150.0).to_vec(),
        ),
        ("knots", "#ST_Buffer", degrees(knots(20_000, 60))),
        ("larger knots", "#ST_Buffer", degrees(knots(20_000, 120))),
        (
            "wide, 1 m",
            "geosparql/buffer",
            metres(&zigzag(20_000), 1.0).to_vec(),
        ),
        (
            "wide, 1 km",
            "geosparql/buffer",
            metres(&zigzag(20_000), 1000.0).to_vec(),
        ),
    ] {
        for memory in [64 << 20, 256 << 20] {
            let run = run(name, &arguments, memory, timeout);
            let (took, held) = (run.took, run.held >> 20);
            println!("{what}: {took:.1?}, {held} MiB, {}", run.value.is_some());
            assert!(took < timeout + soon, "{what}: {took:?}");
            assert!(run.held < 2 * memory, "{what}: {held} MiB of {memory}");
        }
    }

    lines_that_meet();
}

/// The parts of lines that meet, and the areas between them.
fn lines_that_meet() {
    let soon = Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 2 });
    let short = Duration::from_millis(1_500);
    let small = 32 << 20;
    for name in [
        "#ST_Node",
        "#ST_UnaryUnion",
        "#ST_Polygonize",
        "#ST_BuildArea",
    ] {
        for (what, g) in [("lines", crossing(2_000)), ("squares", squares(2_000))] {
            // Squares have no lines to cut, and their union is small.
            if what == "squares" && ["#ST_Node", "#ST_UnaryUnion"].contains(&name) {
                continue;
            }
            let little = run(name, std::slice::from_ref(&g), small, LONG);
            assert!(little.over && little.value.is_none(), "{name} of {what}");
            let held = little.held >> 20;
            assert!(little.held < 2 * small, "{name} of {what}: {held} MiB");
            let took = run(name, &[g], usize::MAX, short).took;
            assert!(took < short + soon, "{name} of {what}: {took:?}");
        }
        assert!(run(name, &[crossing(100)], small, LONG).value.is_some());
    }
}
