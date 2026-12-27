//! The `pgr:` functions against the answers of pgRouting in `tests/pgrouting/`, where the README
//! says how they are made and how to add a function (#2538).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;
use tripletrail::Engine;
use tripletrail::oxigraph::model::Term;
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::pgr::PGROUTING_FUNCTIONS;

const ANSWERS: &str = include_str!("pgrouting/answers.txt");
const DIFFERENCES: &str = include_str!("pgrouting/differences.txt");
const NOT_COMPARED: &str = include_str!("pgrouting/not_compared.txt");

type Id = i64;

/// One row of an answer: the values by column, `""` for none.
type Row = BTreeMap<String, String>;

#[derive(Default)]
struct Net {
    /// id, source, target, cost, reverse cost.
    edges: Vec<(Id, Id, Id, f64, f64)>,
    at: BTreeMap<Id, (f64, f64)>,
    /// pid, edge, fraction.
    points: Vec<(Id, Id, f64)>,
    /// cost, edges.
    turns: Vec<(f64, Vec<Id>)>,
}

fn numbers(text: &str) -> Vec<Vec<f64>> {
    text.split("; ")
        .map(|r| r.split(' ').map(|n| n.parse().expect(n)).collect())
        .collect()
}

/// The networks and the columns of the functions, from the comments at the start of the file.
fn read(text: &str) -> (BTreeMap<&str, Net>, BTreeMap<&str, Vec<&str>>) {
    let mut nets: BTreeMap<&str, Net> = BTreeMap::new();
    let mut columns = BTreeMap::new();
    for line in text.lines().filter_map(|l| l.strip_prefix("# ")) {
        let Some((head, body)) = line.split_once(" = ") else {
            continue;
        };
        let (what, name) = head.split_once(' ').expect(head);
        if what == "columns" {
            columns.insert(name, body.split(' ').collect());
            continue;
        }
        let net = nets.entry(name).or_default();
        for r in numbers(body) {
            match what {
                "edges" => net
                    .edges
                    .push((r[0] as Id, r[1] as Id, r[2] as Id, r[3], r[4])),
                "at" => _ = net.at.insert(r[0] as Id, (r[1], r[2])),
                "points" => net.points.push((r[0] as Id, r[1] as Id, r[2])),
                "turns" => net
                    .turns
                    .push((r[0], r[1..].iter().map(|e| *e as Id).collect())),
                _ => panic!("{head}"),
            }
        }
    }
    (nets, columns)
}

/// A call: the function, and its words with a value or without.
struct Call<'a> {
    function: &'a str,
    given: BTreeMap<&'a str, &'a str>,
}

impl<'a> Call<'a> {
    fn new(text: &'a str) -> Self {
        let mut words = text.split(' ');
        Self {
            function: words.next().expect(text),
            given: words
                .map(|w| w.split_once('=').unwrap_or((w, "")))
                .collect(),
        }
    }

    fn ids(&self, key: &str) -> Vec<Id> {
        let text = self.given.get(key).copied().unwrap_or("");
        text.split(',').filter_map(|v| v.parse().ok()).collect()
    }

    fn directed(&self) -> bool {
        self.given.get("directed") != Some(&"false")
    }

