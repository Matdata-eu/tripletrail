//! Lines cut by other lines and by the edges of areas, for the set operations (setops.rs).
//!
//! Every place a line is cut at is a vertex of an input, or the crossing point of two segments
//! in floating point: nothing is rounded to a grid.

use crate::fast::{Position, Prepared};
use crate::ordinates::Ordinates;
use crate::ticking::{fits, grows, tick, tick_over};
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::{BoundingRect, Coord, Distance, Euclidean, Intersects, Line, LineString, Point, Rect};
use rstar::primitives::{GeomWithData, Rectangle};
use rstar::{AABB, RTree};
use std::collections::HashSet;

/// A place on a segment: the fraction of the segment before it, and its coordinate.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cut {
    pub(crate) t: f64,
    pub(crate) at: Coord<f64>,
}

impl Cut {
    /// `at`, a point of `s`.
    pub(crate) fn new(s: Line<f64>, at: Coord<f64>) -> Self {
        let t = if at == s.start {
            0.0
        } else if at == s.end {
            1.0
        } else {
            let d = s.delta();
            let p = at - s.start;
            ((p.x * d.x + p.y * d.y) / (d.x * d.x + d.y * d.y)).clamp(0.0, 1.0)
        };
        Self { t, at }
    }
}

/// A stretch of a segment.
pub(crate) type Stretch = (Cut, Cut);

/// Stretches in order, with those that touch or overlap made one.
fn merged(mut stretches: Vec<Stretch>) -> Vec<Stretch> {
    stretches.sort_by(|a, b| a.0.t.total_cmp(&b.0.t));
    let mut out: Vec<Stretch> = Vec::with_capacity(stretches.len());
    for (from, to) in stretches {
        match out.last_mut() {
            Some(last) if from.t <= last.1.t => {
                if to.t > last.1.t {
                    last.1 = to;
                }
            }
            _ => out.push((from, to)),
        }
    }
    out
}

/// What the merged `stretches` leave of `s`.
fn others(s: Line<f64>, stretches: &[Stretch]) -> Vec<Stretch> {
    let mut out = Vec::new();
    let mut at = Cut::new(s, s.start);
    for (from, to) in stretches {
        if from.t > at.t {
            out.push((at, *from));
        }
        at = *to;
    }
    if at.t < 1.0 {
        out.push((at, Cut::new(s, s.end)));
    }
    out
}

/// The memory for a line and for each of its places, with the text or the copy that is made of
/// them next.
const LINE_BYTES: usize = 96;
const PLACE_BYTES: usize = 48;

/// Joins stretches that follow each other into lines.
#[derive(Default)]
struct Joined {
    lines: Vec<LineString<f64>>,
    current: Vec<Coord<f64>>,
    /// The bytes of `lines`.
    held: usize,
}

impl Joined {
    fn push(&mut self, (from, to): Stretch) {
        if from.at == to.at {
            return;
        }
        if self.current.last() != Some(&from.at) {
            self.end_line();
            self.current.push(from.at);
        }
        self.current.push(to.at);
    }

    fn end_line(&mut self) {
        if self.current.len() >= 2 {
            // A copy has no room left for more places: lines cut in many parts have few in each.
            self.lines.push(LineString(self.current.clone()));
            self.held += LINE_BYTES + self.current.len() * PLACE_BYTES;
            if self.lines.len().is_multiple_of(1 << 12) {
                fits(self.held);
            }
        }
        self.current.clear();
    }

    /// The lines. Stops the call when they don't fit in its memory.
    fn finish(mut self) -> Vec<LineString<f64>> {
        self.end_line();
        fits(self.held);
        self.lines
    }
}

/// Up to this many segments are looked through one by one.
const SCANNED: usize = 16;

/// Segments, found by where they lie.
pub(crate) struct Segments {
    all: Vec<Line<f64>>,
    tree: Option<RTree<GeomWithData<Rectangle<[f64; 2]>, usize>>>,
}

