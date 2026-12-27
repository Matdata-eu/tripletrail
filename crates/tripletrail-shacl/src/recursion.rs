//! Which shapes refer to themselves, and which are too many shapes away from their last nested
//! one to be followed on the stack.

use crate::shapes::{Component, Shape, ShapeId, Target};

/// So many shapes deep, a nested check is put on a list instead of on the stack.
const INLINE: u32 = 16;

/// How a shape refers to others, itself included.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Links {
    /// The same for shapes that refer to each other, in any number of steps.
    pub group: u32,
    /// Whether the shape refers to itself, in any number of steps.
    pub recursive: bool,
    /// Whether it is recursive or refers to a recursive shape, in any number of steps.
    pub reaches: bool,
    /// Whether its checks are put on a list (`validate_listed.rs`): the recursive shapes, and
    /// one in so many of a deep nest.
    pub listed: bool,
    /// Whether it is listed or refers to a listed shape, in any number of steps.
    pub reaches_listed: bool,
}

/// The links of every shape, by its number.
pub(crate) fn links(shapes: &[Shape]) -> Vec<Links> {
    // Strongly connected components (Tarjan), without recursion: shapes may nest deeply.
    const NEW: u32 = u32::MAX;
    let nested: Vec<Vec<u32>> = shapes.iter().map(|s| nested(s, shapes)).collect();
    let mut out = vec![Links::default(); shapes.len()];
    let mut heights = vec![0u32; shapes.len()];
    let mut order = vec![NEW; shapes.len()];
    let mut low = vec![0u32; shapes.len()];
    let mut open = vec![false; shapes.len()];
    let (mut stack, mut groups, mut count) = (Vec::new(), 0, 0);
    for root in 0..shapes.len() {
        if order[root] != NEW {
            continue;
        }
        // A shape, and how many of its nested ones were followed.
        let mut path = vec![(root, 0usize)];
        while let Some((at, next)) = path.last_mut() {
            let at = *at;
            if *next == 0 {
                (order[at], low[at], open[at]) = (count, count, true);
                count += 1;
                stack.push(at);
            }
            if let Some(&to) = nested[at].get(*next) {
                *next += 1;
                let to = to as usize;
                if order[to] == NEW {
                    path.push((to, 0));
                } else if open[to] {
                    low[at] = low[at].min(order[to]);
                }
                // A shape without nested ones is not entered twice.
                continue;
            }
            path.pop();
            if let Some(&(from, _)) = path.last() {
                low[from] = low[from].min(low[at]);
            }
            if low[at] != order[at] {
                continue;
            }
            let start = stack.iter().rposition(|&s| s == at).unwrap_or(0);
            let group = stack.split_off(start);
            let recursive = group.len() > 1 || nested[at].contains(&(at as u32));
            let below = || {
                group
                    .iter()
                    .flat_map(|&s| &nested[s])
                    .map(|&n| n as usize)
                    .filter(|n| !group.contains(n))
            };
            let height = below().map(|n| heights[n] + 1).max().unwrap_or(0);
            let listed = recursive || height >= INLINE;
            let links = Links {
                group: groups,
                recursive,
                reaches: recursive || below().any(|n| out[n].reaches),
                listed,
                reaches_listed: listed || below().any(|n| out[n].reaches_listed),
            };
            groups += 1;
            for &s in &group {
                out[s] = links;
                heights[s] = if listed { 0 } else { height };
                open[s] = false;
            }
        }
    }
    out
}

/// The shapes whose answers a shape's own depends on.
fn nested(s: &Shape, shapes: &[Shape]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut add = |ids: &[ShapeId]| out.extend(ids.iter().map(|id| id.0));
    for c in &s.components {
        match c {
            Component::Property(p)
            | Component::Node(p)
            | Component::Not(p)
            | Component::SomeValue(p)
            | Component::MemberShape(p)
            | Component::ReifierShape { shape: p, .. } => add(&[*p]),
            Component::And(l) | Component::Or(l) | Component::Xone(l) => add(l),
            Component::Qualified {
                shape, siblings, ..
            } => {
                add(&[*shape]);
                add(siblings);
            }
            // It compares with the targets of the shape, which others may choose.
            Component::UniqueValuesFor { shape, .. } => {
                for t in &shapes[shape.0 as usize].targets {
                    if let Target::Where(w) = t {
                        add(&[*w]);
                    }
                }
            }
            _ => {}
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