    /// The edges with the columns that `kind` stands for in compare.py.
    fn edges(net: &Net, kind: &str) -> String {
        let columns = match kind {
            "plain" => "?cost ?reverse_cost",
            "oneway" => "?cost",
            "xy" => "?cost ?reverse_cost ?x1 ?y1 ?x2 ?y2",
            "capacity" => "?capacity ?reverse_capacity",
            "mincost" => "?capacity ?reverse_capacity ?cost ?reverse_cost",
            _ => panic!("{kind}"),
        };
        let mut rows = String::new();
        for &(id, s, t, cost, back) in &net.edges {
            let (a, b) = (net.at[&s], net.at[&t]);
            let values = match kind {
                "oneway" => vec![cost],
                "xy" => vec![cost, back, a.0, a.1, b.0, b.1],
                "mincost" => vec![cost, back, (id % 4 + 1) as f64, (id % 3 + 1) as f64],
                _ => vec![cost, back],
            };
            let values: Vec<String> = values.iter().map(f64::to_string).collect();
            _ = write!(rows, "({id} {s} {t} {}) ", values.join(" "));
        }
        format!(
            "{{ SELECT ?id ?source ?target {columns} WHERE {{
               VALUES (?id ?source ?target {columns}) {{ {rows} }} }} }}"
        )
    }

    fn sparql(&self, net: &Net, columns: &[&str]) -> String {
        let mut call = format!("[] tt:function pgr:pgr_{} ", self.function);
        let mut selects = String::new();
        for (key, value) in &self.given {
            let name = match *key {
                "edges" => {
                    selects.push_str(&Self::edges(net, value));
                    continue;
                }
                "turns" => {
                    selects.push_str("{ SELECT ?path ?cost WHERE { VALUES (?path ?cost) {");
                    for (cost, path) in &net.turns {
                        let path: Vec<String> = path.iter().map(Id::to_string).collect();
                        _ = write!(selects, "(\"{}\" {cost}) ", path.join(" "));
                    }
                    selects.push_str("} } }");
                    continue;
                }
                "points" => {
                    selects.push_str(
                        "{ SELECT ?pid ?edge ?fraction WHERE { VALUES (?pid ?edge ?fraction) {",
                    );
                    for (pid, edge, fraction) in &net.points {
                        // pgRouting's results write the point 1 as the vertex -1.
                        _ = write!(selects, "(-{pid} {edge} {fraction}) ");
                    }
                    selects.push_str("} } }");
                    continue;
                }
                "matrix" => {
                    let ids: Vec<String> = net.at.keys().map(Id::to_string).collect();
                    _ = write!(
                        selects,
                        "{{ SELECT ?start_vid ?end_vid ?agg_cost WHERE {{
                           SERVICE <http://w3id.org/tripletrail/pgr> {{
                             [] tt:function pgr:pgr_dijkstraCostMatrix ; pgr:directed false ;
                                pgr:start_vid {}, ?start_vid ; pgr:end_vid ?end_vid ;
                                pgr:agg_cost ?agg_cost . {} }} }} }}",
                        ids.join(", "),
                        Self::edges(net, "plain")
                    );
                    continue;
                }
                "coordinates" => {
                    selects.push_str("{ SELECT ?id ?x ?y WHERE { VALUES (?id ?x ?y) {");
                    for (id, (x, y)) in &net.at {
                        _ = write!(selects, "({id} {x} {y}) ");
                    }
                    selects.push_str("} } }");
                    continue;
                }
                // Not here: a point is reached from both sides, and every point is in a path.
                "driving_side" | "details" => continue,
                "start" => "start_vid",
                "end" => "end_vid",
                other => other,
            };
            _ = write!(call, "; pgr:{name} {} ", value.replace(',', ", "));
        }
        let mut variables = String::new();
        for c in columns {
            _ = write!(variables, "?{c} ");
            _ = write!(call, "; pgr:{} ?{c} ", our_column(self.function, c));
        }
        format!(
            "PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
             PREFIX tt: <http://w3id.org/tripletrail/fn#>
             SELECT {variables} WHERE {{
               SERVICE <http://w3id.org/tripletrail/pgr> {{ {call} . {selects} }} }}"
        )
    }
}

/// The name here of a column of pgRouting 3.6.
fn our_column<'a>(function: &str, column: &'a str) -> &'a str {
    match (function, column) {
        (_, "start_pid") => "start_vid",
        (_, "end_pid") => "end_vid",
        ("lengauerTarjanDominatorTree", "vertex_id") => "vid",
        _ => column,
    }
}

