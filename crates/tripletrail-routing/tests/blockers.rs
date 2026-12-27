//! The route with the fewest left-out edges, on networks checked by hand and on random ones
//! against every simple path.

use tripletrail_routing::*;

/// Edges `(source, target, cost)`, usable both ways, numbered in order.
fn network(n: usize, edges: &[(u32, u32, f64)]) -> Graph {
    let rows: Vec<EdgeRow> = edges
        .iter()
        .enumerate()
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

fn blockers(g: &Graph, left_out: &[u32], s: u32, t: u32) -> Option<Vec<u32>> {
    let mut flags = vec![false; 64];
    for &e in left_out {
        flags[e as usize] = true;
    }
    let found = fewest_left_out(g, &flags, None, s, &[t]).remove(0)?;
    Some(found.iter().map(|c| c.edge).collect())
}

/// ```text
///   0 -e0(1)- 1 -e1(1)- 2 -e2(1)- 3
///   0 -e3(9)- 4 -e4(9)- 3
/// ```
fn two_ways() -> Graph {
    network(
        6,
        &[
            (0, 1, 1.0),
            (1, 2, 1.0),
            (2, 3, 1.0),
            (0, 4, 9.0),
            (4, 3, 9.0),
        ],
    )
}

#[test]
fn fewer_edges_go_before_a_lower_cost() {
    let g = two_ways();
    // A route is left: nothing blocks.
    assert_eq!(blockers(&g, &[1], 0, 3), Some(vec![]));
    // One edge on the long way, two on the short one.
    assert_eq!(blockers(&g, &[0, 1, 4], 0, 3), Some(vec![4]));
    // One on each: the cheaper way.
    assert_eq!(blockers(&g, &[1, 4], 0, 3), Some(vec![1]));
    // Two that follow each other, on both ways: no single edge joins the two ends.
    assert_eq!(blockers(&g, &[1, 2, 3, 4], 0, 3), Some(vec![1, 2]));
    // Vertex 5 has no edges.
    assert_eq!(blockers(&g, &[1], 0, 5), None);
    assert_eq!(blockers(&g, &[1], 3, 3), Some(vec![]));
}

#[test]
fn a_crossed_edge_says_where_and_how_far() {
    let g = two_ways();
    let left_out = [false, true, false, false, true];
    let found = fewest_left_out(&g, &left_out, None, 3, &[0, 5, 0]);
    let expected = Some(vec![Crossed {
        edge: 1,
        from: 2,
        to: 1,
        seq: 2,
        agg_cost: 1.0,
    }]);
    assert_eq!(found, [expected.clone(), None, expected]);
    // Penalties steer the choice, and stay out of the cost: the short way now costs 33.
    let penalties = [10.0; 3];
    let found = fewest_left_out(&g, &left_out, Some(&penalties), 0, &[3]);
    assert_eq!(
        found[0],
        Some(vec![Crossed {
            edge: 4,
            from: 4,
            to: 3,
            seq: 2,
            agg_cost: 9.0,
        }])
    );
}

/// Points split an edge into parts with its id: crossing all of them allows one edge.
#[test]
fn the_parts_of_an_edge_count_once() {
    let rows = |parts: &[(u32, u32, u32)]| -> Vec<EdgeRow> {
        parts
            .iter()
            .map(|&(id, source, target)| EdgeRow {
                id,
                source,
                target,
                cost: 1.0,
                reverse_cost: Some(1.0),
            })
            .collect()
    };
    // Edge 0 in three parts, or edges 1 and 2, from 0 to 3.
    let g = Graph::build(
        5,
        &rows(&[(0, 0, 1), (0, 1, 2), (0, 2, 3), (1, 0, 4), (2, 4, 3)]),
        true,
    );
    let found = fewest_left_out(&g, &[true; 3], None, 0, &[3]).remove(0);
    let crossed = found.unwrap();
    assert_eq!(crossed.len(), 1);
    assert_eq!((crossed[0].edge, crossed[0].from, crossed[0].to), (0, 0, 3));
}

/// The least `(left-out edges, cost)` over every simple path.
fn brute_force(
    edges: &[(u32, u32, f64)],
    left_out: &[bool],
    seen: &mut Vec<u32>,
    t: u32,
    so_far: (u32, f64),
    best: &mut Option<(u32, f64)>,
) {
    let v = *seen.last().unwrap();
    if v == t {
        let better = best.is_none_or(|b| so_far.0 < b.0 || (so_far.0 == b.0 && so_far.1 < b.1));
        if better {
            *best = Some(so_far);
        }
        return;
    }
    for (e, &(a, b, cost)) in edges.iter().enumerate() {
        let next = match v {
            _ if v == a => b,
            _ if v == b => a,
            _ => continue,
        };
        if !seen.contains(&next) {
            seen.push(next);
            let further = (so_far.0 + u32::from(left_out[e]), so_far.1 + cost);
            brute_force(edges, left_out, seen, t, further, best);
            seen.pop();
        }
    }
}

#[test]
fn random_networks_against_every_path() {
    let mut state = 945_u64;
    let mut random = |below: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % below
    };
    let (mut blocked, mut disconnected) = (0, 0);
    for _ in 0..500 {
        let n = 7;
        let edges: Vec<(u32, u32, f64)> = (0..9)
            .map(|_| (random(n) as u32, random(n) as u32, (1 + random(20)) as f64))
            .collect();
        let left_out: Vec<bool> = edges.iter().map(|_| random(2) == 0).collect();
        let g = network(n as usize, &edges);
        let mut best = None;
        brute_force(&edges, &left_out, &mut vec![0], 6, (0, 0.0), &mut best);
        let found = fewest_left_out(&g, &left_out, None, 0, &[6]).remove(0);
        assert_eq!(
            found.as_ref().map(|f| f.len() as u32),
            best.map(|b| b.0),
            "{edges:?} without {left_out:?}"
        );
        let Some(found) = found else {
            disconnected += 1;
            continue;
        };
        blocked += u32::from(!found.is_empty());
        // Allowing just these edges gives a route, which costs what the best one does.
        let mut still = left_out.clone();
        for c in &found {
            assert!(std::mem::take(&mut still[c.edge as usize]));
        }
        let route = dijkstra(&g.without_edges(&still), &mut SearchSpace::new(), 0, &[6]);
        let cost = route[0].as_ref().unwrap().total_cost();
        assert_eq!(
            Some(cost),
            best.map(|b| b.1),
            "{edges:?} without {left_out:?}"
        );
    }
    assert!(
        blocked > 50 && disconnected > 50,
        "{blocked} {disconnected}"
    );
}
