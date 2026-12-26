//! Ramer-Douglas-Peucker, with the results of `geo`'s `Simplify` but without its recursion, which
//! goes as deep as a line has points and so past the end of the stack (enterprise #288).

use crate::ticking::tick;
use geo::{Coord, Distance, Euclidean, Line, LineString, MultiPolygon, Polygon};

/// `coords` without those within `epsilon` of the line that is left, of which at least `min` stay.
fn kept(coords: &[Coord<f64>], epsilon: f64, min: usize) -> Vec<Coord<f64>> {
    if epsilon <= 0.0 || coords.len() < 3 {
        return coords.to_vec();
    }
    let mut left = coords.len();
    let mut out = Vec::new();
    // Stretches by their first and last point, the next one at the end.
    let mut stretches = vec![(0, coords.len() - 1)];
    while let Some((first, last)) = stretches.pop() {
        // The last point is the first of the next stretch.
        if last - first == 1 {
            out.push(coords[first]);
            continue;
        }
        let line = Line::new(coords[first], coords[last]);
        let mut farthest = (first, 0.0);
        for (i, c) in coords.iter().enumerate().take(last).skip(first + 1) {
            tick();
            let distance = Euclidean.distance(*c, &line);
            if distance >= farthest.1 {
                farthest = (i, distance);
            }
        }
        if farthest.1 > epsilon {
            stretches.extend([(farthest.0, last), (first, farthest.0)]);
            continue;
        }
        let fewer = left - (last - first - 1);
        if fewer < min {
            out.extend(&coords[first..last]);
        } else {
            left = fewer;
            out.push(coords[first]);
        }
    }
    out.extend(coords.last());
    out
}

pub(crate) trait Simplify {
    /// `self` without the vertices that are within `epsilon` of what is left.
    fn simplified(&self, epsilon: f64) -> Self;
}

impl Simplify for LineString<f64> {
    fn simplified(&self, epsilon: f64) -> Self {
        LineString(kept(&self.0, epsilon, 2))
    }
}

impl Simplify for geo::MultiLineString<f64> {
    fn simplified(&self, epsilon: f64) -> Self {
        Self(self.0.iter().map(|l| l.simplified(epsilon)).collect())
    }
}

impl Simplify for Polygon<f64> {
    fn simplified(&self, epsilon: f64) -> Self {
        let ring = |r: &LineString<f64>| LineString(kept(&r.0, epsilon, 4));
        Polygon::new(
            ring(self.exterior()),
            self.interiors().iter().map(ring).collect(),
        )
    }
}

impl Simplify for MultiPolygon<f64> {
    fn simplified(&self, epsilon: f64) -> Self {
        Self(self.0.iter().map(|p| p.simplified(epsilon)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(clippy::disallowed_methods, reason = "to compare with it")]
    fn as_geo_simplifies() {
        use geo::Simplify as _;
        let mut state = 7_u64;
        let mut next = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) % 100) as f64 / 10.0
        };
        for n in 0..400 {
            let line = LineString(
                (0..n % 40)
                    .map(|_| Coord {
                        x: next(),
                        y: next(),
                    })
                    .collect(),
            );
            let area = Polygon::new(line.clone(), vec![]);
            for epsilon in [0.0, 0.5, 2.0, 5.0, 20.0] {
                assert_eq!(line.simplified(epsilon), line.simplify(epsilon));
                assert_eq!(area.simplified(epsilon), area.simplify(epsilon));
            }
        }
    }

    /// A line whose halves are one point and the rest, all the way down.
    #[test]
    fn a_long_line_needs_no_stack() {
        let line = LineString(
            (0..8_000)
                .map(|i| Coord {
                    x: f64::from(i / 2),
                    y: if i % 2 == 0 { 0.0 } else { 100.0 },
                })
                .collect(),
        );
        assert!(line.simplified(1.0).0.len() > 5_000);
    }
}