impl Segments {
    pub(crate) fn new<'a>(lines: impl IntoIterator<Item = &'a LineString<f64>>) -> Self {
        Self::of(lines.into_iter().flat_map(LineString::lines).collect())
    }

    fn of(all: Vec<Line<f64>>) -> Self {
        let tree = (all.len() > SCANNED).then(|| {
            RTree::bulk_load(
                all.iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let r = l.bounding_rect();
                        let corners = Rectangle::from_corners(r.min().into(), r.max().into());
                        GeomWithData::new(corners, i)
                    })
                    .collect(),
            )
        });
        Self { all, tree }
    }

    /// Calls `f` with each segment that shares a point with `s`, its number and what they share.
    pub(crate) fn meeting(
        &self,
        s: Line<f64>,
        f: impl FnMut(usize, Line<f64>, LineIntersection<f64>),
    ) {
        self.meeting_some(s, |_| true, f);
    }

    /// As [`Self::meeting`], for the segments whose number `wanted` accepts.
    pub(crate) fn meeting_some(
        &self,
        s: Line<f64>,
        wanted: impl Fn(usize) -> bool,
        mut f: impl FnMut(usize, Line<f64>, LineIntersection<f64>),
    ) {
        let mut look = |i: usize| {
            tick();
            if !wanted(i) {
                return;
            }
            let t = self.all[i];
            if let Some(shared) = line_intersection(s, t) {
                f(i, t, shared);
            }
        };
        match &self.tree {
            None => (0..self.all.len()).for_each(look),
            Some(tree) => {
                let r = s.bounding_rect();
                let near = AABB::from_corners(r.min().into(), r.max().into());
                for found in tree.locate_in_envelope_intersecting(near) {
                    look(found.data);
                }
            }
        }
    }

    /// Whether a segment comes within `tolerance` of `p`.
    pub(crate) fn within(&self, p: Coord<f64>, tolerance: f64) -> bool {
        let close = |l: &Line<f64>| {
            tick();
            Euclidean.distance(l, &Point(p)) <= tolerance
        };
        match &self.tree {
            None => self.all.iter().any(close),
            Some(tree) => {
                let by = Coord {
                    x: tolerance,
                    y: tolerance,
                };
                let near = AABB::from_corners((p - by).into(), (p + by).into());
                tree.locate_in_envelope_intersecting(near)
                    .any(|found| close(&self.all[found.data]))
            }
        }
    }

    /// Calls `f` with the number of each segment that comes within `tolerance` of `p` and does not
    /// end there.
    pub(crate) fn beside(&self, p: Coord<f64>, tolerance: f64, mut f: impl FnMut(usize)) {
        let mut look = |i: usize| {
            tick();
            if is_beside(&self.all[i], p, tolerance) {
                f(i);
            }
        };
        match &self.tree {
            None => (0..self.all.len()).for_each(look),
            Some(tree) => {
                let by = Coord {
                    x: tolerance,
                    y: tolerance,
                };
                let near = AABB::from_corners((p - by).into(), (p + by).into());
                for found in tree.locate_in_envelope_intersecting(near) {
                    look(found.data);
                }
            }
        }
    }

    /// Whether `p` is on a segment.
    pub(crate) fn holds(&self, p: Coord<f64>) -> bool {
        let on = |l: &Line<f64>| {
            tick();
            l.intersects(&p)
        };
        match &self.tree {
            None => self.all.iter().any(on),
            Some(tree) => tree
                .locate_in_envelope_intersecting(AABB::from_point(p.into()))
                .any(|found| on(&self.all[found.data])),
        }
    }

    /// Calls `f` with the number of each segment that `p` is on.
    pub(crate) fn holding(&self, p: Coord<f64>, mut f: impl FnMut(usize)) {
        let mut look = |i: usize| {
            tick();
            if self.all[i].intersects(&p) {
                f(i);
            }
        };
        match &self.tree {
            None => (0..self.all.len()).for_each(look),
            Some(tree) => tree
                .locate_in_envelope_intersecting(AABB::from_point(p.into()))
                .for_each(|found| look(found.data)),
        }
    }

    /// How often the segments, when they are a ring, go around `p`: to the left less to the right.
    pub(crate) fn turns_around(&self, p: Coord<f64>) -> i64 {
        // What crosses the ray from `p` to the right, upwards less downwards.
        let crossing = |l: &Line<f64>| {
            let up = l.start.y <= p.y && p.y < l.end.y;
            let down = l.end.y <= p.y && p.y < l.start.y;
            match RobustKernel::orient2d(l.start, l.end, p) {
                Orientation::CounterClockwise if up => 1,
                Orientation::Clockwise if down => -1,
                _ => 0,
            }
        };
        match &self.tree {
            None => self.all.iter().map(crossing).sum(),
            Some(tree) => {
                let ray = AABB::from_corners(p.into(), [f64::MAX, p.y]);
                tree.locate_in_envelope_intersecting(ray)
                    .map(|found| crossing(&self.all[found.data]))
                    .sum()
            }
        }
    }

    /// The stretches of `s` that lie on segments which `counts` accepts, by number and segment.
    fn along(&self, s: Line<f64>, counts: impl Fn(usize, Line<f64>) -> bool) -> Vec<Stretch> {
        let mut out = Vec::new();
        self.meeting(s, |i, t, shared| {
            if let LineIntersection::Collinear { intersection } = shared
                && counts(i, t)
            {
                out.push(stretch(s, intersection));
            }
        });
        merged(out)
    }
}

