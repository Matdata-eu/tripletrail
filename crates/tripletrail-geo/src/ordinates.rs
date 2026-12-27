//! Ordinates in order, found from where they lie between the first and the last (#2476). For the
//! hundreds of thousands of a detailed shape that is far quicker than halving the list again and
//! again, and than sorting all of them at once.

use std::cmp::Ordering;

/// Where to look for an ordinate: the range from the first to the last is cut in as many steps as
/// there are ordinates.
struct Steps {
    /// Where the ordinates of each step begin, and those of the last one end.
    begin: Vec<u32>,
    first: f64,
    per_unit: f64,
}

impl Steps {
    /// Never less for a larger `v`.
    fn of(&self, v: f64) -> usize {
        step(v, self.first, self.per_unit, self.begin.len() - 2)
    }
}

fn step(v: f64, first: f64, per_unit: f64, last: usize) -> usize {
    (((v - first) * per_unit) as usize).min(last)
}

/// Puts `all` in the order of their ordinates `of`, and those with equal ones in that of `order`,
/// which orders ordinates too, if only near each other.
pub(crate) fn in_steps<T: Copy>(
    all: &mut Vec<T>,
    of: impl Fn(&T) -> f64,
    order: impl Fn(&T, &T) -> Ordering,
) {
    steps(all, &of, &order);
}

fn steps<T: Copy>(
    all: &mut Vec<T>,
    of: &impl Fn(&T) -> f64,
    order: &impl Fn(&T, &T) -> Ordering,
) -> Option<Steps> {
    let n = u32::try_from(all.len()).ok()?;
    let (low, high) = all
        .iter()
        .map(of)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
            (low.min(v), high.max(v))
        });
    let mut steps = Steps {
        begin: vec![0; all.len() + 2],
        first: low,
        per_unit: f64::from(n) / (high - low),
    };
    for v in all.iter() {
        let step = steps.of(of(v));
        steps.begin[step + 1] += 1;
    }
    let mut before = 0;
    for b in &mut steps.begin {
        before += *b;
        *b = before;
    }
    let mut next = steps.begin.clone();
    let mut sorted = all.clone();
    for v in all.iter() {
        let at = &mut next[steps.of(of(v))];
        sorted[*at as usize] = *v;
        *at += 1;
    }
    for two in steps.begin.windows(2) {
        if two[1] - two[0] > 1 {
            sorted[two[0] as usize..two[1] as usize].sort_unstable_by(order);
        }
    }
    *all = sorted;
    Some(steps)
}

/// Things with an ordinate each.
pub(crate) struct Ordinates<T> {
    all: Vec<T>,
    of: fn(&T) -> f64,
    /// `None` when they are in no order.
    steps: Option<Steps>,
}

impl<T: Copy> Ordinates<T> {
    /// `sorted` when they are looked for often enough to put them in order first.
    pub(crate) fn new(mut all: Vec<T>, of: fn(&T) -> f64, sorted: bool) -> Self {
        let order = |a: &T, b: &T| of(a).total_cmp(&of(b));
        let steps = sorted.then(|| steps(&mut all, &of, &order)).flatten();
        Self { all, of, steps }
    }

    /// The first that is not less than `v`, when they are in order: else the first one.
    fn from(&self, v: f64) -> usize {
        let Some(steps) = &self.steps else { return 0 };
        let step = steps.of(v);
        let (from, to) = (steps.begin[step] as usize, steps.begin[step + 1] as usize);
        from + self.all[from..to].partition_point(|x| (self.of)(x) < v)
    }

    /// `v`, or the nearest ordinate when that is within `tolerance`.
    pub(crate) fn snapped(&self, v: f64, tolerance: f64) -> f64 {
        let nearer = |best: (f64, f64), i: &T| {
            let i = (self.of)(i);
            let d = (i - v).abs();
            if d < best.0 { (d, i) } else { best }
        };
        let around = if self.steps.is_some() {
            let i = self.from(v);
            &self.all[i.saturating_sub(1)..(i + 1).min(self.all.len())]
        } else {
            &self.all[..]
        };
        let nearest = around.iter().fold((f64::INFINITY, v), nearer);
        if nearest.0 <= tolerance { nearest.1 } else { v }
    }

    /// Those from `low` to `high`, and perhaps others when they are in no order.
    pub(crate) fn between(&self, low: f64, high: f64) -> impl Iterator<Item = &T> {
        let sorted = self.steps.is_some();
        self.all[self.from(low)..]
            .iter()
            .take_while(move |x| !sorted || (self.of)(x) <= high)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_found_as_by_looking_at_all() {
        let mut state = 2476_u64;
        let mut next = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            state >> 33
        };
        let wide = |n: u64| (n % 997) as f64 * 0.25 - 90.0;
        let lists: [Vec<f64>; 6] = [
            (0..3_000).map(|_| wide(next())).collect(),
            // Nearly all in one step.
            (0..500)
                .map(|_| (next() % 50) as f64 * 1e-9)
                .chain([1e9])
                .collect(),
            vec![4.5; 40],
            vec![-0.0, 0.0, -1.0, 1.0],
            vec![-1e308, 1e308, 0.0, 5.0],
            vec![],
        ];
        for list in lists {
            let all = Ordinates::new(list.clone(), |v| *v, true);
            assert!(all.all.is_sorted(), "{:?}", all.all);
            let mut looked_for: Vec<f64> = (0..200).map(|_| wide(next()) + 0.01).collect();
            looked_for.extend(&list);
            looked_for.extend([-1e308, -1e300, 1e300, 1e308]);
            for v in looked_for {
                let near = |x: f64| list.iter().map(|i| (i - x).abs()).fold(f64::MAX, f64::min);
                let snapped = all.snapped(v, 0.1);
                assert_eq!(
                    (snapped - v).abs(),
                    if near(v) <= 0.1 { near(v) } else { 0.0 },
                    "{v}"
                );
                let count = list.iter().filter(|i| (v..=v + 1.0).contains(*i)).count();
                assert_eq!(all.between(v, v + 1.0).count(), count, "{v}");
            }
        }
    }
}