/// A value in the form that both sides share: numbers of nine digits, lists in order.
fn value(function: &str, column: &str, text: &str) -> String {
    let list = [
        "in_edges",
        "out_edges",
        "contracted_vertices",
        "target_array",
    ];
    if list.contains(&column) {
        let mut items: Vec<i64> = text
            .trim_matches(['{', '}'])
            .split(' ')
            .filter_map(|n| n.parse().ok())
            .collect();
        items.sort_unstable();
        return format!("{items:?}");
    }
    match text.parse::<f64>() {
        // The way back along an edge has a negative number there.
        Ok(n) if (function, column) == ("lineGraphFull", "edge") => n.abs().to_string(),
        // The last row of a path has the edge -1 in pgRouting, that of a route by way of other
        // vertices -2, and none here.
        Ok(-1.0 | -2.0) if column == "edge" => String::new(),
        Ok(n) => {
            let rounded: f64 = format!("{n:.8e}").parse().expect(text);
            (rounded + 0.0).to_string()
        }
        Err(_) if text == "NULL" => String::new(),
        Err(_) => text.to_owned(),
    }
}

fn ours(engine: &Engine, net: &Net, call: &Call, columns: &[&str]) -> Result<Vec<Row>, String> {
    let query = call.sparql(net, columns);
    let results = engine.query(&query).map_err(|e| e.to_string())?;
    let QueryResults::Solutions(rows) = results else {
        panic!("not solutions")
    };
    rows.map(|row| {
        let row = row.map_err(|e| e.to_string())?;
        Ok(columns
            .iter()
            .map(|&c| {
                let v = match row.get(c) {
                    Some(Term::Literal(l)) => value(call.function, c, l.value()),
                    Some(other) => other.to_string(),
                    None => value(call.function, c, "NULL"),
                };
                (c.to_owned(), v)
            })
            .collect())
    })
    .collect()
}

fn theirs(function: &str, text: &str, columns: &[&str]) -> Vec<Row> {
    text.split("; ")
        .filter(|r| !r.is_empty())
        .map(|r| {
            let cells = r.split(',');
            assert_eq!(cells.clone().count(), columns.len(), "{r}");
            columns
                .iter()
                .zip(cells)
                .map(|(c, v)| ((*c).to_owned(), value(function, c, v)))
                .collect()
        })
        .filter(|r: &Row| r.values().any(|v| !v.is_empty()))
        .collect()
}

fn without(rows: &[Row], left_out: &[&str]) -> Vec<Row> {
    let mut rows = rows.to_vec();
    for r in &mut rows {
        r.retain(|c, _| !left_out.contains(&c.as_str()));
    }
    rows.sort();
    rows
}

