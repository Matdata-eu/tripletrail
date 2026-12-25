//! Alternative routes that differ, on small networks whose answers are known.

use tripletrail_routing::*;

/// Edges `(source, target, cost)`, usable both ways, numbered in order.
fn network(edges: &[(u32, u32, f64)]) -> Graph {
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
    let n = edges.iter().map(|e| e.0.max(e.1) + 1).max().unwrap_or(0);
    Graph::build(n as usize, &rows, true)
}

const THREE: Alternatives<'static> = Alternatives {
    k: 3,
    max_shared: 0.6,
    max_stretch: 1.5,
    groups: None,
};

/// The edges and the cost of each route.
fn routes(g: &Graph, s: u32, t: u32, wanted: &Alternatives<'_>) -> Vec<(Vec<u32>, f64)> {
    alternative_routes(g, &mut SearchSpace::new(), s, t, wanted)
        .iter()
        .map(|p| {
            let sum: f64 = p.steps.iter().map(|s| s.cost).sum();
            assert_eq!(sum, p.total_cost());
            (p.steps.iter().filter_map(|s| s.edge).collect(), sum)
        })
        .collect()
}

/// Three lines from 0 to 9. The first has two tracks between each pair of its stations.
///   0 =1= 2 =3= 9   (edges 0-5, 10 each, the second track 10.1)
///   0 - 4 - 9       (edges 6 and 7, 17 each)
///   0 - 5 - 9       (edges 8 and 9, 20 each)
fn three_lines() -> Graph {
    network(&[
        (0, 1, 10.0),
        (0, 1, 10.1),
        (1, 2, 10.0),
        (1, 2, 10.1),
        (2, 9, 10.0),
        (2, 9, 10.1),
        (0, 4, 17.0),
        (4, 9, 17.0),
        (0, 5, 20.0),
        (5, 9, 20.0),
    ])
}

#[test]
fn a_line_with_two_tracks_is_one_line_when_grouped() {
    let g = three_lines();
    // The K shortest paths are all the first line.
    let near_copies = ksp(&g, &mut SearchSpace::new(), 0, 9, 3, false);
    assert!(near_copies.iter().all(|p| p.total_cost() < 31.0));
    // Its two tracks share no edge, so without groups they are two routes.
    let ungrouped = routes(&g, 0, 9, &THREE);
    assert_eq!(ungrouped.len(), 3);
    assert_eq!(ungrouped[0], (vec![0, 2, 4], 30.0));
    // With a group per line: three lines, cheapest first.
    let line = [0, 0, 0, 0, 0, 0, 1, 1, 2, 2];
    let grouped = Alternatives {
        groups: Some(&line),
        ..THREE
    };
    assert_eq!(
        routes(&g, 0, 9, &grouped),
        [
            (vec![0, 2, 4], 30.0),
            (vec![6, 7], 34.0),
            (vec![8, 9], 40.0)
        ]
    );
    // Asked for more than there are: the three there are.
    assert_eq!(routes(&g, 0, 9, &Alternatives { k: 8, ..grouped }).len(), 3);
    // The other way round too.
    assert_eq!(routes(&g, 9, 0, &grouped).len(), 3);
}

#[test]
fn no_route_costs_more_than_the_stretch() {
    let g = three_lines();
    let line = [0, 0, 0, 0, 0, 0, 1, 1, 2, 2];
    let within = |max_stretch: f64| {
        let wanted = Alternatives {
            groups: Some(&line),
            max_stretch,
            ..THREE
        };
        routes(&g, 0, 9, &wanted).len()
    };
    assert_eq!(within(1.0), 1);
    assert_eq!(within(1.2), 2);
    // 40 is exactly 4/3 of 30.
    assert_eq!(within(4.0 / 3.0), 3);
}

