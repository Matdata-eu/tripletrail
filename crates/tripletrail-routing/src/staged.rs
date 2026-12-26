//! One route over several networks (a vehicle's each), with places to change between them.

use crate::cancel::{Tally, stopped};
use crate::graph::Graph;
use crate::search::{Path, PathStep};
use std::cmp::Ordering;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, HashMap};

/// A place where a route may go on in another network.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handover {
    pub node: u32,
    /// The networks before and after, by index; `None` is any.
    pub from: Option<u32>,
    pub to: Option<u32>,
    pub cost: f64,
}

/// A route through several networks.
#[derive(Debug, Clone, PartialEq)]
pub struct StagedPath {
    /// The steps of all its legs. A handover is a step without an edge, at its vertex and with
    /// its cost, before the first step of the next leg.
    pub path: Path,
    /// The network of each step; of a handover, the one it leaves.
    pub networks: Vec<u32>,
}

/// A vertex, reached in a network after some handovers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    node: u32,
    network: u32,
    handovers: u32,
}

#[derive(PartialEq)]
struct Item {
    cost: f64,
    state: State,
}

impl Eq for Item {}

impl Ord for Item {
    fn cmp(&self, other: &Self) -> Ordering {
        let key = |s: &State| (s.handovers, s.network, s.node);
        // Min-heap: the cheapest, then the fewest handovers.
        other
            .cost
            .total_cmp(&self.cost)
            .then_with(|| key(&other.state).cmp(&key(&self.state)))
    }
}

impl PartialOrd for Item {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// How a state was reached.
#[derive(Clone, Copy)]
enum Came {
    Start,
    Edge { from: u32, edge: u32, cost: f64 },
    Handover { from: u32, cost: f64 },
}

/// What is known of the vertices in one network after one number of handovers.
struct Layer {
    cost: Vec<f64>,
    came: Vec<Came>,
}

/// The states reached so far, a layer for each network and number of handovers that is.
struct Reached {
    vertices: usize,
    layers: HashMap<(u32, u32), Layer>,
    held: Tally,
}

impl Reached {
    /// Whether `cost` is the least so far for `state`, which is then reached by `came`. Never
    /// when there is no memory left for its layer: the search then stops at its next step.
    fn improve(&mut self, state: State, cost: f64, came: Came) -> bool {
        let n = self.vertices;
        let layer = match self.layers.entry((state.network, state.handovers)) {
            Entry::Occupied(layer) => layer.into_mut(),
            Entry::Vacant(place) => {
                if !self.held.add(n * (size_of::<f64>() + size_of::<Came>())) {
                    return false;
                }
                place.insert(Layer {
                    cost: vec![f64::INFINITY; n],
                    came: vec![Came::Start; n],
                })
            }
        };
        let i = state.node as usize;
        let better = cost < layer.cost[i];
        if better {
            layer.cost[i] = cost;
            layer.came[i] = came;
        }
        better
    }