fn number(row: &Row, column: &str) -> f64 {
    row.get(column).and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

/// The paths in the rows: each ends with a row that has no edge.
fn paths(rows: &[Row]) -> Vec<&[Row]> {
    rows.split_inclusive(|r| r["edge"].is_empty()).collect()
}

/// Whether the steps of a path are edges of the network, and the costs add up.
fn is_path(net: &Net, call: &Call, path: &[Row]) -> bool {
    let mut sum = 0.0;
    for (i, row) in path.iter().enumerate() {
        let agg = number(row, "agg_cost");
        if row.contains_key("agg_cost") && (agg - sum).abs() > 1e-6 {
            return false;
        }
        let cost = number(row, "cost");
        sum += cost;
        let Some(next) = path.get(i + 1) else {
            return row["edge"].is_empty();
        };
        let (from, to) = (number(row, "node") as Id, number(next, "node") as Id);
        let edge = number(row, "edge") as Id;
        let known = net.edges.iter().any(|&(id, s, t, there, back)| {
            let back = if call.given.get("edges") == Some(&"oneway") {
                -1.0
            } else {
                back
            };
            let arc = |a: Id, b: Id, c: f64| {
                // A part of an edge, next to a point on it.
                let part = from < 0 || to < 0;
                let ends = (from < 0 || from == a) && (to < 0 || to == b);
                ends && c >= 0.0 && (c == cost || part && cost <= c)
            };
            id == edge
                && (arc(s, t, there)
                    || arc(t, s, back)
                    || !call.directed() && (arc(t, s, there) || arc(s, t, back)))
        });
        if !known {
            return false;
        }
    }
    false
}

/// What two right answers of a function have in common.
fn essence(net: &Net, call: &Call, rows: &[Row]) -> Vec<String> {
    let keep = |rows: &[Row], columns: &[&str]| -> Vec<String> {
        rows.iter()
            .map(|r| {
                let values: Vec<&str> = columns
                    .iter()
                    .filter_map(|c| r.get(*c).map(String::as_str))
                    .collect();
                values.join(",")
            })
            .collect()
    };
    let sum = |column: &str| rows.iter().map(|r| number(r, column)).sum::<f64>();
    // Two of the same colour that meet.
    let improper = |colour: &HashMap<Id, &str>, by_edge: bool| {
        let e = &net.edges;
        if by_edge {
            e.iter().enumerate().any(|(i, a)| {
                e[i + 1..].iter().any(|b| {
                    (a.1 == b.1 || a.1 == b.2 || a.2 == b.1 || a.2 == b.2)
                        && a.0 != b.0
                        && colour.get(&a.0) == colour.get(&b.0)
                })
            })
        } else {
            e.iter()
                .any(|a| a.1 != a.2 && colour.get(&a.1) == colour.get(&a.2))
        }
    };
    let colours = |key: &str, by_edge: bool| {
        let of: HashMap<Id, &str> = rows
            .iter()
            .map(|r| (number(r, key) as Id, r["color_id"].as_str()))
            .collect();
        let used: BTreeSet<&str> = of.values().copied().collect();
        vec![format!(
            "{} coloured with {} colours, wrong: {}",
            of.len(),
            used.len(),
            !of.is_empty() && improper(&of, by_edge)
        )]
    };
    let mut out = match call.function {
        "hawickCircuits" => paths(rows)
            .into_iter()
            .map(|p| {
                let edges: Vec<&str> = p[..p.len() - 1]
                    .iter()
                    .map(|r| r["edge"].as_str())
                    .collect();
                let first = (0..edges.len()).min_by_key(|&i| edges[i]).unwrap_or(0);
                [&edges[first..], &edges[..first]].concat().join(" ")
            })
            .collect(),
        "edgeDisjointPaths" => {
            let mut out = Vec::new();
            let mut used = BTreeSet::new();
            for p in paths(rows) {
                let last = &p[p.len() - 1];
                let pair = format!("{} to {}", last["start_vid"], last["end_vid"]);
                let again = p[..p.len() - 1]
                    .iter()
                    .any(|r| !used.insert((pair.clone(), r["edge"].clone(), r["node"].clone())));
                out.push(format!(
                    "{pair}, a path: {}",
                    is_path(net, call, p) && !again
                ));
            }
            out
        }
        "chinesePostman" => vec![rows.last().map_or(String::new(), |r| r["agg_cost"].clone())],
        "TSP" | "TSPeuclidean" => vec![format!(
            "{} stops, {}",
            rows.len(),
            rows.last().map_or("", |r| &r["agg_cost"])
        )],
        "drivingDistance" | "withPointsDD" | "kruskalDD" | "primDD" => {
            keep(rows, &["start_vid", "node", "agg_cost"])
        }
        "breadthFirstSearch" | "kruskalBFS" | "primBFS" | "kruskalDFS" | "primDFS" => {
            keep(rows, &["start_vid", "node", "depth"])
        }
        "depthFirstSearch" => keep(rows, &["start_vid", "node"]),
        "kruskal" | "prim" => vec![format!("{} edges, {}", rows.len(), sum("cost"))],
        "boykovKolmogorov" | "edmondsKarp" | "pushRelabel" | "maxFlowMinCost" => {
            let starts = call.ids("start");
            let ours = |r: &Row, c: [&str; 2]| {
                let v = c.iter().find_map(|c| r.get(*c)).expect("a vertex");
                starts.contains(&v.parse().expect(v))
            };
            let flow: f64 = rows
                .iter()
                .map(|r| {
                    let out = ours(r, ["start_vid", "source"]) as i32;
                    let back = ours(r, ["end_vid", "target"]) as i32;
                    f64::from(out - back) * number(r, "flow")
                })
                .sum();
            vec![format!("flow {flow}, cost {}", sum("cost"))]
        }
        "maxCardinalityMatch" => {
            let mut met = BTreeSet::new();
            let apart = rows.iter().all(|r| {
                let id = number(r, "edge") as Id;
                let e = net.edges.iter().find(|e| e.0 == id).expect("an edge");
                met.insert(e.1) && met.insert(e.2)
            });
            vec![format!("{} edges, apart: {apart}", rows.len())]
        }
        "sequentialVertexColoring" => colours("vertex_id", false),
        "bipartite" => colours("vertex_id", false),
        "edgeColoring" => colours("edge_id", true),
        "stoerWagner" => vec![rows.last().map_or(String::new(), |r| r["mincut"].clone())],
        "topologicalSort" => {
            let at: HashMap<Id, usize> = rows
                .iter()
                .enumerate()
                .map(|(i, r)| (number(r, "sorted_v") as Id, i))
                .collect();
            let sorted = net.edges.iter().all(|e| at.get(&e.1) <= at.get(&e.2));
            vec![format!("{} sorted: {sorted}", rows.len())]
        }
        "contraction" => {
            // Rows without a source are a vertex.
            let mut rows = without(rows, &["id"]);
            for r in &mut rows {
                if r["type"] == "v" {
                    r.retain(|c, _| c == "type" || c == "contracted_vertices");
                }
            }
            rows.iter().map(|r| format!("{r:?}")).collect()
        }
        "biconnectedComponents" => {
            let mut rows = without(rows, &["seq"]);
            rows.dedup();
            rows.iter().map(|r| format!("{r:?}")).collect()
        }
        // The new vertices are numbered in another order, and a turn has no edge.
        "lineGraphFull" => rows
            .iter()
            .map(|r| format!("{} {}", number(r, "edge").abs(), r["cost"]))
            .collect(),
        "makeConnected" => vec![rows.len().to_string()],
        _ if rows
            .first()
            .is_some_and(|r| r.contains_key("node") && r.contains_key("edge")) =>
        {
            paths(rows)
                .into_iter()
                .map(|p| {
                    let last = &p[p.len() - 1];
                    let known: Vec<String> = last
                        .iter()
                        .filter(|(c, _)| {
                            !["seq", "path_seq", "node", "edge", "cost"].contains(&c.as_str())
                        })
                        .map(|(c, v)| format!("{c} {v}"))
                        .collect();
                    format!(
                        "{} to {}: {}, a path: {}",
                        p[0]["node"],
                        last["node"],
                        known.join(", "),
                        is_path(net, call, p)
                    )
                })
                .collect()
        }
        _ => without(rows, &["seq"])
            .iter()
            .map(|r| format!("{r:?}"))
            .collect(),
    };
    out.sort();
    out
}

fn show(rows: &[Row], columns: &[&str]) -> String {
    let rows: Vec<String> = rows
        .iter()
        .map(|r| {
            let cells: Vec<&str> = columns.iter().map(|c| r[*c].as_str()).collect();
            cells.join(",")
        })
        .collect();
    rows.join("; ")
}

/// The lines of differences.txt, each with a reason above it in brackets.
fn differences() -> Vec<&'static str> {
    let mut reason = None;
    let mut out = Vec::new();
    for line in DIFFERENCES.lines().map(str::trim) {
        if line.starts_with('[') {
            reason = Some(line);
        } else if !line.is_empty() && !line.starts_with('#') {
            assert!(reason.is_some(), "no reason above {line}");
            out.push(line);
        }
    }
    out
}

