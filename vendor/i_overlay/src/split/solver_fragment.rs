use crate::core::solver::Solver;
use crate::segm::segment::Segment;
use crate::segm::winding::WindingCount;
use crate::split::fragment::Fragment;
use crate::split::grid_layout::{BorderVSegment, FragmentBuffer, GridLayout};
use crate::split::line_mark::LineMark;
use crate::split::snap_radius::SnapRadius;
use crate::split::solver::SplitSolver;
use alloc::vec::Vec;

impl SplitSolver {
    pub(super) fn fragment_split<C: WindingCount>(
        &mut self,
        snap_radius: SnapRadius,
        segments: &mut Vec<Segment<C>>,
        solver: &Solver,
    ) -> bool {
        let layout =
            if let Some(layout) = GridLayout::new(segments.iter().map(|it| it.x_segment), segments.len()) {
                layout
            } else {
                return self.tree_split(snap_radius, segments, solver);
            };

        let mut reusable_buffer = Vec::new();
        let mut buffer = FragmentBuffer::new(layout);

        let mut need_to_fix = true;
        let mut any_intersection = false;

        let mut snap_radius = snap_radius;

        while need_to_fix && segments.len() > 2 {
            self.marks.clear();

            buffer.init_fragment_buffer(segments.iter().map(|it| it.x_segment));
            for (i, segment) in segments.iter().enumerate() {
                buffer.add_segment(i, segment.x_segment);
            }

            need_to_fix = self.process(snap_radius.radius(), &mut buffer, solver);

            #[cfg(debug_assertions)]
            debug_assert!(buffer.is_on_border_sorted());
            let mut j = 0;
            while j < buffer.on_border.len() {
                let j0 = j;
                let x = buffer.on_border[j].x;
                j += 1;
                while j < buffer.on_border.len() && x == buffer.on_border[j].x {
                    j += 1;
                }

                // tripletrail: what ends at the left side of a column is in the column before it.
                // `on_border` has no edge of the first column.
                let index = buffer.layout.index(x) - 1;
                if let Some(fragments) = buffer.groups.get(index) {
                    self.on_border_split(x, fragments, &mut buffer.on_border[j0..j]);
                }
            }

            if self.marks.is_empty() {
                return any_intersection;
            }

            any_intersection = true;
            buffer.clear();

            self.apply(segments, &mut reusable_buffer, solver);

            snap_radius.increment();
        }

        any_intersection
    }

    #[inline]
    fn process(&mut self, radius: i64, buffer: &mut FragmentBuffer, _solver: &Solver) -> bool {
        #[cfg(feature = "allow_multithreading")]
        {
            if _solver.multithreading.is_some() {
                return self.parallel_split(radius, buffer);
            }
        }

        self.serial_split(radius, buffer)
    }

    #[inline]
    fn serial_split(&mut self, radius: i64, buffer: &mut FragmentBuffer) -> bool {
        let mut is_any_round = false;
        for group in buffer.groups.iter_mut() {
            if group.is_empty() {
                continue;
            }
            let any_round = SplitSolver::bin_split(radius, group, &mut self.marks);
            is_any_round = is_any_round || any_round;
        }
        is_any_round
    }

    #[cfg(feature = "allow_multithreading")]
    fn parallel_split(&mut self, radius: i64, buffer: &mut FragmentBuffer) -> bool {
        use rayon::iter::IntoParallelRefMutIterator;
        use rayon::iter::ParallelIterator;

        struct TaskResult {
            any_round: bool,
            marks: Vec<LineMark>,
        }

        let marks_capacity = self.marks.len() / buffer.groups.len();

        let results: Vec<TaskResult> = buffer
            .groups
            .par_iter_mut()
            .map(|group| {
                let mut marks = Vec::with_capacity(marks_capacity);
                let any_round = SplitSolver::bin_split(radius, group, &mut marks);
                TaskResult { any_round, marks }
            })
            .collect();

        let mut is_any_round = false;
        let mut size = 0;
        for result in results.iter() {
            is_any_round = is_any_round || result.any_round;
            size += result.marks.len();
        }

        if size == 0 {
            return false;
        }

        if self.marks.capacity() < size {
            let additional = size - self.marks.capacity();
            self.marks.reserve(additional);
        }

        for mut result in results.into_iter() {
            self.marks.append(&mut result.marks);
        }

        is_any_round
    }

    fn bin_split(radius: i64, fragments: &mut [Fragment], marks: &mut Vec<LineMark>) -> bool {
        if fragments.len() < 2 {
            return false;
        }

        fragments.sort_unstable_by(|a, b| a.rect.min_y.cmp(&b.rect.min_y));

        let mut any_round = false;

        for (i, fi) in fragments.iter().enumerate().take(fragments.len() - 1) {
            for fj in fragments.iter().skip(i + 1) {
                if fi.rect.max_y < fj.rect.min_y {
                    break;
                }
                if !fi.rect.is_intersect_border_include(&fj.rect) {
                    continue;
                }

                // MARK: the intersection, ensuring the right order for deterministic results

                let is_round = if fi.x_segment < fj.x_segment {
                    Self::cross_fragments(fi, fj, radius, marks)
                } else {
                    Self::cross_fragments(fj, fi, radius, marks)
                };

                any_round = any_round || is_round
            }
        }

        any_round
    }