/// The part of `s` that `shared` is, in the direction of `s`.
pub(crate) fn stretch(s: Line<f64>, shared: Line<f64>) -> Stretch {
    let (a, b) = (Cut::new(s, shared.start), Cut::new(s, shared.end));
    if a.t <= b.t { (a, b) } else { (b, a) }
}

fn has_length(s: &Line<f64>) -> bool {
    s.start != s.end
}

/// The parts of `lines` that `chosen` picks from each segment, which it gets with its number.
fn parts(
    lines: &[LineString<f64>],
    mut chosen: impl FnMut(usize, Line<f64>) -> Vec<Stretch>,
) -> Vec<LineString<f64>> {
    let mut out = Joined::default();
    let mut number = 0;
    for l in lines {
        for s in l.lines() {
            if has_length(&s) {
                chosen(number, s).into_iter().for_each(|x| out.push(x));
            }
            number += 1;
        }
        out.end_line();
    }
    out.finish()
}

/// The parts of `lines` that run along `others`.
pub(crate) fn shared(lines: &[LineString<f64>], others: &Segments) -> Vec<LineString<f64>> {
    parts(lines, |_, s| others.along(s, |_, _| true))
}

/// The parts of `lines` that do not run along `covering`.
pub(crate) fn without(lines: &[LineString<f64>], covering: &Segments) -> Vec<LineString<f64>> {
    parts(lines, |_, s| others(s, &covering.along(s, |_, _| true)))
}

/// `lines` with each part that runs along an earlier part left out.
pub(crate) fn once(lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
    let all = Segments::new(lines);
    parts(lines, |number, s| {
        others(s, &all.along(s, |i, t| i < number && has_length(&t)))
    })
}

/// `stretches` of a segment, each cut at those of `cuts` that are inside it or at its ends.
fn push_cut(out: &mut Joined, stretches: Vec<Stretch>, mut cuts: Vec<Cut>) {
    cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
    cuts.dedup_by(|b, a| a.t == b.t);
    for (from, to) in stretches {
        let first = cuts.partition_point(|c| c.t < from.t);
        let mut at = from;
        for cut in cuts[first..].iter().take_while(|c| c.t <= to.t) {
            if cut.t > from.t && cut.t < to.t {
                out.push((at, *cut));
                at = *cut;
            } else if cut.t == to.t {
                out.push((at, to));
                at = to;
            }
            out.end_line();
        }
        if at.t < to.t {
            out.push((at, to));
        }
    }
}

/// `lines` cut wherever they cross, touch or start to run along each other, or themselves, with
/// each part once.
pub(crate) fn node(lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
    cut_at_crossings(&apart(lines))
}

/// `lines` cut where they start or stop to run along each other, with each part once. These cuts
/// are vertices, so what is left is exactly on the lines it comes from.
pub(crate) fn apart(lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
    let mut clean = lines.to_vec();
    clean.iter_mut().for_each(|l| l.0.dedup());
    let all = Segments::new(&clean);
    let mut out = Joined::default();
    let mut number = 0;
    for l in &clean {
        for s in l.lines() {
            let (mut earlier, mut cuts) = (Vec::new(), Vec::new());
            all.meeting(s, |i, _, shared| {
                if let LineIntersection::Collinear { intersection } = shared
                    && i != number
                {
                    let along = stretch(s, intersection);
                    cuts.extend([along.0, along.1]);
                    if i < number {
                        earlier.push(along);
                    }
                }
            });
            push_cut(&mut out, others(s, &merged(earlier)), cuts);
            number += 1;
        }
        out.end_line();
    }
    out.finish()
}

