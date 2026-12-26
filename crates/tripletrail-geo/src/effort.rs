//! What an operation of the `geo` crate takes, estimated before it starts.
//!
//! `relate`, the overlays (`intersection`, `union`, ...) and `buffer` are one call each, which
//! looks neither at the query's timeout nor at its memory. What they hold, and how long they run,
//! follows the pairs of segments that cross: two lines of a few thousand segments can cross
//! millions of times. The functions here count these pairs first, stopping early, and refuse an
//! operation that would take more than the query may hold. The query then ends with an error,
//! whatever the expression around it does, so the value given instead is never seen.
//!
//! An operation outside a query's function call and outside a [`cancel::scope`] with a budget
//! is never refused: there is nothing that would tell.

use crate::cancel;
use geo::relate::IntersectionMatrix;
use geo::{
    BooleanOps, BoundingRect, Buffer, Coord, CoordsIter, Distance, Euclidean, Geometry, LineString,
    LinesIter, MultiLineString, MultiPolygon, Relate,
};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

/// What a crossing takes at most, in bytes, and with it a few microseconds.
const RELATE: usize = 1300;
const OVERLAY: usize = 320;
const BUFFER: usize = 400;
/// What a segment takes besides.
const SEGMENT: usize = 600;

/// What the crossings of one operation may take, whatever the query may hold: about five seconds.
pub const MOST: usize = 1 << 30;

type Segment = [Coord<f64>; 2];

/// What the operation that runs on this thread may take.
#[derive(Clone, Copy)]
enum Limit {
    /// A call of the evaluator, or of a service, with what it may hold.
    Call(usize),
    Scope,
}

impl Limit {
    /// `None` when there is nothing that would tell of a refusal.
    fn current() -> Option<Self> {
        match spareval::custom_function_memory_left() {
            Some(left) => Some(Self::Call(left)),
            None => cancel::has_budget().then_some(Self::Scope),
        }
    }

    /// How many crossings of `each` bytes to count before the answer is known.
    fn crossings(self, each: usize) -> usize {
        match self {
            Self::Call(left) => left.min(MOST) / each,
            Self::Scope => MOST / each,
        }
    }

    /// Whether an operation on `segments` that cross `crossings` times may start.
    fn admits(self, segments: usize, crossings: usize, each: usize) -> bool {
        let crossings = crossings.saturating_mul(each);
        let bytes = crossings.saturating_add(segments.saturating_mul(SEGMENT));
        match self {
            Self::Call(left) if bytes > left => {
                spareval::custom_function_out_of_memory(None);
                false
            }
            Self::Call(_) if crossings > MOST => {
                spareval::custom_function_out_of_memory(Some(MOST));
                false
            }
            Self::Call(_) => true,
            Self::Scope => cancel::fits(bytes) && (crossings <= MOST || cancel::fits(usize::MAX)),
        }
    }
}

/// `a.relate(b)`.
pub(crate) fn relate(a: &Geometry<f64>, b: &Geometry<f64>) -> IntersectionMatrix {
    if may_relate(a, b, None) {
        a.relate(b)
    } else {
        apart()
    }
}

/// Whether the query may hold `bytes` for a while: asked while a result grows.
pub(crate) fn fits(bytes: usize) -> bool {
    match Limit::current() {
        Some(limit) => limit.admits(0, bytes, 1),
        None => true,
    }
}

/// The matrix given for a refused `relate`.
pub(crate) fn apart() -> IntersectionMatrix {
    "FFFFFFFF2".parse().unwrap_or_else(|_| unreachable!())
}

/// Whether `a.relate(b)` may run; `own` keeps the crossings of `a` with itself.
pub(crate) fn may_relate(
    a: &Geometry<f64>,
    b: &Geometry<f64>,
    own: Option<&std::cell::OnceCell<usize>>,
) -> bool {
    let Some(limit) = Limit::current() else {
        return true;
    };
    let (na, nb) = (a.coords_count(), b.coords_count());
    // Each side is searched twice for where it crosses itself.
    let most = limit.crossings(RELATE);
    if (na + nb).saturating_mul(na + nb) <= most {
        return true;
    }
    let (sa, sb) = (segments(a), segments(b));
    let count = || own_crossings(&sa, most);
    let in_a = own.map_or_else(count, |own| *own.get_or_init(count));
    let crossings = 2 * (in_a + own_crossings(&sb, most)) + crossings(&sa, &sb, most);
    limit.admits(na + nb, crossings, RELATE) && !cancel::stopped_now()
}

