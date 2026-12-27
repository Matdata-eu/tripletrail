//! Graph contraction as in pgr_contraction: dead-end and linear contraction, which shrink a
//! network to its junctions while keeping its costs. (Not to be confused with the contraction
//! hierarchies of [`crate::Cch`], which speed up searches.)

use crate::graph::Graph;
use crate::search::NONE;

/// A contraction method of pgr_contraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractionMethod {
    /// 1: remove vertices with a single neighbour.
    DeadEnd,
    /// 2: replace a vertex with exactly two neighbours by a shortcut between them.
    Linear,
}

/// A shortcut arc added by linear contraction.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcut {
    pub source: u32,
    pub target: u32,
    pub cost: f64,
    /// The vertices the shortcut replaces, sorted.
    pub contracted: Vec<u32>,
}

/// The result of a contraction.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contracted {
    /// Remaining vertices that absorbed dead ends, with the vertices they absorbed, sorted.
    pub vertices: Vec<(u32, Vec<u32>)>,
    /// Shortcuts left in the contracted graph, in the order they were made.
    pub shortcuts: Vec<Shortcut>,
}

struct Arc {
    a: u32,
    b: u32,
    cost: f64,
    /// The vertex whose removal made this arc, for shortcuts: it stands for that vertex and all
    /// that went with it ([`Work::under`]).
    replaces: u32,
    alive: bool,
}

struct Work {
    directed: bool,
    arcs: Vec<Arc>,
    /// Arcs incident to each vertex (either end); dead ones are skipped.
    incident: Vec<Vec<u32>>,
    alive: Vec<bool>,
    /// The removed vertices that belong to each vertex, each with those that belong to it in
    /// turn: the dead ends it absorbed and, once it is removed itself, what the shortcuts that
    /// went with it replaced. Lists are written out only for what is left at the end
    /// ([`Self::list`]).
    under: Vec<Vec<u32>>,
}

impl Work {
    /// The distinct neighbours of `v` other than itself, up to three.
    fn neighbours(&self, v: u32) -> Vec<u32> {
        let mut out = Vec::with_capacity(3);
        for &i in &self.incident[v as usize] {
            let arc = &self.arcs[i as usize];
            if !arc.alive {
                continue;
            }
            let w = if arc.a == v { arc.b } else { arc.a };
            if w != v && !out.contains(&w) {
                out.push(w);
                if out.len() == 3 {
                    break;
                }
            }
        }
        out
    }

    /// The cheapest live arc from `a` to `b` (either way round when undirected), of those at `v`,
    /// one of the two.
    fn cheapest(&self, v: u32, a: u32, b: u32) -> Option<u32> {
        self.incident[v as usize]
            .iter()
            .copied()
            .filter(|&i| {
                let arc = &self.arcs[i as usize];
                arc.alive
                    && ((arc.a == a && arc.b == b) || (!self.directed && arc.a == b && arc.b == a))
            })
            .min_by(|&x, &y| {
                self.arcs[x as usize]
                    .cost
                    .total_cmp(&self.arcs[y as usize].cost)
            })
    }

    /// Kills every arc at `v`, and `v`; what the dead shortcuts replaced now belongs to `v`.
    fn remove(&mut self, v: u32) {
        let under = &mut self.under[v as usize];
        for &i in &self.incident[v as usize] {
            let arc = &mut self.arcs[i as usize];
            // The two shortcuts of a directed graph replace the same vertex, one after the other.
            if std::mem::replace(&mut arc.alive, false)
                && arc.replaces != NONE
                && under.last() != Some(&arc.replaces)
            {
                under.push(arc.replaces);
            }
        }
        self.alive[v as usize] = false;
    }

    /// `roots` and all that belongs to them, sorted. `seen` is all false, and is left so.
    fn list(&self, roots: &[u32], seen: &mut [bool]) -> Vec<u32> {
        let mut out = Vec::new();
        let mut add = |of: &[u32], out: &mut Vec<u32>| {
            for &v in of {
                if !std::mem::replace(&mut seen[v as usize], true) {
                    out.push(v);
                }
            }
        };
        add(roots, &mut out);
        let mut next = 0;
        while next < out.len() {
            add(&self.under[out[next] as usize], &mut out);
            next += 1;
        }
        for &v in &out {
            seen[v as usize] = false;
        }
        out.sort_unstable();
        out
    }

    fn dead_end(&mut self, v: u32) -> Option<u32> {
        let [u] = self.neighbours(v)[..] else {
            return None;
        };
        self.remove(v);
        self.under[u as usize].push(v);
        Some(u)
    }