/// A point that segments of `a` and `b` share.
pub(crate) fn common_point(a: &[Line<f64>], b: Vec<Line<f64>>) -> Option<Coord<f64>> {
    let b = Segments::of(b);
    a.iter().find_map(|&s| {
        let mut found = None;
        b.meeting(s, |_, _, shared| {
            found.get_or_insert(match shared {
                LineIntersection::SinglePoint { intersection, .. } => intersection,
                LineIntersection::Collinear { intersection } => intersection.start,
            });
        });
        found
    })
}

/// The part of `s` that `t` runs along, in the direction of `t`.
fn runs_along(s: Line<f64>, t: Line<f64>) -> Option<Stretch> {
    let d = s.delta();
    let len2 = d.x * d.x + d.y * d.y;
    let tolerance = 1e-12 * len2.sqrt().max(1.0);
    let off = |p: Coord<f64>| ((p.x - s.start.x) * d.y - (p.y - s.start.y) * d.x) / len2.sqrt();
    if off(t.start).abs() > tolerance || off(t.end).abs() > tolerance {
        return None;
    }
    let along = |p: Coord<f64>| ((p.x - s.start.x) * d.x + (p.y - s.start.y) * d.y) / len2;
    // In the direction of `t`, and no further than `s` goes.
    let cut = |p: Coord<f64>| match along(p) {
        t if t <= 1e-12 => Cut {
            t: 0.0,
            at: s.start,
        },
        t if t >= 1.0 - 1e-12 => Cut { t: 1.0, at: s.end },
        t => Cut { t, at: p },
    };
    let (from, to) = (cut(t.start), cut(t.end));
    (from.t != to.t).then_some((from, to))
}

/// The parts of the lines `a` that the lines `b` run along, each once: where both run the same
/// way, and where they run opposite ways. The first pass of a line over a part counts.
pub(crate) fn shared_paths(
    a: &[LineString<f64>],
    b: &[LineString<f64>],
) -> (Vec<LineString<f64>>, Vec<LineString<f64>>) {
    let segments = |lines: &[LineString<f64>]| -> Vec<Line<f64>> {
        let all = lines.iter().flat_map(LineString::lines);
        all.filter(has_length).collect()
    };
    let (a, b) = (segments(a), segments(b));
    let (mut same, mut opposite) = (Vec::new(), Vec::new());
    for (i, &s) in a.iter().enumerate() {
        tick_over(b.len());
        let theirs: Vec<Stretch> = b.iter().filter_map(|&t| runs_along(s, t)).collect();
        if theirs.is_empty() {
            continue;
        }
        tick_over(a.len());
        let own: Vec<(usize, Stretch)> = a
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .filter_map(|(j, &t)| Some((j, runs_along(s, t)?)))
            .collect();
        let mut cuts: Vec<Cut> = theirs.iter().flat_map(|x| [x.0, x.1]).collect();
        cuts.extend(own.iter().flat_map(|(_, x)| [x.0, x.1]));
        cuts.sort_by(|x, y| x.t.total_cmp(&y.t));
        cuts.dedup_by(|y, x| y.t - x.t <= 1e-12);
        for w in cuts.windows(2) {
            let middle = (w[0].t + w[1].t) / 2.0;
            let over = |x: &Stretch| x.0.t.min(x.1.t) < middle && middle < x.0.t.max(x.1.t);
            if own.iter().any(|(j, x)| *j < i && over(x)) {
                continue;
            }
            if let Some(first) = theirs.iter().find(|x| over(x)) {
                let part = LineString(vec![w[0].at, w[1].at]);
                if first.0.t < first.1.t {
                    same.push(part);
                } else {
                    opposite.push(part);
                }
            }
        }
    }
    (same, opposite)
}

