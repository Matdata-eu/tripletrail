//! The route that crosses the fewest left-out edges: what to allow for a route to exist.

use crate::cancel::{Tally, stopped};
use crate::graph::Graph;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

const NONE: u32 = u32::MAX;

/// A left-out edge on a route.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossed {
    pub edge: u32,
    /// The vertices the route takes the edge between, in the route's direction.
    pub from: u32,
    pub to: u32,
    /// The edge's place among the edges of the route, from 1.
    pub seq: u32,
    /// The cost of the route up to the edge, without penalties.
    pub agg_cost: f64,
}

/// How far a vertex is: the left-out edges on the way, then the cost.
#[derive(Clone, Copy, PartialEq)]
struct Far {
    left_out: u32,
    cost: f64,
}

impl Far {
    const NEVER: Self = Self {
        left_out: u32::MAX,
        cost: f64::INFINITY,
    };

    fn cmp(&self, other: &Self) -> Ordering {
        self.left_out
            .cmp(&other.left_out)
            .then(self.cost.total_cmp(&other.cost))
    }
}

#[derive(PartialEq)]
struct Item {
    far: Far,
    node: u32,
}

impl Eq for Item {}

impl Ord for Item {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap.
        other
            .far
            .cmp(&self.far)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for Item {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// How a vertex was reached.
#[derive(Clone, Copy)]
struct Pred {
    node: u32,
    edge: u32,
    cost: f64,
}

/// For each of `targets`, the left-out edges on the route from `start` that crosses the fewest
/// of them and is then the cheapest, in its order: empty when a route crosses none, `None`
/// when there is no route at all. `left_out` is by edge, as `penalties` is: what an edge costs
/// more, as a multiple of its cost, which only steers the search.
///
/// The parts of an edge that points split it into count once.
pub fn fewest_left_out(
    graph: &Graph,
    left_out: &[bool],
    penalties: Option<&[f64]>,
    start: u32,
    targets: &[u32],
) -> Vec<Option<Vec<Crossed>>> {
    let is_left_out = |e: u32| left_out.get(e as usize).copied().unwrap_or(false);
    let factor = |e: u32| {
        1.0 + penalties
            .and_then(|p| p.get(e as usize))
            .copied()
            .unwrap_or(0.0)
    };
    let n = graph.num_vertices();
    let mut held = Tally::default();
    if !held.add(n * (size_of::<Far>() + size_of::<Pred>() + 2 * size_of::<bool>())) {
        return targets.iter().map(|_| None).collect();
    }
    let mut far = vec![Far::NEVER; n];
    let mut pred = vec![
        Pred {
            node: NONE,
            edge: NONE,
            cost: 0.0
        };
        n
    ];
    let mut settled = vec![false; n];
    let mut wanted = vec![false; n];
    let mut open = 0;
    for &t in targets {
        open += usize::from(!std::mem::replace(&mut wanted[t as usize], true));
    }
    let mut heap = BinaryHeap::new();
    far[start as usize] = Far {
        left_out: 0,
        cost: 0.0,
    };
    heap.push(Item {
        far: far[start as usize],
        node: start,
    });
    while let Some(Item { far: at, node: v }) = heap.pop() {
        if stopped() {
            break;
        }
        if std::mem::replace(&mut settled[v as usize], true) {
            continue;
        }
        if wanted[v as usize] {
            open -= 1;
            if open == 0 {
                break;
            }
        }
        let came_by = pred[v as usize].edge;
        for (head, cost, edge) in graph.arcs(v) {
            let next = Far {
                left_out: at.left_out + u32::from(edge != came_by && is_left_out(edge)),
                cost: at.cost + cost * factor(edge),
            };
            if !settled[head as usize] && next.cmp(&far[head as usize]).is_lt() {
                far[head as usize] = next;
                pred[head as usize] = Pred {
                    node: v,
                    edge,
                    cost,
                };
                heap.push(Item {
                    far: next,
                    node: head,
                });
            }
        }
    }
    targets
        .iter()
        .map(|&t| {
            settled[t as usize].then(|| {
                let mut steps = Vec::new();
                let mut to = t;
                while to != start {
                    let p = pred[to as usize];
                    steps.push((p, to));
                    to = p.node;
                }
                let mut crossed: Vec<Crossed> = Vec::new();
                let mut agg_cost = 0.0;
                for (seq, (p, to)) in (1..).zip(steps.into_iter().rev()) {
                    if is_left_out(p.edge) {
                        match crossed.iter_mut().find(|c| c.edge == p.edge) {
                            Some(c) if c.to == p.node => c.to = to,
                            Some(_) => {}
                            None => crossed.push(Crossed {
                                edge: p.edge,
                                from: p.node,
                                to,
                                seq,
                                agg_cost,
                            }),
                        }
                    }
                    agg_cost += p.cost;
                }
                held.add(size_of_val(crossed.as_slice()));
                crossed
            })
        })
        .collect()
}