/// Whether an overlay of areas or lines with these segments may run.
fn may_overlay<'a, A, B>(a: &'a A, b: &'a B) -> bool
where
    A: LinesIter<'a, Scalar = f64>,
    B: LinesIter<'a, Scalar = f64>,
{
    let Some(limit) = Limit::current() else {
        return true;
    };
    let most = limit.crossings(OVERLAY);
    let n = a.lines_iter().count() + b.lines_iter().count();
    if n.saturating_mul(n) / 2 <= most {
        return true;
    }
    let all: Vec<Segment> = a
        .lines_iter()
        .chain(b.lines_iter())
        .map(|l| [l.start, l.end])
        .collect();
    limit.admits(n, own_crossings(&all, most), OVERLAY) && !cancel::stopped_now()
}

/// Defines each overlay of the `geo` crate with the estimate before it.
macro_rules! overlays {
    ($($name:ident),*) => {$(
        pub(crate) fn $name<A, B>(a: &A, b: &B) -> MultiPolygon<f64>
        where
            A: BooleanOps<Scalar = f64> + for<'a> LinesIter<'a, Scalar = f64>,
            B: BooleanOps<Scalar = f64> + for<'a> LinesIter<'a, Scalar = f64>,
        {
            if may_overlay(a, b) {
                a.$name(b)
            } else {
                MultiPolygon(Vec::new())
            }
        }
    )*};
}
overlays!(intersection, union, difference, xor);

/// `area.clip(lines, invert)`.
pub(crate) fn clip<A>(area: &A, lines: &MultiLineString<f64>, invert: bool) -> MultiLineString<f64>
where
    A: BooleanOps<Scalar = f64> + for<'a> LinesIter<'a, Scalar = f64>,
{
    if may_overlay(area, lines) {
        area.clip(lines, invert)
    } else {
        MultiLineString(Vec::new())
    }
}

/// `g.buffer(r)`.
pub(crate) fn buffer(g: &Geometry<f64>, r: f64) -> MultiPolygon<f64> {
    if may_buffer(g, r) {
        g.buffer(r)
    } else {
        MultiPolygon(Vec::new())
    }
}

fn may_buffer(g: &Geometry<f64>, r: f64) -> bool {
    let Some(limit) = Limit::current() else {
        return true;
    };
    let extent = g.bounding_rect().map_or(0.0, |b| b.width().max(b.height()));
    // Circles far larger than what they are around nearly coincide, and take that much longer.
    let each = if r.abs() > 100.0 * extent {
        20 * BUFFER
    } else {
        BUFFER
    };
    let most = limit.crossings(each);
    let outline = outline(g, r);
    let n = outline.len();
    n.saturating_mul(n) / 2 <= most
        || limit.admits(n, own_crossings(&outline, most), each) && !cancel::stopped_now()
}

/// The distance in the plane. Two geometries of many parts are compared part by part, up to the
/// query's end: `geo` would look at every pair in one call.
pub(crate) fn distance(a: &Geometry<f64>, b: &Geometry<f64>) -> f64 {
    let least = |parts: &mut dyn Iterator<Item = Geometry<f64>>| {
        let mut least = f64::INFINITY;
        for part in parts {
            if least == 0.0 || cancel::stopped_now() {
                break;
            }
            least = least.min(distance(&part, b));
        }
        least
    };
    if a.coords_count().saturating_mul(b.coords_count()) < 1 << 20 {
        return Euclidean.distance(a, b);
    }
    match a {
        Geometry::MultiPoint(m) => least(&mut m.iter().map(|p| (*p).into())),
        Geometry::MultiLineString(m) => least(&mut m.iter().map(|l| l.clone().into())),
        Geometry::MultiPolygon(m) => least(&mut m.iter().map(|p| p.clone().into())),
        Geometry::GeometryCollection(c) => least(&mut c.iter().cloned()),
        _ => Euclidean.distance(a, b),
    }
}