/// Whether the line crosses or touches itself anywhere but where its ends meet.
pub(crate) fn meets_itself(line: &LineString<f64>) -> bool {
    let mut l = line.clone();
    l.0.dedup();
    let all = Segments::new([&l]);
    let last = all.all.len().saturating_sub(1);
    let closed = l.is_closed();
    for (i, &s) in all.all.iter().enumerate() {
        let mut wrong = false;
        all.meeting(s, |j, _, shared| {
            if j <= i {
                return;
            }
            // Segments that follow each other share their common end, and nothing else.
            wrong |= match shared {
                LineIntersection::Collinear { .. } => true,
                LineIntersection::SinglePoint { intersection, .. } => {
                    let next = j == i + 1 && intersection == s.end;
                    let around = closed && i == 0 && j == last && intersection == s.start;
                    !(next || around)
                }
            };
        });
        if wrong {
            return true;
        }
    }
    false
}

/// Lines that do not run along each other, cut where they cross or touch. Both get the same
/// point.
pub(crate) fn cut_at_crossings(lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
    let all = Segments::new(lines);
    let line_of: Vec<usize> = lines
        .iter()
        .enumerate()
        .flat_map(|(line, l)| std::iter::repeat_n(line, l.0.len() - 1))
        .collect();
    let mut out = Joined::default();
    let mut number = 0;
    for l in lines {
        for s in l.lines() {
            let mut cuts = Vec::new();
            all.meeting(s, |i, t, shared| {
                let next_to = i.abs_diff(number) == 1 && line_of[i] == line_of[number];
                if i == number || next_to {
                    return;
                }
                let shared = match shared {
                    LineIntersection::SinglePoint {
                        is_proper: true, ..
                    } if i < number => line_intersection(t, s),
                    other => Some(other),
                };
                if let Some(LineIntersection::SinglePoint { intersection, .. }) = shared {
                    cuts.push(Cut::new(s, intersection));
                    grows(&cuts);
                }
            });
            push_cut(
                &mut out,
                vec![(Cut::new(s, s.start), Cut::new(s, s.end))],
                cuts,
            );
            number += 1;
        }
        out.end_line();
    }
    out.finish()
}

/// The parts of `ring`'s first `count` segments, cut wherever `ring` crosses or touches itself,
/// that `wanted` accepts: it gets all segments of `ring` and the part. Segments for which `never`
/// holds have no such part. `None` when the query was cancelled.
pub(crate) fn chosen_parts(
    ring: &LineString<f64>,
    count: usize,
    never: impl Fn(Line<f64>) -> bool,
    wanted: impl Fn(&Segments, Line<f64>) -> bool,
) -> Option<Vec<LineString<f64>>> {
    let all = Segments::new([ring]);
    let mut out = Joined::default();
    for (number, s) in ring
        .lines()
        .enumerate()
        .take(count)
        .filter(|(_, s)| has_length(s))
    {
        (!crate::cancel::stopped()).then_some(())?;
        if never(s) {
            continue;
        }
        let mut cuts = vec![Cut::new(s, s.start), Cut::new(s, s.end)];
        all.meeting(s, |i, t, shared| {
            // Both segments of a crossing get the same point.
            let shared = if i < number {
                line_intersection(t, s)
            } else {
                Some(shared)
            };
            match shared {
                _ if i == number => {}
                Some(LineIntersection::SinglePoint { intersection, .. }) => {
                    cuts.push(Cut::new(s, intersection));
                }
                Some(LineIntersection::Collinear { intersection }) => {
                    let along = stretch(s, intersection);
                    cuts.extend([along.0, along.1]);
                }
                None => {}
            }
        });
        cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
        cuts.dedup_by(|b, a| a.t == b.t);
        for w in cuts.windows(2) {
            if wanted(&all, Line::new(w[0].at, w[1].at)) {
                out.push((w[0], w[1]));
            }
        }
    }
    Some(out.finish())
}

/// The points where `lines` cross or touch `others`, without the parts they share.
pub(crate) fn crossings(lines: &[LineString<f64>], others: &Segments) -> Vec<Coord<f64>> {
    let mut out = Vec::new();
    for s in lines.iter().flat_map(LineString::lines) {
        others.meeting(s, |_, _, shared| {
            if let LineIntersection::SinglePoint { intersection, .. } = shared {
                out.push(intersection);
                grows(&out);
            }
        });
    }
    out
}

