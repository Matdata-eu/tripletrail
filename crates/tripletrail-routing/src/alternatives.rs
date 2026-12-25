//! Alternative routes that differ from each other, by the penalty method: search, raise the
//! cost of what the route used, search again.

use crate::graph::{FxMap, FxSet, Graph};
use crate::search::{Item, Path, SearchSpace};
use std::collections::BinaryHeap;

/// What the cost of a used edge is multiplied by after each search.
const PENALTY: f64 = 1.4;
/// The most an edge's cost is multiplied by, so that sums of raised costs stay exact enough.
const MAX_PENALTY: f64 = 1e9;
/// The search stops after this many routes in a row that are no new alternative.
const FRUITLESS: usize = 10;
/// Room for rounding in sums of costs.
const ROUNDING: f64 = 1e-9;

/// Which routes count as alternatives (see [`alternative_routes`]).
#[derive(Debug, Clone, Copy)]
pub struct Alternatives<'a> {
    /// At most this many routes, the best one included.
    pub k: usize,
    /// The largest share (0 to 1) of a route's cost on edges of any one cheaper route.
    pub max_shared: f64,
    /// The most a route may cost, as a multiple (at least 1) of the best one's cost.
    pub max_stretch: f64,
    /// The group of each edge, by edge id: edges of one group count as the same edge. Without
    /// it, and for ids past its end, each edge is only the same as itself.
    pub groups: Option<&'a [u32]>,
}

impl Alternatives<'_> {
    fn group(&self, edge: u32) -> u32 {
        self.groups
            .and_then(|g| g.get(edge as usize))
            .copied()
            .unwrap_or(edge)
    }
}

/// Up to `wanted.k` loopless routes from `s` to `t` that differ from each other, cheapest
/// first; the first is a shortest path. Fewer when the network has no more, or when none
/// turns up in `10 * k` searches.
///
/// The raised costs only choose the routes: the costs in the answer are the graph's.
pub fn alternative_routes(
    graph: &Graph,
    space: &mut SearchSpace,
    s: u32,
    t: u32,
    wanted: &Alternatives<'_>,
) -> Vec<Path> {
    if wanted.k == 0 || s == t {
        return Vec::new();
    }
    let Some(corridor) = Corridor::new(graph, s, t, wanted.max_stretch) else {
        return Vec::new();
    };
    let mut penalties: FxMap<u32, f64> = FxMap::default();
    let mut found: Vec<Route> = Vec::new();
    let mut fruitless = 0;
    for _ in 0..wanted.k.saturating_mul(10) {
        let Some(path) = corridor.search(graph, space, s, t, wanted, &penalties) else {
            break;
        };
        if crate::cancel::stopped_now() {
            break;
        }
        let route = Route::new(path, wanted, corridor.best == 0.0);
        for &g in &route.groups {
            let p = penalties.entry(g).or_insert(1.0);
            *p = (*p * PENALTY).min(MAX_PENALTY);
        }
        if route.path.total_cost() <= corridor.limit
            && found.iter().all(|f| f.differs(&route, wanted.max_shared))
        {
            found.push(route);
            fruitless = 0;
            if found.len() == wanted.k {
                break;
            }
        } else {
            fruitless += 1;
            if fruitless == FRUITLESS {
                break;
            }
        }
    }
    // Stable: of two routes of one cost, the one found first stays first, as `differs` counts.
    found.sort_by(|a, b| a.path.total_cost().total_cmp(&b.path.total_cost()));
    found.into_iter().map(|r| r.path).collect()
}

/// A route found, with what its overlap with others is measured on.
struct Route {
    path: Path,
    /// The groups of its edges.
    groups: FxSet<u32>,
    /// The group and the length of each step: its cost, or 1 where every route costs nothing.
    parts: Vec<(u32, f64)>,
}

impl Route {
    fn new(path: Path, wanted: &Alternatives<'_>, free: bool) -> Self {
        let parts: Vec<(u32, f64)> = path
            .steps
            .iter()
            .filter_map(|s| Some((wanted.group(s.edge?), if free { 1.0 } else { s.cost })))
            .collect();
        Self {
            groups: parts.iter().map(|p| p.0).collect(),
            parts,
            path,
        }
    }