    /// The route to `end`, a state that was reached.
    fn path(&self, end: State) -> StagedPath {
        let mut back = vec![(end, None, 0.0)];
        let mut at = end;
        loop {
            let layer = &self.layers[&(at.network, at.handovers)];
            match layer.came[at.node as usize] {
                Came::Start => break,
                Came::Edge { from, edge, cost } => {
                    at.node = from;
                    back.push((at, Some(edge), cost));
                }
                Came::Handover { from, cost } => {
                    at.network = from;
                    at.handovers -= 1;
                    back.push((at, None, cost));
                }
            }
        }
        let mut agg_cost = 0.0;
        let mut steps = Vec::with_capacity(back.len());
        let mut networks = Vec::with_capacity(back.len());
        for (state, edge, cost) in back.into_iter().rev() {
            networks.push(state.network);
            steps.push(PathStep {
                node: state.node,
                edge,
                cost,
                agg_cost,
            });
            agg_cost += cost;
        }
        StagedPath {
            path: Path {
                start_vid: at.node,
                end_vid: end.node,
                steps,
            },
            networks,
        }
    }
}

/// The cheapest route from `start` to each of `targets`, in their order, over `networks`, which
/// have the same vertices: it starts in any of them, and changes to another at one of
/// `handovers`, at most `max_handovers` times. Of routes that cost the same, the one with the
/// fewest handovers. `None` where there is no route.
pub fn staged_routes(
    networks: &[&Graph],
    handovers: &[Handover],
    max_handovers: u32,
    start: u32,
    targets: &[u32],
) -> Vec<Option<StagedPath>> {
    let n = networks.first().map_or(0, |g| g.num_vertices());
    let mut places: HashMap<u32, Vec<Handover>> = HashMap::new();
    for h in handovers {
        places.entry(h.node).or_default().push(*h);
    }
    let mut ends: HashMap<u32, Option<State>> = targets.iter().map(|&t| (t, None)).collect();
    let mut open = ends.len();
    // The fewest handovers a vertex was settled with, by network. It was no dearer then, so a
    // later state with as many or more leads nowhere better.
    let mut held = Tally::default();
    if !held.add(n * networks.len() * size_of::<u32>()) {
        return targets.iter().map(|_| None).collect();
    }
    let mut fewest = vec![vec![u32::MAX; n]; networks.len()];
    let mut reached = Reached {
        vertices: n,
        layers: HashMap::new(),
        held,
    };
    let mut heap = BinaryHeap::new();
    for network in 0..networks.len() as u32 {
        let state = State {
            node: start,
            network,
            handovers: 0,
        };
        if reached.improve(state, 0.0, Came::Start) {
            heap.push(Item { cost: 0.0, state });
        }
    }
    while let Some(Item { cost: at, state }) = heap.pop() {
        if open == 0 || stopped() {
            break;
        }
        let settled = &mut fewest[state.network as usize][state.node as usize];
        if *settled <= state.handovers {
            continue;
        }
        *settled = state.handovers;
        if let Some(end) = ends.get_mut(&state.node)
            && end.is_none()
        {
            *end = Some(state);
            open -= 1;
        }
        for (head, cost, edge) in networks[state.network as usize].arcs(state.node) {
            let next = State {
                node: head,
                ..state
            };
            if fewest[state.network as usize][head as usize] <= next.handovers {
                continue;
            }
            let came = Came::Edge {
                from: state.node,
                edge,
                cost,
            };
            if reached.improve(next, at + cost, came) {
                heap.push(Item {
                    cost: at + cost,
                    state: next,
                });
            }
        }
        if state.handovers == max_handovers {
            continue;
        }
        for h in places.get(&state.node).into_iter().flatten() {
            if h.from.is_some_and(|from| from != state.network) {
                continue;
            }
            let to = h.to.map_or(0..networks.len() as u32, |to| to..to + 1);
            for network in to.filter(|&to| to != state.network) {
                let next = State {
                    network,
                    handovers: state.handovers + 1,
                    ..state
                };
                let came = Came::Handover {
                    from: state.network,
                    cost: h.cost,
                };
                if reached.improve(next, at + h.cost, came) {
                    heap.push(Item {
                        cost: at + h.cost,
                        state: next,
                    });
                }
            }
        }
    }
    targets
        .iter()
        .map(|t| {
            let route = reached.path(ends[t]?);
            reached.held.path(&route.path).then_some(route)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cancel::{Budget, Control, scope};
    use std::sync::Arc;

    /// A layer is made only when the budget has room for it.
    #[test]
    fn no_layer_past_the_budget() {
        const N: usize = 1000;
        let layer = N * (size_of::<f64>() + size_of::<Came>());
        let budget = Budget::new(2 * layer);
        let control = Control::new(Arc::new(|| false)).with_budget(Arc::clone(&budget));
        scope(Some(control), || {
            let mut reached = Reached {
                vertices: N,
                layers: HashMap::new(),
                held: Tally::default(),
            };
            let made: Vec<bool> = (0..16)
                .map(|network| {
                    let state = State {
                        node: 0,
                        network,
                        handovers: 0,
                    };
                    reached.improve(state, 0.0, Came::Start)
                })
                .collect();
            assert_eq!(made.iter().filter(|&&m| m).count(), 2);
            assert_eq!(reached.layers.len(), 2);
        });
        assert!(budget.is_over());
    }
}