/// Where the edges of two areas touch, when each ring has its area on its left.
#[derive(Default)]
pub(crate) struct Touching {
    /// The edges that have one area on each side.
    pub(crate) lines: Vec<LineString<f64>>,
    /// Every point where an edge of one ends on an edge of the other: a corner of the shared
    /// area too, which the caller leaves out.
    pub(crate) points: Vec<Coord<f64>>,
}

/// `common` is the box both areas lie in.
pub(crate) fn touching(
    a: &[LineString<f64>],
    b: &[LineString<f64>],
    common: Rect<f64>,
) -> Touching {
    let in_common = |s: &Line<f64>| s.bounding_rect().intersects(&common);
    let edges = Segments::of(
        b.iter()
            .flat_map(LineString::lines)
            .filter(in_common)
            .collect(),
    );
    let mut points = Vec::new();
    // Edges in opposite directions have the areas on opposite sides.
    let opposite = |s: Line<f64>, t: Line<f64>| {
        let (d, e) = (s.delta(), t.delta());
        d.x * e.x + d.y * e.y < 0.0
    };
    let apart = parts(a, |_, s| {
        if !in_common(&s) {
            return Vec::new();
        }
        edges.meeting(s, |_, _, shared| {
            if let LineIntersection::SinglePoint {
                intersection,
                is_proper: false,
            } = shared
            {
                points.push(intersection);
            }
        });
        edges.along(s, |_, t| opposite(s, t))
    });
    if apart.is_empty() {
        return Touching {
            lines: apart,
            points,
        };
    }
    // Two polygons of one area that share an edge have it in both directions: such an edge is
    // inside the area, or on the shared area's edge.
    let same = parts(a, |_, s| edges.along(s, |_, t| !opposite(s, t)));
    Touching {
        lines: without(&apart, &Segments::new(&same)),
        points,
    }
}

/// The order of coordinates by X, then Y.
pub(crate) fn by_x_y(a: &Coord<f64>, b: &Coord<f64>) -> std::cmp::Ordering {
    a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
}

/// Each of the `rounded` places, in order, with the place within `tolerance` of it where two
/// edges of `rings` cross or touch; without those that have none.
pub(crate) fn exact_crossings<'a>(
    mut rounded: Vec<Coord<f64>>,
    rings: impl Iterator<Item = &'a LineString<f64>>,
    tolerance: f64,
) -> Vec<(Coord<f64>, Coord<f64>)> {
    rounded.sort_by(by_x_y);
    rounded.dedup();
    let mut exact: Vec<Option<Coord<f64>>> = vec![None; rounded.len()];
    let mut close: Vec<Vec<Line<f64>>> = vec![Vec::new(); rounded.len()];
    let numbered = rounded.iter().copied().enumerate().collect();
    let places = Ordinates::new(numbered, |(_, c): &(usize, Coord<f64>)| c.x, true);
    for edge in rings.flat_map(LineString::lines) {
        let r = edge.bounding_rect();
        for &(i, c) in places.between(r.min().x - tolerance, r.max().x + tolerance) {
            tick();
            if exact[i].is_some()
                || c.y < r.min().y - tolerance
                || c.y > r.max().y + tolerance
                || Euclidean.distance(&edge, &Point(c)) > tolerance
            {
                continue;
            }
            exact[i] = close[i].iter().find_map(|other| {
                match line_intersection(edge, *other)? {
                    LineIntersection::SinglePoint { intersection, .. } => Some(intersection),
                    LineIntersection::Collinear { .. } => None,
                }
                .filter(|at| Euclidean.distance(&Point(*at), &Point(c)) <= tolerance)
            });
            close[i].push(edge);
        }
    }
    rounded
        .into_iter()
        .zip(exact)
        .filter_map(|(c, at)| Some((c, at?)))
        .collect()
}

/// Lines cut at the edges of an area.
#[derive(Default)]
pub(crate) struct Clipped {
    /// The parts inside the area or on its edge.
    pub(crate) inside: Vec<LineString<f64>>,
    pub(crate) outside: Vec<LineString<f64>>,
    /// The points where a line outside the area touches it.
    pub(crate) touches: Vec<Coord<f64>>,
}