    fn linear(&mut self, v: u32) -> Option<[u32; 2]> {
        let [u, w] = self.neighbours(v)[..] else {
            return None;
        };
        // Each way through v must be usable in full or not at all.
        let pairs = if self.directed {
            let (uv, vw) = (self.cheapest(v, u, v), self.cheapest(v, v, w));
            let (wv, vu) = (self.cheapest(v, w, v), self.cheapest(v, v, u));
            if uv.is_some() != vw.is_some() || wv.is_some() != vu.is_some() {
                return None;
            }
            [(u, w, uv, vw), (w, u, wv, vu)]
        } else {
            [
                (u, w, self.cheapest(v, u, v), self.cheapest(v, v, w)),
                (0, 0, None, None),
            ]
        };
        if pairs.iter().all(|p| p.2.is_none()) {
            return None;
        }
        // All that belongs to v goes with it: also what a dearer way to a neighbour had replaced.
        self.remove(v);
        for (from, to, first, second) in pairs {
            let (Some(first), Some(second)) = (first, second) else {
                continue;
            };
            let i = self.arcs.len() as u32;
            self.arcs.push(Arc {
                a: from,
                b: to,
                cost: self.arcs[first as usize].cost + self.arcs[second as usize].cost,
                replaces: v,
                alive: true,
            });
            self.incident[from as usize].push(i);
            self.incident[to as usize].push(i);
        }
        Some([u, w])
    }
}

/// Contracts the graph (pgr_contraction): `methods` are applied in order, the whole sequence
/// `cycles` times; vertices marked in `forbidden` are kept. Each method runs until no vertex
/// qualifies. Vertices are visited in id order.
pub fn contract(
    graph: &Graph,
    directed: bool,
    methods: &[ContractionMethod],
    cycles: usize,
    forbidden: &[bool],
) -> Contracted {
    contract_and_left(graph, directed, methods, cycles, forbidden).0
}