    /// Whether `later`, found after this route, is an alternative next to it: of the two, the
    /// one that comes after the other in the answer shares at most `max_shared` with it.
    fn differs(&self, later: &Self, max_shared: f64) -> bool {
        let same = |a: &Path, b: &Path| {
            a.steps.len() == b.steps.len()
                && a.steps.iter().zip(&b.steps).all(|(x, y)| x.edge == y.edge)
        };
        let (first, second) = if later.path.total_cost() < self.path.total_cost() {
            (later, self)
        } else {
            (self, later)
        };
        second.shared_with(first) <= max_shared + ROUNDING && !same(&self.path, &later.path)
    }

    /// The share of this route on groups of `other`.
    fn shared_with(&self, other: &Self) -> f64 {
        let (mut shared, mut total) = (0.0, 0.0);
        for (g, length) in &self.parts {
            total += length;
            if other.groups.contains(g) {
                shared += length;
            }
        }
        if total > 0.0 { shared / total } else { 1.0 }
    }
}

/// The part of the graph that routes within the stretch bound can use.
struct Corridor {
    /// The cost of the best route.
    best: f64,
    /// The most a route may cost.
    limit: f64,
    /// The cost from `s` to each vertex; infinite where a route through it would cost too much.
    from: Vec<f64>,
    /// The cost from each vertex to `t`, as far as `limit`. It stays a consistent A* heuristic
    /// when costs are raised.
    to: Vec<f64>,
}

impl Corridor {
    /// `None` when no route leads from `s` to `t`.
    fn new(graph: &Graph, s: u32, t: u32, max_stretch: f64) -> Option<Self> {
        let n = graph.num_vertices();
        let limit = |best: f64| best * max_stretch * (1.0 + ROUNDING);
        let mut to = vec![f64::INFINITY; n];
        let mut heap = BinaryHeap::new();
        to[t as usize] = 0.0;
        heap.push(Item { key: 0.0, node: t });
        let mut bound = f64::INFINITY;
        while let Some(Item { key: d, node: u }) = heap.pop() {
            if d > bound || crate::cancel::stopped() {
                break;
            }
            if d > to[u as usize] {
                continue;
            }
            if u == s {
                bound = limit(d);
            }
            for (v, w, _) in graph.bwd.arcs(u) {
                let nd = d + w;
                if nd < to[v as usize] && nd <= bound {
                    to[v as usize] = nd;
                    heap.push(Item { key: nd, node: v });
                }
            }
        }
        let best = to[s as usize];
        if best.is_infinite() {
            return None;
        }
        let limit = limit(best);
        let mut from = vec![f64::INFINITY; n];
        heap.clear();
        from[s as usize] = 0.0;
        heap.push(Item { key: 0.0, node: s });
        while let Some(Item { key: d, node: u }) = heap.pop() {
            if crate::cancel::stopped() {
                break;
            }
            if d > from[u as usize] {
                continue;
            }
            for (v, w, _) in graph.fwd.arcs(u) {
                let nd = d + w;
                if nd < from[v as usize] && nd + to[v as usize] <= limit {
                    from[v as usize] = nd;
                    heap.push(Item { key: nd, node: v });
                }
            }
        }
        Some(Self {
            best,
            limit,
            from,
            to,
        })
    }

    /// The cheapest path under the raised costs, over arcs that a route within the bound can
    /// use (A*). Its steps have the graph's own costs.
    fn search(
        &self,
        graph: &Graph,
        space: &mut SearchSpace,
        s: u32,
        t: u32,
        wanted: &Alternatives<'_>,
        penalties: &FxMap<u32, f64>,
    ) -> Option<Path> {
        // Where every route costs nothing there is no cost to raise: a used edge gets one.
        let unit = if self.best == 0.0 { 1.0 } else { 0.0 };
        space.reset(graph.num_vertices());
        space.start(s, self.to[s as usize]);
        while let Some(Item { key, node: u }) = space.heap.pop() {
            if crate::cancel::stopped() {
                break;
            }
            let ui = u as usize;
            let d = space.dist[ui];
            if space.settled[ui] || key > d + self.to[ui] {
                continue;
            }
            space.settled[ui] = true;
            if u == t {
                break;
            }
            for (v, w, e) in graph.fwd.arcs(u) {
                let h = self.to[v as usize];
                if self.from[ui] + w + h > self.limit {
                    continue;
                }
                let raised = match penalties.get(&wanted.group(e)) {
                    Some(p) => w * p + unit * (p - 1.0),
                    None => w,
                };
                let nd = d + raised;
                space.relax(v, nd, nd + h, u, e, w);
            }
        }
        space.path_to(s, t)
    }
}