/// Whether `text` is `pattern`, in which a `*` is any text.
fn matches(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((start, rest)) => text.strip_prefix(start).is_some_and(|text| {
            text.char_indices()
                .map(|(i, _)| i)
                .chain([text.len()])
                .any(|i| matches(rest, &text[i..]))
        }),
    }
}

/// How an answer here compares with pgRouting's.
#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Same,
    OtherOrder,
    /// Not the same, but as right.
    AsRight,
    Different,
}

/// Compares one call; the text is for a person to read.
fn compare(
    engine: &Engine,
    net: &Net,
    call: &Call,
    all: &[&str],
    answer: &str,
) -> (Verdict, String) {
    let ours = ours(engine, net, call, all);
    let text = match &ours {
        Ok(rows) => show(rows, all),
        Err(e) => format!("ERROR {e}"),
    };
    let text = format!("  ours   {text}\n  theirs {answer}");
    let verdict = match ours {
        // Where pgRouting fails, no answer is as good.
        Err(_) if answer.starts_with("ERROR ") => Verdict::Same,
        Ok(rows) if answer.starts_with("ERROR ") && rows.is_empty() => Verdict::Same,
        Ok(ours) if !answer.starts_with("ERROR ") => {
            let theirs = theirs(call.function, answer, all);
            if ours == theirs {
                Verdict::Same
            } else if without(&ours, &["seq"]) == without(&theirs, &["seq"]) {
                Verdict::OtherOrder
            } else if essence(net, call, &ours) == essence(net, call, &theirs) {
                Verdict::AsRight
            } else {
                Verdict::Different
            }
        }
        _ => Verdict::Different,
    };
    (verdict, text)
}