/// [`contract`], and which vertices are left.
fn contract_and_left(
    graph: &Graph,
    directed: bool,
    methods: &[ContractionMethod],
    cycles: usize,
    forbidden: &[bool],
) -> (Contracted, Vec<bool>) {
    let n = graph.num_vertices();
    let mut work = Work {
        directed,
        arcs: Vec::with_capacity(graph.num_arcs()),
        incident: vec![Vec::new(); n],
        alive: vec![true; n],
        under: vec![Vec::new(); n],
    };
    for v in 0..n as u32 {
        for (w, cost, _) in graph.fwd.arcs(v) {
            // Undirected graphs have both arcs of every edge: keep one.
            if !directed && w < v {
                continue;
            }
            let i = work.arcs.len() as u32;
            work.arcs.push(Arc {
                a: v,
                b: w,
                cost,
                replaces: NONE,
                alive: true,
            });
            work.incident[v as usize].push(i);
            if w != v {
                work.incident[w as usize].push(i);
            }
        }
    }
    let mut queued = vec![false; n];
    for _ in 0..cycles {
        if crate::cancel::stopped_now() {
            break;
        }
        for &method in methods {
            let mut queue: std::collections::VecDeque<u32> = (0..n as u32)
                .filter(|&v| work.alive[v as usize] && !forbidden[v as usize])
                .collect();
            for &v in &queue {
                queued[v as usize] = true;
            }
            while let Some(v) = queue.pop_front() {
                if crate::cancel::stopped() {
                    break;
                }
                queued[v as usize] = false;
                if !work.alive[v as usize] {
                    continue;
                }
                let touched: Vec<u32> = match method {
                    ContractionMethod::DeadEnd => work.dead_end(v).into_iter().collect(),
                    ContractionMethod::Linear => work.linear(v).map(Vec::from).unwrap_or_default(),
                };
                for t in touched {
                    if !forbidden[t as usize] && !std::mem::replace(&mut queued[t as usize], true) {
                        queue.push_back(t);
                    }
                }
            }
        }
    }
    let mut seen = vec![false; n];
    let vertices = (0..n as u32)
        .filter(|&v| work.alive[v as usize] && !work.under[v as usize].is_empty())
        .map(|v| (v, work.list(&work.under[v as usize], &mut seen)))
        .collect();
    let shortcuts = (work.arcs.iter())
        .filter(|arc| arc.alive && arc.replaces != NONE)
        .map(|arc| Shortcut {
            source: arc.a,
            target: arc.b,
            cost: arc.cost,
            contracted: work.list(&[arc.replaces], &mut seen),
        })
        .collect();
    let contracted = Contracted {
        vertices,
        shortcuts,
    };
    (contracted, work.alive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::EdgeRow;

    fn graph(edges: &[(u32, u32, f64)], n: usize, directed: bool) -> Graph {
        let rows: Vec<EdgeRow> = edges
            .iter()
            .enumerate()
            .map(|(i, &(s, t, c))| EdgeRow {
                id: i as u32,
                source: s,
                target: t,
                cost: c,
                reverse_cost: Some(c),
            })
            .collect();
        Graph::build(n, &rows, directed)
    }

    #[test]
    fn dead_ends_and_chains() {
        // A square 0-1-2-3-0 where 1 has a dangling branch 1-4-5, and 2-3 runs through 6.
        let g = graph(
            &[
                (0, 1, 1.0),
                (1, 2, 1.0),
                (2, 6, 1.0),
                (6, 3, 2.0),
                (3, 0, 1.0),
                (1, 4, 1.0),
                (4, 5, 1.0),
            ],
            7,
            false,
        );
        let none = vec![false; 7];
        let dead = contract(&g, false, &[ContractionMethod::DeadEnd], 1, &none);
        assert_eq!(dead.vertices, [(1, vec![4, 5])]);
        assert!(dead.shortcuts.is_empty());
        let both = contract(
            &g,
            false,
            &[ContractionMethod::DeadEnd, ContractionMethod::Linear],
            1,
            &none,
        );
        // After the dead ends the square is a 5-cycle; contracting in id order folds it up
        // until two vertices joined by two arcs are left (the shortcut carries 1's dead ends).
        assert!(both.vertices.is_empty());
        assert_eq!(
            both.shortcuts,
            [Shortcut {
                source: 6,
                target: 3,
                cost: 4.0,
                contracted: vec![0, 1, 2, 4, 5]
            }]
        );
        // Forbidding 6 keeps it.
        let mut keep = none.clone();
        keep[6] = true;
        let linear = contract(&g, false, &[ContractionMethod::Linear], 1, &keep);
        assert!(linear.shortcuts.iter().all(|s| !s.contracted.contains(&6)));
        // Directed: a one-way chain 0 -> 1 -> 2 contracts to 0 -> 2.
        let rows = [
            EdgeRow {
                id: 0,
                source: 0,
                target: 1,
                cost: 1.0,
                reverse_cost: None,
            },
            EdgeRow {
                id: 1,
                source: 1,
                target: 2,
                cost: 2.0,
                reverse_cost: None,
            },
            EdgeRow {
                id: 2,
                source: 2,
                target: 3,
                cost: 1.0,
                reverse_cost: Some(1.0),
            },
            EdgeRow {
                id: 3,
                source: 0,
                target: 3,
                cost: 1.0,
                reverse_cost: Some(1.0),
            },
        ];
        let d = Graph::build(4, &rows, true);
        let c = contract(&d, true, &[ContractionMethod::Linear], 1, &[false; 4]);
        assert_eq!(
            c.shortcuts[0],
            Shortcut {
                source: 0,
                target: 2,
                cost: 3.0,
                contracted: vec![1]
            }
        );
    }

    /// A long chain becomes one shortcut (one each way when directed), at either end's cost and
    /// with every vertex between them, whichever way its ids run.
    #[test]
    fn a_chain_becomes_one_shortcut() {
        const N: u32 = 100_000;
        let mut mixed: Vec<u32> = (0..N).collect();
        mixed.sort_by_key(|&v| v.wrapping_mul(0x9E37_79B1));
        for directed in [false, true] {
            for ids in [(0..N).collect(), (0..N).rev().collect(), mixed.clone()] {
                let edges: Vec<_> = ids.windows(2).map(|w| (w[0], w[1], 1.0)).collect();
                let (first, last) = (ids[0], ids[N as usize - 1]);
                let g = graph(&edges, N as usize, directed);
                let mut ends = vec![false; N as usize];
                ends[first as usize] = true;
                ends[last as usize] = true;
                let c = contract(&g, directed, &[ContractionMethod::Linear], 1, &ends);
                assert!(c.vertices.is_empty());
                assert_eq!(c.shortcuts.len(), if directed { 2 } else { 1 });
                let between: Vec<u32> = (0..N).filter(|v| ![first, last].contains(v)).collect();
                for s in &c.shortcuts {
                    assert!([(first, last), (last, first)].contains(&(s.source, s.target)));
                    assert_eq!(s.cost, f64::from(N - 1));
                    assert_eq!(s.contracted, between);
                }
            }
        }
    }

    /// Every vertex is left in the network, or listed with what replaced it (#2546).
    #[test]
    fn no_vertex_gets_lost() {
        let mut seed = 2546_u32;
        let mut below = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        for round in 0..300 {
            let n = 4 + below(9);
            let directed = round % 2 == 0;
            let rows: Vec<EdgeRow> = (0..n + below(5))
                .map(|id| EdgeRow {
                    id,
                    // A tree, then more edges.
                    source: if id + 1 < n { id + 1 } else { below(n) },
                    target: if id + 1 < n { below(id + 1) } else { below(n) },
                    cost: f64::from(below(20)),
                    reverse_cost: Some(f64::from(below(20))),
                })
                .collect();
            let g = Graph::build(n as usize, &rows, directed);
            let mut forbidden = vec![false; n as usize];
            forbidden[below(n) as usize] = true;
            let methods = [ContractionMethod::DeadEnd, ContractionMethod::Linear];
            let (c, alive) = contract_and_left(&g, directed, &methods, 2, &forbidden);
            let mut listed = vec![false; n as usize];
            let lists = c.vertices.iter().map(|v| &v.1);
            for v in lists
                .chain(c.shortcuts.iter().map(|s| &s.contracted))
                .flatten()
            {
                listed[*v as usize] = true;
            }
            for v in 0..n as usize {
                assert!(alive[v] != listed[v], "round {round}, vertex {v}: {c:?}");
            }
        }
    }
}