/// The segments of a geometry; none for points.
fn segments(g: &Geometry<f64>) -> Vec<Segment> {
    fn add(g: &Geometry<f64>, out: &mut Vec<Segment>) {
        let mut push = |l: geo::Line<f64>| out.push([l.start, l.end]);
        match g {
            Geometry::Point(_) | Geometry::MultiPoint(_) => {}
            Geometry::Line(l) => push(*l),
            Geometry::LineString(l) => l.lines_iter().for_each(push),
            Geometry::MultiLineString(l) => l.lines_iter().for_each(push),
            Geometry::Polygon(p) => p.lines_iter().for_each(push),
            Geometry::MultiPolygon(p) => p.lines_iter().for_each(push),
            Geometry::Rect(r) => r.lines_iter().for_each(push),
            Geometry::Triangle(t) => t.lines_iter().for_each(push),
            Geometry::GeometryCollection(c) => c.iter().for_each(|g| add(g, out)),
        }
    }
    let mut out = Vec::new();
    add(g, &mut out);
    out
}

/// About the lines a buffer of `r` is made of, with eight segments to a circle: the sides moved
/// by `r`, an arc where the line turns away from a side, and two spokes where it turns to it.
fn outline(g: &Geometry<f64>, r: f64) -> Vec<Segment> {
    fn arc(c: Coord<f64>, r: f64, from: f64, turn: f64, out: &mut Vec<Segment>) {
        let n = (turn.abs() / FRAC_PI_4).ceil().max(1.0);
        let at = |i: f64| {
            let (sin, cos) = (from + turn * i / n).sin_cos();
            c + Coord { x: cos, y: sin } * r
        };
        for i in 0..n as usize {
            out.push([at(i as f64), at(i as f64 + 1.0)]);
        }
    }
    fn line(l: &LineString<f64>, r: f64, sides: &[f64], out: &mut Vec<Segment>) {
        let mut c = l.0.clone();
        c.dedup();
        let [first, .., last] = c[..] else {
            if let [only] = c[..] {
                arc(only, r, 0.0, TAU, out);
            }
            return;
        };
        let closed = sides.len() == 1;
        let direction = |i: usize| {
            let d = c[i + 1] - c[i];
            d.y.atan2(d.x)
        };
        let beside = |t: f64, side: f64| {
            Coord {
                x: -t.sin(),
                y: t.cos(),
            } * (r * side)
        };
        let n = c.len() - 1;
        for i in 0..n {
            let t = direction(i);
            for &side in sides {
                out.push([c[i] + beside(t, side), c[i + 1] + beside(t, side)]);
            }
            if i + 1 == n && !closed {
                continue;
            }
            let u = direction((i + 1) % n);
            let mut turn = u - t;
            if turn > PI {
                turn -= TAU;
            } else if turn < -PI {
                turn += TAU;
            }
            let at = c[i + 1];
            for &side in sides {
                if side * turn * r <= 0.0 {
                    arc(at, r, t + side * FRAC_PI_2, turn, out);
                } else {
                    out.push([at + beside(t, side), at]);
                    out.push([at, at + beside(u, side)]);
                }
            }
        }
        if !closed {
            arc(first, r, direction(0) + FRAC_PI_2, PI, out);
            arc(last, r, direction(n - 1) - FRAC_PI_2, PI, out);
        }
    }
    fn polygon(p: &geo::Polygon<f64>, r: f64, out: &mut Vec<Segment>) {
        use geo::Winding;
        for (ring, outer) in std::iter::once((p.exterior(), true))
            .chain(p.interiors().iter().map(|ring| (ring, false)))
        {
            // To the right of a ring that goes round to the left is outside it.
            let left = ring.is_ccw();
            line(ring, r, if left == outer { &[-1.0] } else { &[1.0] }, out);
        }
    }
    fn add(g: &Geometry<f64>, r: f64, out: &mut Vec<Segment>) {
        match g {
            Geometry::Point(p) => arc(p.0, r, 0.0, TAU, out),
            Geometry::MultiPoint(m) => m.iter().for_each(|p| arc(p.0, r, 0.0, TAU, out)),
            Geometry::Line(l) => line(&LineString(vec![l.start, l.end]), r, &[1.0, -1.0], out),
            Geometry::LineString(l) => line(l, r, &[1.0, -1.0], out),
            Geometry::MultiLineString(m) => m.iter().for_each(|l| line(l, r, &[1.0, -1.0], out)),
            Geometry::Polygon(p) => polygon(p, r, out),
            Geometry::MultiPolygon(m) => m.iter().for_each(|p| polygon(p, r, out)),
            Geometry::Rect(b) => polygon(&b.to_polygon(), r, out),
            Geometry::Triangle(t) => polygon(&t.to_polygon(), r, out),
            Geometry::GeometryCollection(c) => c.iter().for_each(|g| add(g, r, out)),
        }
    }
    let mut out = Vec::new();
    add(g, r, &mut out);
    out
}