/// The other searches for one path find what `pgr_dijkstra` does here, which is as in pgRouting.
/// This also judges the calls in which pgRouting's own answer is off.
#[test]
fn other_searches_as_dijkstra() {
    let (nets, columns) = read(ANSWERS);
    let engine = Engine::new().unwrap();
    let mut compared = 0;
    for line in ANSWERS.lines().filter(|l| !l.starts_with('#')) {
        let mut parts = line.split('\t');
        let (name, text) = (parts.next().expect(line), parts.next().expect(line));
        let call = Call::new(text);
        let kind = [
            "bdDijkstra",
            "bdAstar",
            "aStar",
            "bellmanFord",
            "edwardMoore",
        ]
        .iter()
        .find_map(|search| call.function.strip_prefix(search));
        let Some(kind) = kind else { continue };
        let function = format!("dijkstra{kind}");
        let mut dijkstra = Call::new(text);
        dijkstra.function = &function;
        dijkstra.given.remove("heuristic");
        let columns = &columns[function.as_str()];
        let [found, expected] = [&call, &dijkstra].map(|c| {
            let rows = ours(&engine, &nets[name], c, columns).expect(text);
            essence(&nets[name], c, &rows)
        });
        assert_eq!(found, expected, "{line}");
        compared += 1;
    }
    assert!(compared > 300, "{compared}");
}