#[test]
fn the_shared_part_is_bounded() {
    // 0 -60- 1, then to 2 over edge 1 (40) or over edges 2 and 3 (20 + 25).
    let g = network(&[(0, 1, 60.0), (1, 2, 40.0), (1, 3, 20.0), (3, 2, 25.0)]);
    let shared = |max_shared: f64| {
        let wanted = Alternatives {
            max_shared,
            ..THREE
        };
        routes(&g, 0, 2, &wanted).len()
    };
    // The second route has 60 of its 105 on the first.
    assert_eq!(shared(0.5), 1);
    assert_eq!(shared(0.6), 2);
    // Even where everything may be shared, a route comes once.
    assert_eq!(shared(1.0), 2);
}

#[test]
fn no_second_route_no_route_and_no_way_to_go() {
    let g = network(&[(0, 1, 1.0), (1, 2, 1.0), (3, 4, 1.0)]);
    assert_eq!(routes(&g, 0, 2, &THREE), [(vec![0, 1], 2.0)]);
    assert!(routes(&g, 0, 4, &THREE).is_empty());
    assert!(routes(&g, 0, 0, &THREE).is_empty());
    assert!(routes(&g, 0, 2, &Alternatives { k: 0, ..THREE }).is_empty());
}

#[test]
fn routes_that_cost_nothing_differ_by_their_edges() {
    let g = network(&[(0, 1, 0.0), (1, 3, 0.0), (0, 2, 0.0), (2, 3, 0.0)]);
    let found = routes(&g, 0, 3, &THREE);
    assert_eq!(found.len(), 2);
    assert_ne!(found[0].0, found[1].0);
}

/// On random networks: the first route is a shortest one, and every answer keeps the bounds.
#[test]
fn every_answer_keeps_the_bounds() {
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let mut below = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let mut several = 0;
    for _ in 0..300 {
        let n = 5 + below(30) as u32;
        let edges: Vec<(u32, u32, f64)> = (0..n * 2)
            .map(|_| {
                let a = below(u64::from(n)) as u32;
                let b = below(u64::from(n)) as u32;
                (a, b, below(10) as f64)
            })
            .collect();
        let g = network(&edges);
        let last = g.num_vertices() as u32 - 1;
        let groups: Vec<u32> = (0..edges.len() as u32).map(|e| e / 2).collect();
        let wanted = Alternatives {
            k: 4,
            groups: (below(2) == 0).then_some(&groups[..]),
            ..THREE
        };
        let mut space = SearchSpace::new();
        let best = dijkstra(&g, &mut space, 0, &[last]).pop().flatten();
        let found = alternative_routes(&g, &mut space, 0, last, &wanted);
        let Some(best) = best else {
            assert!(found.is_empty());
            continue;
        };
        let best = best.total_cost();
        assert_eq!(found[0].total_cost(), best);
        several += usize::from(found.len() > 1);
        for (i, p) in found.iter().enumerate() {
            assert!(p.total_cost() <= best * 1.5 + 1e-9);
            let mut nodes: Vec<u32> = p.steps.iter().map(|s| s.node).collect();
            nodes.sort_unstable();
            nodes.dedup();
            assert_eq!(nodes.len(), p.steps.len(), "a loop in {p:?}");
            for q in &found[..i] {
                assert!(q.total_cost() <= p.total_cost());
                let group = |e: u32| wanted.groups.map_or(e, |g| g[e as usize]);
                let used: Vec<u32> = q
                    .steps
                    .iter()
                    .filter_map(|s| Some(group(s.edge?)))
                    .collect();
                let (mut shared, mut total) = (0.0, 0.0);
                for s in &p.steps {
                    let Some(e) = s.edge else { continue };
                    let length = if best == 0.0 { 1.0 } else { s.cost };
                    total += length;
                    if used.contains(&group(e)) {
                        shared += length;
                    }
                }
                assert!(shared <= 0.6 * total + 1e-6, "{shared} of {total}");
            }
        }
    }
    assert!(several > 50, "{several}");
}
