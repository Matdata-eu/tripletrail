//! Routes over several networks, on networks checked by hand and on random ones against every
//! route.

use tripletrail_routing::*;

/// Edges `(source, target, cost)`, usable both ways, numbered in order.
type Edges = [(u32, u32, f64)];

/// The network of `edges` without those `left_out`.
fn network(n: usize, edges: &Edges, left_out: &[u32]) -> Graph {
    let rows: Vec<EdgeRow> = edges
        .iter()
        .enumerate()
        .filter(|(i, _)| !left_out.contains(&(*i as u32)))
        .map(|(i, &(source, target, cost))| EdgeRow {
            id: i as u32,
            source,
            target,
            cost,
            reverse_cost: Some(cost),
        })
        .collect();
    Graph::build(n, &rows, true)
}

fn handover(node: u32, from: Option<u32>, to: Option<u32>, cost: f64) -> Handover {
    Handover {
        node,
        from,
        to,
        cost,
    }
}

/// A route as `network:node-edge` for each step, `network:node*` for a handover, and its cost.
fn text(route: Option<&StagedPath>) -> String {
    let Some(r) = route else {
        return "none".to_owned();
    };
    let last = r.path.steps.len() - 1;
    let steps: Vec<String> = r
        .path
        .steps
        .iter()
        .zip(&r.networks)
        .enumerate()
        .map(|(i, (s, network))| match s.edge {
            Some(e) => format!("{network}:{}-e{e}", s.node),
            None if i < last => format!("{network}:{}*", s.node),
            None => format!("{network}:{}", s.node),
        })
        .collect();
    format!("{} = {}", steps.join(" "), r.path.total_cost())
}

/// ```text
///   0 -e0(1)- 1 -e1(1)- 2 -e2(1)- 3       network 0 has no e2, network 1 no e0
///   0 -e3(9)- 4 -e4(9)- 3                 both have these
/// ```
#[test]
fn changes_where_it_is_cheapest() {
    let edges = [
        (0, 1, 1.0),
        (1, 2, 1.0),
        (2, 3, 1.0),
        (0, 4, 9.0),
        (4, 3, 9.0),
    ];
    let (first, second) = (network(6, &edges, &[2]), network(6, &edges, &[0]));
    let networks = [&first, &second];
    let route = |handovers: &[Handover], max: u32, s: u32, t: u32| {
        text(staged_routes(&networks, handovers, max, s, &[t])[0].as_ref())
    };
    let (at_1, at_2) = (
        handover(1, Some(0), Some(1), 5.0),
        handover(2, Some(0), Some(1), 4.0),
    );
    assert_eq!(
        route(&[at_1, at_2], 2, 0, 3),
        "0:0-e0 0:1-e1 0:2* 1:2-e2 1:3 = 7"
    );
    assert_eq!(route(&[at_1], 2, 0, 3), "0:0-e0 0:1* 1:1-e1 1:2-e2 1:3 = 8");
    // Without a change the long way is left, and it is cheaper than a dear change.
    let long_way = "0:0-e3 0:4-e4 0:3 = 18";
    assert_eq!(route(&[at_1, at_2], 0, 0, 3), long_way);
    assert_eq!(route(&[], 2, 0, 3), long_way);
    let dear = handover(1, None, None, 15.0);
    assert_eq!(route(&[dear], 2, 0, 3), long_way);
    // A change goes the way it is given, and either way with neither side named.
    assert_eq!(route(&[at_2], 2, 3, 0), "0:3-e4 0:4-e3 0:0 = 18");
    let any = handover(2, None, None, 4.0);
    assert_eq!(route(&[any], 2, 3, 0), "1:3-e2 1:2* 0:2-e1 0:1-e0 0:0 = 7");
    // No change where one network goes all the way for the same cost.
    let same = handover(1, None, None, 15.0);
    assert_eq!(route(&[same], 1, 0, 2), "0:0-e0 0:1-e1 0:2 = 2");
    assert_eq!(route(&[any], 2, 0, 5), "none");
    assert_eq!(route(&[any], 2, 3, 3), "0:3 = 0");
    let found = staged_routes(&networks, &[at_2], 2, 0, &[3, 5, 1, 3]);
    let found: Vec<String> = found.iter().map(|r| text(r.as_ref())).collect();
    assert_eq!(found[0], found[3]);
    assert_eq!(found[1..3], ["none", "0:0-e0 0:1 = 1"]);
}

/// A dearer way to a vertex with fewer handovers left behind it still counts: the cheap way to
/// 1 uses the only change, which the road to 3 needs.
#[test]
fn handovers_left_count() {
    let edges = [(0, 1, 1.0), (0, 1, 5.0), (1, 2, 1.0), (2, 3, 1.0)];
    let networks = [
        network(4, &edges, &[0, 3]),    // the dear e1, then e2
        network(4, &edges, &[0, 1, 2]), // only the last edge
        network(4, &edges, &[1, 2, 3]), // only the cheap e0
    ];
    let networks: Vec<&Graph> = networks.iter().collect();
    let handovers = [
        handover(1, Some(2), Some(0), 0.0),
        handover(2, Some(0), Some(1), 0.0),
    ];
    let route = |max| text(staged_routes(&networks, &handovers, max, 0, &[3])[0].as_ref());
    assert_eq!(route(0), "none");
    assert_eq!(route(1), "0:0-e1 0:1-e2 0:2* 1:2-e3 1:3 = 7");
    assert_eq!(route(2), "2:0-e0 2:1* 0:1-e2 0:2* 1:2-e3 1:3 = 3");
}