#[test]
fn answers_as_pgrouting() {
    // Other networks, to look for new differences: these are printed, not judged.
    let other = std::env::var("PGROUTING_ANSWERS").ok();
    let other = other.map(|f| std::fs::read_to_string(f).unwrap());
    let text = other.as_deref().unwrap_or(ANSWERS);
    let (nets, columns) = read(text);
    let engine = Engine::new().unwrap();
    let differences = differences();
    let mut used = BTreeSet::new();
    let mut wrong = Vec::new();
    // By function: the calls, and those of each verdict.
    let mut counts: BTreeMap<&str, [usize; 5]> = BTreeMap::new();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let parts: Vec<&str> = line.split('\t').collect();
        let [name, call_text, answer] = parts[..] else {
            panic!("{line}")
        };
        let call = Call::new(call_text);
        let all = &columns[call.function];
        let (verdict, text) = compare(&engine, &nets[name], &call, all, answer);
        let count = counts.entry(call.function).or_default();
        count[0] += 1;
        count[verdict as usize + 1] += 1;
        if verdict != Verdict::Different {
            continue;
        }
        let title = format!("{name} {call_text}");
        let known: Vec<usize> = (0..differences.len())
            .filter(|&i| matches(differences[i], &title))
            .collect();
        if known.is_empty() || other.is_some() {
            wrong.push(format!("{title}\n{text}"));
        }
        used.extend(known);
    }
    println!("{:30} calls  same order right other", "");
    for (f, c) in &counts {
        println!(
            "{f:30} {:5} {:5} {:5} {:5} {:5}",
            c[0], c[1], c[2], c[3], c[4]
        );
    }
    if other.is_some() {
        println!("{}", wrong.join("\n"));
        return;
    }
    assert!(
        wrong.is_empty(),
        "{} calls differ from pgRouting; correct them, or give the reason in \
         tests/pgrouting/differences.txt:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    let stale: Vec<&str> = (0..differences.len())
        .filter(|i| !used.contains(i))
        .map(|i| differences[i])
        .collect();
    assert!(
        stale.is_empty(),
        "no longer different, take them out of differences.txt: {stale:#?}"
    );

    // Every function is compared, or it says why not.
    let not_compared: BTreeMap<&str, &str> = NOT_COMPARED
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| l.split_once('\t').expect(l))
        .collect();
    let of = |here: bool, there: bool| -> Vec<&str> {
        PGROUTING_FUNCTIONS
            .iter()
            .copied()
            .filter(|f| counts.contains_key(f) == here && not_compared.contains_key(f) == there)
            .collect()
    };
    let (missing, both) = (of(false, false), of(true, true));
    assert!(
        missing.is_empty(),
        "add these to tests/pgrouting/compare.py or, with the reason, to not_compared.txt: {missing:?}"
    );
    assert!(
        both.is_empty(),
        "compared, but in not_compared.txt: {both:?}"
    );
}

/// With `equicost`, every vertex is a row of its nearest start: the least cost of the rows that
/// the same call gives without it, and the first such start in the order of the call.
#[test]
fn equicost_keeps_the_nearest_start() {
    let (nets, columns) = read(ANSWERS);
    let engine = Engine::new().unwrap();
    let mut compared = 0;
    for line in ANSWERS.lines().filter(|l| l.contains("equicost=true")) {
        let mut parts = line.split('\t');
        let (net, text) = (&nets[parts.next().expect(line)], parts.next().expect(line));
        let call = Call::new(text);
        let mut every = Call::new(text);
        every.given.remove("equicost");
        let columns = &columns[call.function];
        let [found, rows] = [&call, &every].map(|c| ours(&engine, net, c, columns).expect(text));
        let starts = call.ids("start");
        let of = |r: &Row| {
            let start = number(r, "start_vid") as Id;
            let place = starts.iter().position(|s| *s == start).expect(line);
            // A start is its own, also where another one reaches it at no cost.
            let own = r["start_vid"] == r["node"];
            (number(r, "agg_cost"), !own, place)
        };
        let mut nearest: BTreeMap<&str, (f64, bool, usize)> = BTreeMap::new();
        for r in &rows {
            let near = nearest.entry(&r["node"]).or_insert_with(|| of(r));
            if of(r) < *near {
                *near = of(r);
            }
        }
        let given: BTreeMap<&str, _> = found.iter().map(|r| (r["node"].as_str(), of(r))).collect();
        assert_eq!(given, nearest, "{line}");
        assert_eq!(given.len(), found.len(), "{line}");
        compared += found.len();
    }
    assert!(compared > 200, "{compared}");
}