/// Whether `p` is within `tolerance` of `l`, and none of its ends.
pub(crate) fn is_beside(l: &Line<f64>, p: Coord<f64>, tolerance: f64) -> bool {
    l.start != p && l.end != p && Euclidean.distance(l, &Point(p)) <= tolerance
}

/// The coordinate as a key: the same for coordinates that are equal.
pub(crate) fn key(c: Coord<f64>) -> [u64; 2] {
    // Adding 0.0 makes -0.0 the same as 0.0.
    [(c.x + 0.0).to_bits(), (c.y + 0.0).to_bits()]
}

pub(crate) fn clip(area: &Prepared, lines: &[LineString<f64>]) -> Clipped {
    let (mut inside, mut outside) = (Joined::default(), Joined::default());
    let mut meets: Vec<Coord<f64>> = Vec::new();
    let mut covered: HashSet<[u64; 2]> = HashSet::new();
    for l in lines {
        // Whether the line is inside the area up to here; unknown at its start.
        let mut within: Option<bool> = None;
        for s in l.lines().filter(has_length) {
            let mut cuts = vec![Cut::new(s, s.start), Cut::new(s, s.end)];
            let mut on_edge: Vec<Stretch> = Vec::new();
            let mut met: Vec<f64> = Vec::new();
            tick();
            area.edges_near(s, |edge| match line_intersection(s, edge) {
                Some(LineIntersection::SinglePoint { intersection, .. }) => {
                    let cut = Cut::new(s, intersection);
                    met.push(cut.t);
                    cuts.push(cut);
                }
                Some(LineIntersection::Collinear { intersection }) => {
                    let (from, to) = stretch(s, intersection);
                    met.extend([from.t, to.t]);
                    cuts.extend([from, to]);
                    on_edge.push((from, to));
                }
                None => {}
            });
            if !met.is_empty() {
                within = None;
                // In this order an end of the segment comes before a crossing next to it.
                cuts.sort_by(|a, b| a.t.total_cmp(&b.t));
                cuts.dedup_by(|b, a| a.t == b.t);
                meets.extend(cuts.iter().filter(|c| met.contains(&c.t)).map(|c| c.at));
            }
            for w in cuts.windows(2) {
                let (from, to) = (w[0], w[1]);
                let is_in = match within {
                    Some(known) => known,
                    None if on_edge.iter().any(|e| e.0.t <= from.t && to.t <= e.1.t) => true,
                    None => area.position((from.at + to.at) / 2.0) != Position::Exterior,
                };
                if is_in {
                    inside.push((from, to));
                    covered.extend([key(from.at), key(to.at)]);
                    grows(&inside.current);
                    grows(&inside.lines);
                } else {
                    outside.push((from, to));
                    grows(&outside.current);
                    grows(&outside.lines);
                }
                // The next segment goes on where this one ends, unless it ends on an edge.
                if met.is_empty() {
                    within = Some(is_in);
                }
            }
        }
        inside.end_line();
        outside.end_line();
    }
    meets.retain(|c| !covered.contains(&key(*c)));
    Clipped {
        inside: inside.finish(),
        outside: outside.finish(),
        touches: meets,
    }
}

/// The discrete Fréchet distance between two lines, as `geo` has it: 0 when one is empty.
pub(crate) fn frechet(a: &LineString<f64>, b: &LineString<f64>) -> f64 {
    let (short, long) = if a.0.len() <= b.0.len() {
        (&a.0, &b.0)
    } else {
        (&b.0, &a.0)
    };
    let mut row = vec![f64::MIN; short.len()];
    for (i, c) in long.iter().enumerate() {
        tick_over(short.len());
        // The value before this one, and the one before that in the row above.
        let (mut left, mut corner) = (f64::MIN, f64::MIN);
        for (j, (value, d)) in row.iter_mut().zip(short).enumerate() {
            let above = *value;
            let way = match (i, j) {
                (_, 0) => above,
                (0, _) => left,
                _ => above.min(corner).min(left),
            };
            corner = above;
            left = Euclidean.distance(*c, *d).max(way);
            *value = left;
        }
    }
    row.last().copied().unwrap_or(0.0)
}