/// The least `(cost, handovers)` over every route that is in no vertex and network twice.
fn brute_force(
    edges: &Edges,
    left_out: &[Vec<u32>],
    handovers: &[Handover],
    max_handovers: u32,
    seen: &mut Vec<(u32, u32)>,
    so_far: (f64, u32),
    best: &mut Option<(f64, u32)>,
) {
    let (v, network) = *seen.last().unwrap();
    if v == TARGET && best.is_none_or(|b| so_far < b) {
        *best = Some(so_far);
    }
    let mut next = Vec::new();
    for (e, &(a, b, cost)) in edges.iter().enumerate() {
        if !left_out[network as usize].contains(&(e as u32)) {
            let further = (so_far.0 + cost, so_far.1);
            if v == a {
                next.push(((b, network), further));
            }
            if v == b {
                next.push(((a, network), further));
            }
        }
    }
    for h in handovers.iter().filter(|h| h.node == v) {
        for to in 0..left_out.len() as u32 {
            if h.from.is_none_or(|f| f == network)
                && h.to.is_none_or(|t| t == to)
                && so_far.1 < max_handovers
            {
                next.push(((v, to), (so_far.0 + h.cost, so_far.1 + 1)));
            }
        }
    }
    for (state, further) in next {
        if !seen.contains(&state) {
            seen.push(state);
            brute_force(
                edges,
                left_out,
                handovers,
                max_handovers,
                seen,
                further,
                best,
            );
            seen.pop();
        }
    }
}

const TARGET: u32 = 5;

#[test]
fn random_networks_against_every_route() {
    let mut state = 947_u64;
    let mut random = |below: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    // How often the best route has no, one, two or three handovers, or there is none.
    let mut seen_with = [0; 5];
    for _ in 0..10_000 {
        let edges: Vec<(u32, u32, f64)> = (0..8)
            .map(|i| {
                // A line from 0 to 5, and a few edges anywhere.
                let to = if i < TARGET { i + 1 } else { random(6) as u32 };
                (i % 6, to, random(5) as f64)
            })
            .collect();
        let left_out: Vec<Vec<u32>> = (0..3)
            .map(|_| (0..8).filter(|_| random(3) > 0).collect())
            .collect();
        let side = |random: &mut dyn FnMut(u64) -> u64| match random(4) {
            3 => None,
            network => Some(network as u32),
        };
        let handovers: Vec<Handover> = (0..9)
            .map(|_| Handover {
                node: random(6) as u32,
                from: side(&mut random),
                to: side(&mut random),
                cost: random(2) as f64,
            })
            .collect();
        let max = random(4) as u32;
        let mut best: Option<(f64, u32)> = None;
        for network in 0..3 {
            let mut seen = vec![(0, network)];
            brute_force(
                &edges,
                &left_out,
                &handovers,
                max,
                &mut seen,
                (0.0, 0),
                &mut best,
            );
        }
        let networks: Vec<Graph> = left_out.iter().map(|l| network(6, &edges, l)).collect();
        let networks: Vec<&Graph> = networks.iter().collect();
        let found = staged_routes(&networks, &handovers, max, 0, &[TARGET]).remove(0);
        let what = format!("{edges:?} without {left_out:?}, {handovers:?} at most {max}");
        let changes = found.as_ref().map(|r| {
            let inner = &r.path.steps[..r.path.steps.len() - 1];
            inner.iter().filter(|s| s.edge.is_none()).count() as u32
        });
        assert_eq!(
            found.as_ref().map(|r| r.path.total_cost()).zip(changes),
            best,
            "{what}"
        );
        seen_with[changes.map_or(4, |c| c as usize)] += 1;
        let Some(r) = found else { continue };
        // Every step is one its network, or a handover, allows.
        for (i, step) in r.path.steps.iter().enumerate().take(r.path.steps.len() - 1) {
            let (next, network, then) = (&r.path.steps[i + 1], r.networks[i], r.networks[i + 1]);
            let allowed = match step.edge {
                Some(e) => {
                    network == then
                        && networks[network as usize]
                            .arcs(step.node)
                            .any(|arc| arc == (next.node, step.cost, e))
                }
                None => handovers.iter().any(|h| {
                    (h.node, h.cost) == (step.node, step.cost)
                        && next.node == step.node
                        && network != then
                        && h.from.is_none_or(|f| f == network)
                        && h.to.is_none_or(|t| t == then)
                }),
            };
            assert!(allowed, "step {i} of {r:?}: {what}");
        }
    }
    assert!(seen_with.iter().all(|&n| n >= 5), "{seen_with:?}");
}