    fn on_border_split(
        &mut self,
        border_x: i32,
        fragments: &[Fragment],
        vertical_segments: &mut [BorderVSegment],
    ) {
        let mut points = Vec::new();
        for fragment in fragments.iter() {
            if fragment.x_segment.b.x == border_x {
                points.push(fragment.x_segment.b)
            }
        }

        if points.is_empty() {
            return;
        }

        points.sort_unstable_by(|p0, p1| p0.y.cmp(&p1.y));
        vertical_segments.sort_by(|s0, s1| s0.y_range.min.cmp(&s1.y_range.min));

        let mut i = 0;
        for s in vertical_segments.iter() {
            while i < points.len() && points[i].y <= s.y_range.min {
                i += 1;
            }
            let mut j = i;
            while j < points.len() && points[j].y < s.y_range.max {
                self.marks.push(LineMark {
                    index: s.id,
                    point: points[j],
                });
                j += 1;
            }
        }
    }

    // tripletrail: a place where two edges meet is kept from whatever column it was found in, not only
    // from the one it lies in: `apply` drops what is found twice.
    fn cross_fragments(fi: &Fragment, fj: &Fragment, radius: i64, marks: &mut Vec<LineMark>) -> bool {
        Self::cross(fi.index, fj.index, &fi.x_segment, &fj.x_segment, marks, radius)
    }
}

#[cfg(test)]
mod tests {
    use crate::core::fill_rule::FillRule;
    use crate::core::overlay::{IntOverlayOptions, Overlay, ShapeType};
    use crate::core::overlay_rule::OverlayRule;
    use crate::core::solver::Solver;
    use alloc::vec;
    use alloc::vec::Vec;
    use i_float::int::point::IntPoint;
    use i_shape::int::area::Area;

    /// The number of outer rings and the doubled area of the union of `contours`.
    fn union(contours: &[Vec<IntPoint>], solver: Solver) -> (usize, i64) {
        let options = IntOverlayOptions {
            preserve_input_collinear: true,
            ..IntOverlayOptions::ogc()
        };
        let mut overlay = Overlay::new_custom(64, options, solver);
        for contour in contours {
            overlay.add_contour(contour, ShapeType::Subject);
        }
        let shapes = overlay.overlay(OverlayRule::Union, FillRule::NonZero);
        let area = shapes.iter().flatten().map(|c| c.area_two()).sum::<i64>();
        (shapes.len(), area.abs())
    }

    // tripletrail: areas side by side whose shared borders have other points on each side, long
    // edges over many columns, and points on the sides of columns.
    #[test]
    fn columns_find_what_a_list_finds() {
        let mut state = 7_u64;
        let mut random = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n) as i32
        };
        for turn in 0..4_000 {
            // Small coordinates, so that many edges are in line and many points on an edge.
            let step = [1, 4, 32, 1000][turn % 4];
            let contours: Vec<_> = (0..2 + random(8))
                .map(|_| {
                    let (x, y) = (random(24), random(24));
                    let (w, h) = (1 + random(24), 1 + random(24));
                    let corners = if random(2) == 0 {
                        vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
                    } else {
                        vec![(x, y), (x + w, y + random(5)), (x + random(5), y + h)]
                    };
                    corners
                        .into_iter()
                        .map(|(x, y)| IntPoint::new(x * step, y * step))
                        .collect()
                })
                .collect();
            assert_eq!(
                union(&contours, Solver::FRAG),
                union(&contours, Solver::LIST),
                "{contours:?}"
            );
        }
    }

    // tripletrail: two areas on either side of a straight border, each with points of its own on it.
    #[test]
    fn a_straight_border_is_found_in_every_column() {
        let mut state = 11_u64;
        let mut random = |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n) as i32
        };
        for _ in 0..200 {
            let mut border = |slope: i32| {
                let mut xs: Vec<i32> = (0..random(4)).map(|_| 1 + random(999)).collect();
                xs.extend([0, 1000]);
                xs.sort_unstable();
                xs.dedup();
                xs.iter().map(|x| IntPoint::new(*x, x * slope)).collect::<Vec<_>>()
            };
            for slope in [0, 3, -2] {
                let (mut above, mut below) = (border(slope), border(slope));
                above.extend([IntPoint::new(1000, 5000), IntPoint::new(0, 5000)]);
                below.extend([IntPoint::new(1000, -5000), IntPoint::new(0, -5000)]);
                assert_eq!(
                    union(&[above.clone(), below.clone()], Solver::FRAG),
                    (1, 2 * 1000 * 10_000),
                    "{above:?} {below:?}"
                );
            }
        }
    }
}
