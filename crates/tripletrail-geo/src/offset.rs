//! `ST_OffsetCurve`: the line beside a line, with round corners and without the loops that a
//! bend sharper than the distance makes, as GEOS draws it.

use crate::segments::{Segments, chosen_parts, once};
use crate::ticking::{grows, tick};
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::{Coord, Line, LineString};
use std::f64::consts::PI;

/// The angle between two points of a corner: eight pieces in a quarter of a circle.
const STEP: f64 = PI / 16.0;

/// A place on a corner is this much of the distance from the line, or more: corners are drawn
/// with chords, of at most one and a half steps.
const NEAREST: f64 = 0.989;

/// Adds the points of the arc around `centre` from `from` to `to`, both included. It turns left
/// when `left`.
fn arc(
    out: &mut Vec<Coord<f64>>,
    centre: Coord<f64>,
    from: Coord<f64>,
    to: Coord<f64>,
    left: bool,
) {
    let angle = |p: Coord<f64>| (p.y - centre.y).atan2(p.x - centre.x);
    let (start, mut turn) = (angle(from), angle(to) - angle(from));
    if left && turn <= 0.0 {
        turn += 2.0 * PI;
    } else if !left && turn >= 0.0 {
        turn -= 2.0 * PI;
    }
    let radius = (from.x - centre.x).hypot(from.y - centre.y);
    let pieces = (turn.abs() / STEP + 0.5).floor().max(1.0);
    grows(out);
    out.push(from);
    for i in 1..pieces as usize {
        let a = start + turn * i as f64 / pieces;
        out.push(Coord {
            x: centre.x + radius * a.cos(),
            y: centre.y + radius * a.sin(),
        });
    }
    out.push(to);
}

/// The line at `d` to the left of `line`, loops included.
fn beside(line: &[Coord<f64>], d: f64) -> Vec<Coord<f64>> {
    let moved: Vec<Line<f64>> = line
        .windows(2)
        .map(|w| {
            let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
            let by = d / dx.hypot(dy);
            let n = Coord {
                x: -dy * by,
                y: dx * by,
            };
            Line::new(w[0] + n, w[1] + n)
        })
        .collect();
    let mut out = vec![moved[0].start];
    for (i, w) in moved.windows(2).enumerate() {
        tick();
        let (before, corner, after) = (w[0], line[i + 1], w[1]);
        let (a, b) = (before.delta(), after.delta());
        let back = a.x * b.x + a.y * b.y < 0.0;
        let outer = match RobustKernel::orient2d(line[i], corner, line[i + 2]) {
            Orientation::Clockwise => d > 0.0,
            Orientation::CounterClockwise => d < 0.0,
            Orientation::Collinear => back,
        };
        let gap = (after.start - before.end)
            .x
            .hypot((after.start - before.end).y);
        if gap <= d.abs() * 1e-3 {
            out.push(before.end);
        } else if outer {
            arc(&mut out, corner, before.end, after.start, d < 0.0);
        } else if let Some(LineIntersection::SinglePoint { intersection, .. }) =
            line_intersection(before, after)
        {
            out.push(intersection);
        } else {
            // Through the corner itself, which is never part of the answer.
            out.extend([before.end, corner, after.start]);
        }
    }
    out.push(moved[moved.len() - 1].end);
    out
}

/// The lines at `d` to the left of `line` (to its right when negative): one, or more where the
/// line comes back near itself. `None` when the query was cancelled.
pub(crate) fn round(line: &LineString<f64>, d: f64) -> Option<Vec<LineString<f64>>> {
    let mut points = line.0.clone();
    points.dedup();
    if points.len() < 2 {
        return Some(Vec::new());
    }
    // The outline of everything within `d` of the line, loops included: this side, the end, the
    // other side and the start.
    let mut outline = beside(&points, d);
    let count = outline.len() - 1;
    let mut other = beside(&points, -d);
    other.reverse();
    let (first, last) = (points[0], points[points.len() - 1]);
    let (this_start, this_end) = (outline[0], outline[count]);
    arc(&mut outline, last, this_end, other[0], d < 0.0);
    outline.extend(&other);
    arc(
        &mut outline,
        first,
        other[other.len() - 1],
        this_start,
        d < 0.0,
    );
    let source = Segments::new([&LineString(points)]);
    let nearest = d.abs() * NEAREST;
    // The whole segment is nearer to the line than any corner.
    let inside = |s: Line<f64>| {
        let reach = nearest - s.delta().x.hypot(s.delta().y) / 2.0;
        reach > 0.0 && source.within((s.start + s.end) / 2.0, reach)
    };
    let parts = chosen_parts(&LineString(outline), count, inside, |outline, part| {
        let middle = (part.start + part.end) / 2.0;
        if source.within(middle, nearest) {
            return false;
        }
        // On the outside of the outline: it does not go around a place just beside this part.
        let along = part.delta();
        let by = d * 1e-6 / along.x.hypot(along.y);
        let out = Coord {
            x: -along.y * by,
            y: along.x * by,
        };
        outline.turns_around(middle + out) == 0
    })?;
    // A line that goes back over itself passes the same place twice.
    Some(once(&parts))
}