/// How many pairs of `segments` cross, or a number past `most`. Two that share an end do not
/// count: they follow each other.
fn own_crossings(segments: &[Segment], most: usize) -> usize {
    sweep(segments.iter().map(|s| (*s, false)).collect(), true, most)
}

/// [`own_crossings`] of the segments of `a` with those of `b`.
fn crossings(a: &[Segment], b: &[Segment], most: usize) -> usize {
    let bounds = |s: &[Segment]| {
        s.iter()
            .flatten()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, c| {
                [b[0].min(c.x), b[1].min(c.y), b[2].max(c.x), b[3].max(c.y)]
            })
    };
    let (ba, bb) = (bounds(a), bounds(b));
    let both = [
        ba[0].max(bb[0]),
        ba[1].max(bb[1]),
        ba[2].min(bb[2]),
        ba[3].min(bb[3]),
    ];
    let near = |s: &&Segment| {
        let [p, q] = **s;
        p.x.min(q.x) <= both[2]
            && p.x.max(q.x) >= both[0]
            && p.y.min(q.y) <= both[3]
            && p.y.max(q.y) >= both[1]
    };
    let mut all: Vec<(Segment, bool)> = a.iter().filter(near).map(|s| (*s, false)).collect();
    let na = all.len();
    all.extend(b.iter().filter(near).map(|s| (*s, true)));
    let pairs = na.saturating_mul(all.len() - na);
    if pairs == 0 {
        return 0;
    }
    sweep(all, false, most)
}

