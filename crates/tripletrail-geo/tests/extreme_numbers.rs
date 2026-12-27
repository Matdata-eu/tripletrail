//! Every function of the table with numbers at the ends of their range (#2496): none may panic
//! in code of ours. The table turns a panic into an unbound value, so a query shows nothing;
//! a build that checks arithmetic for overflow, as this one and the fuzz job's, finds it here.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use oxigraph::model::{Literal, NamedNode, Term};
use tripletrail_geo::cancel::Control;
use tripletrail_geo::{WKT_LITERAL, function_table, limited};

/// Some functions do as many steps as they are told to, and stop with their query.
const TIMEOUT: Duration = Duration::from_millis(20);

/// Where the panics of ours were raised.
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn arguments() -> Vec<Term> {
    let mut out: Vec<Term> = [
        "POLYGON((0 0, 4 0, 4 4, 0 4, 0 0), (1 1, 2 1, 2 2, 1 2, 1 1))",
        "LINESTRING Z(0 0 0, 1 1 1, 2 0 1)",
        "GEOMETRYCOLLECTION(POINT(0 0), POLYGON((0 0, 1 0, 1 1, 0 0)))",
    ]
    .map(|s| Literal::new_typed_literal(s, WKT_LITERAL).into())
    .into();
    out.extend([i64::MIN, i64::MAX, -1, 0, 1].map(|n| Term::from(Literal::from(n))));
    out.extend([f64::MAX, f64::NAN, 1e18].map(|n| Term::from(Literal::from(n))));
    // A geohash, an encoded line, a point as WKB.
    out.extend(
        [
            "u15",
            "_p~iF~ps|U",
            "0101000000000000000000F03F0000000000000040",
        ]
        .map(|s| Term::from(Literal::from(s))),
    );
    out.push(NamedNode::new_unchecked("http://www.opengis.net/def/uom/OGC/1.0/metre").into());
    out
}

#[test]
fn no_function_overflows() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(at) = info.location()
            && at.file().contains("tripletrail-geo")
        {
            PANICS.lock().unwrap().push(at.to_string());
        }
    }));
    let arguments = arguments();
    let n = arguments.len();
    let mut found = BTreeMap::new();
    for (name, f) in function_table() {
        for arity in 1..=3 {
            for k in 0..n.pow(arity) {
                let args: Vec<Term> = (0..arity)
                    .map(|i| arguments[k / n.pow(i) % n].clone())
                    .collect();
                let start = Instant::now();
                let stop = Control::new(Arc::new(move || start.elapsed() > TIMEOUT));
                let _ = limited(stop, || f(&args));
                for at in PANICS.lock().unwrap().drain(..) {
                    let args: Vec<String> = args.iter().map(ToString::to_string).collect();
                    found
                        .entry(at)
                        .or_insert(format!("{name}({})", args.join(", ")));
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    assert!(found.is_empty(), "{found:#?}");
}