/// Goes over the segments in the order in which they start, and compares each with those that
/// start before it ends: along the axis on which the segments are the shortest.
fn sweep(mut all: Vec<(Segment, bool)>, same: bool, most: usize) -> usize {
    let share = |f: fn(&Coord<f64>) -> f64| {
        let (mut lo, mut hi, mut sum) = (f64::MAX, f64::MIN, 0.0);
        for ([a, b], _) in &all {
            let (a, b) = (f(a), f(b));
            (lo, hi) = (lo.min(a).min(b), hi.max(a).max(b));
            sum += (a - b).abs();
        }
        sum / (hi - lo).max(f64::MIN_POSITIVE)
    };
    let turned = share(|c| c.x) > share(|c| c.y);
    for ([a, b], _) in &mut all {
        if turned {
            (a.x, a.y, b.x, b.y) = (a.y, a.x, b.y, b.x);
        }
        if a.x > b.x {
            std::mem::swap(a, b);
        }
    }
    all.sort_unstable_by(|([a, _], _), ([b, _], _)| a.x.total_cmp(&b.x));
    // Not the exact predicate: this is an estimate.
    let side = |a: Coord<f64>, b: Coord<f64>, c: Coord<f64>| {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    };
    let (mut found, mut seen) = (0, 0);
    for (i, &([a, b], first)) in all.iter().enumerate() {
        let (lo, hi) = (a.y.min(b.y), a.y.max(b.y));
        for &([c, d], other) in &all[i + 1..] {
            if c.x > b.x {
                break;
            }
            seen += 1;
            if first == other && !same
                || c.y.min(d.y) > hi
                || c.y.max(d.y) < lo
                || a == c
                || a == d
                || b == c
                || b == d
            {
                continue;
            }
            if side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0 {
                found += 1;
            }
        }
        // A few milliseconds.
        if seen > 1 << 20 {
            seen = 0;
            if cancel::stopped_now() {
                break;
            }
        }
        if found > most {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use cancel::{Budget, Control};
    use std::sync::Arc;

    /// Points here and there in a square of `size`.
    fn spread(n: usize, size: f64) -> Vec<Coord<f64>> {
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % 1_000_000) as f64 / 1e6 * size
        };
        (0..n)
            .map(|_| Coord {
                x: next(),
                y: next(),
            })
            .collect()
    }

    /// A line round a centre, with waves and small steps, as a surveyed border has.
    fn border(n: usize) -> LineString<f64> {
        let steps = spread(n, 0.01);
        let at = |i: usize| {
            let t = i as f64 / n as f64 * TAU;
            let r = 2.0 + 0.3 * (5.0 * t).sin() + 0.1 * (31.0 * t).cos() + steps[i % n].x;
            Coord {
                x: r * t.cos(),
                y: r * t.sin(),
            }
        };
        let mut line: Vec<_> = (0..n).map(at).collect();
        line.push(line[0]);
        LineString(line)
    }

    /// Whether `f` was refused with `bytes` to spend.
    fn refused(bytes: usize, f: impl FnOnce()) -> bool {
        let budget = Budget::new(bytes);
        let control = Control::new(Arc::new(|| false)).with_budget(Arc::clone(&budget));
        cancel::scope(Some(control), f);
        budget.is_over()
    }

    #[test]
    fn crossings_are_counted() {
        let brute = |a: &[Segment], b: &[Segment]| {
            use geo::Intersects;
            let line = |s: &Segment| geo::Line::new(s[0], s[1]);
            let cross = |s: &Segment, t: &Segment| {
                !s.iter().any(|p| t.contains(p)) && line(s).intersects(&line(t))
            };
            a.iter()
                .map(|s| b.iter().filter(|t| cross(s, t)).count())
                .sum::<usize>()
        };
        let a = segments(&LineString(spread(300, 5.0)).into());
        let b = segments(&LineString(spread(500, 3.0)[300..].to_vec()).into());
        assert_eq!(own_crossings(&a, usize::MAX), brute(&a, &a) / 2);
        assert_eq!(crossings(&a, &b, usize::MAX), brute(&a, &b));
        assert!(own_crossings(&a, 100) > 100);
    }

    #[test]
    fn the_distance_part_by_part_is_the_same() {
        let far = |c: Coord<f64>| c + Coord { x: 9.0, y: 2.0 };
        let a = Geometry::MultiPoint(spread(1500, 5.0).into());
        let b = Geometry::MultiPoint(spread(2000, 3.0).into_iter().map(far).collect());
        assert_eq!(distance(&a, &b), Euclidean.distance(&a, &b));
        let c = Geometry::LineString(LineString(spread(2000, 3.0).into_iter().map(far).collect()));
        assert_eq!(distance(&a, &c), Euclidean.distance(&a, &c));
        assert_eq!(distance(&c, &a), Euclidean.distance(&c, &a));
    }

    #[test]
    fn what_takes_too_much_is_refused_and_the_rest_is_not() {
        let mb = 1 << 20;
        let tangle = Geometry::LineString(LineString(spread(4000, 5.0)));
        let points = Geometry::MultiPoint(spread(4000, 5.0).into());
        let area = geo::Polygon::new(LineString(spread(4000, 5.0)), vec![]);
        assert!(refused(200 * mb, || _ = relate(&tangle, &tangle)));
        assert!(refused(200 * mb, || drop(buffer(&points, 3.0))));
        assert!(refused(200 * mb, || drop(buffer(&tangle, 0.5))));
        assert!(refused(200 * mb, || drop(union(&area, &area))));

        // Long, but not a tangle.
        let border = border(20_000);
        let area = geo::Polygon::new(border.clone(), vec![]);
        let (line, shape) = (
            Geometry::LineString(border),
            Geometry::Polygon(area.clone()),
        );
        assert!(!refused(200 * mb, || {
            assert!(relate(&shape, &line).is_covers());
            assert_eq!(intersection(&area, &area).0.len(), 1);
            assert_eq!(buffer(&shape, 0.001).0.len(), 1);
            assert_eq!(buffer(&line, 0.001).0.len(), 1);
        }));
        // Without anything to tell of it, nothing is refused.
        let tangle = Geometry::LineString(LineString(spread(300, 5.0)));
        assert!(relate(&tangle, &tangle).is_equal_topo());
    }
}
