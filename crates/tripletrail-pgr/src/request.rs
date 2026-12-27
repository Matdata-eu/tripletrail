use crate::service::PgrError;
use crate::{PGR, TT, local_name};
use oxigraph::model::{Literal, NamedNode, Term};
use oxigraph::sparql::Variable;
use spargebra::algebra::GraphPattern;
use spargebra::term::{NamedNodePattern, TermPattern};
use std::collections::HashMap;
use tripletrail_shacl::compat::Unknown;

/// The pgRouting functions implemented so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgrFunction {
    Dijkstra,
    DijkstraCost,
    BdDijkstra,
    AStar,
    DrivingDistance,
    Ksp,
    Trsp,
    TurnRestrictedPath,
    DijkstraVia,
    ConnectedComponents,
    StrongComponents,
    ArticulationPoints,
    Bridges,
    DijkstraNear,
    DijkstraNearCost,
    BdDijkstraCost,
    AStarCost,
    BdAStar,
    BdAStarCost,
    Kruskal,
    Prim,
    FloydWarshall,
    Johnson,
    BellmanFord,
    EdwardMoore,
    DagShortestPath,
    BreadthFirstSearch,
    BinaryBreadthFirstSearch,
    DepthFirstSearch,
    TrspVia,
    KruskalBfs,
    KruskalDfs,
    KruskalDd,
    PrimBfs,
    PrimDfs,
    PrimDd,
    MaxFlow,
    BoykovKolmogorov,
    EdmondsKarp,
    PushRelabel,
    EdgeDisjointPaths,
    MaxCardinalityMatch,
    MaxFlowMinCost,
    MaxFlowMinCostCost,
    StoerWagner,
    Tsp,
    TspEuclidean,
    LineGraph,
    LineGraphFull,
    Contraction,
    BiconnectedComponents,
    Degree,
    ExtractVertices,
    TopologicalSort,
    TransitiveClosure,
    MakeConnected,
    IsPlanar,
    LengauerTarjanDominatorTree,
    HawickCircuits,
    SequentialVertexColoring,
    Bipartite,
    EdgeColoring,
    Bandwidth,
    KingOrdering,
    SloanOrdering,
    ChinesePostman,
    ChinesePostmanCost,
    Version,
    FullVersion,
    /// `tt:isochrone`: the hull of what a driving distance reaches.
    Isochrone,
    /// `tt:routeAt`: time-dependent shortest paths.
    RouteAt,
    /// `tt:routeHierarchical`: a coarse route refined on a fine network.
    RouteHierarchical,
    /// `tt:refine`: a given coarse route refined on a fine network.
    Refine,
    /// `tt:checkTopology`.
    CheckTopology,
    /// `pgr:analyzeGraph` (pgr_analyzeGraph).
    AnalyzeGraph,
    /// `tt:buildTopology` (pgr_createTopology).
    BuildTopology,
    NodeNetwork,
    SeparateCrossing,
    SeparateTouching,
    FindCloseEdges,
    /// pgr_pickDeliver: orders, vehicles and a cost matrix.
    PickDeliver,
    /// pgr_pickDeliverEuclidean: orders and vehicles with coordinates.
    PickDeliverEuclidean,
    /// pgr_vrpOneDepot: deliveries from one depot.
    VrpOneDepot,
    /// `tt:compatibilityShapes`: the SHACL shapes compatibility rules compile to for a
    /// vehicle, as triples.
    CompatibilityShapes,
    /// `tt:networkInfo`: the state of a (named) network in the cache.
    NetworkInfo,
    /// `tt:paretoRoutes`: the Pareto-optimal paths under several cost columns.
    ParetoRoutes,
    /// [`ALTERNATIVE_ROUTES`]: up to K routes that differ from each other (#946).
    AlternativeRoutes,
    /// `tt:shaclRules`: the triples the SHACL-AF rules of a shapes graph infer.
    ShaclRules,
    /// `tt:compatibilityReport`: which edge fails which rule of the filter, and why (#952).
    CompatibilityReport,
    /// [`ROUTE_BLOCKERS`]: the fewest left-out edges to allow for a route to exist (#945).
    RouteBlockers,
    /// [`ROUTE_STAGED`]: one route over several vehicles, with places to change (#947).
    RouteStaged,
}

/// The local name of the function that finds alternative routes, in `tt:` only: TripleTrail's
/// own names go there, not among pgRouting's (decision record 0021).
const ALTERNATIVE_ROUTES: &str = "alternativeRoutes";
/// The function that says which edges block a route, in `tt:` only too.
const ROUTE_BLOCKERS: &str = "routeBlockers";
/// The function that finds one route over several vehicles, in `tt:` only as well.
pub(crate) const ROUTE_STAGED: &str = "routeStaged";
/// The functions in `tt:` only.
const TT_FUNCTIONS: [(&str, PgrFunction); 3] = [
    (ALTERNATIVE_ROUTES, PgrFunction::AlternativeRoutes),
    (ROUTE_BLOCKERS, PgrFunction::RouteBlockers),
    (ROUTE_STAGED, PgrFunction::RouteStaged),
];

impl PgrFunction {
    /// Functions on edge geometries, which read the edge sub-select's rows as they are
    /// rather than a network.
    pub fn is_topology(self) -> bool {
        matches!(
            self,
            Self::CheckTopology
                | Self::AnalyzeGraph
                | Self::BuildTopology
                | Self::NodeNetwork
                | Self::SeparateCrossing
                | Self::SeparateTouching
                | Self::FindCloseEdges
        )
    }

    /// The vehicle routing functions, which read orders and vehicles.
    pub fn is_vrp(self) -> bool {
        matches!(
            self,
            Self::PickDeliver | Self::PickDeliverEuclidean | Self::VrpOneDepot
        )
    }

    /// Functions over the whole graph, without start or end vertices.
    pub fn is_graph_analysis(self) -> bool {
        self.is_topology()
            || self.is_vrp()
            || matches!(
                self,
                Self::ConnectedComponents
                    | Self::StrongComponents
                    | Self::ArticulationPoints
                    | Self::Bridges
                    | Self::Kruskal
                    | Self::Prim
                    | Self::FloydWarshall
                    | Self::Johnson
                    | Self::MaxCardinalityMatch
                    | Self::StoerWagner
                    | Self::Tsp
                    | Self::TspEuclidean
                    | Self::LineGraph
                    | Self::LineGraphFull
                    | Self::Contraction
                    | Self::BiconnectedComponents
                    | Self::Degree
                    | Self::ExtractVertices
                    | Self::TopologicalSort
                    | Self::TransitiveClosure
                    | Self::MakeConnected
                    | Self::IsPlanar
                    | Self::HawickCircuits
                    | Self::SequentialVertexColoring
                    | Self::Bipartite
                    | Self::EdgeColoring
                    | Self::Bandwidth
                    | Self::KingOrdering
                    | Self::SloanOrdering
                    | Self::ChinesePostman
                    | Self::ChinesePostmanCost
                    | Self::Version
                    | Self::FullVersion
                    | Self::CompatibilityShapes
                    | Self::NetworkInfo
                    | Self::ShaclRules
                    | Self::CompatibilityReport
            )
    }

    /// Functions returning one `start_vid, end_vid, agg_cost` row per pair.
    pub fn is_cost(self) -> bool {
        matches!(
            self,
            Self::DijkstraCost
                | Self::DijkstraNearCost
                | Self::BdDijkstraCost
                | Self::AStarCost
                | Self::BdAStarCost
                | Self::FloydWarshall
                | Self::Johnson
        )
    }

    /// Functions taking start vertices (roots) but no end vertices.
    fn is_one_sided(self) -> bool {
        matches!(
            self,
            Self::DrivingDistance
                | Self::BreadthFirstSearch
                | Self::DepthFirstSearch
                | Self::KruskalBfs
                | Self::KruskalDfs
                | Self::KruskalDd
                | Self::PrimBfs
                | Self::PrimDfs
                | Self::PrimDd
                | Self::LengauerTarjanDominatorTree
                | Self::Isochrone
        )
    }

    /// The route functions that can add to the cost of an edge what its rules say (#944), and
    /// give it as `tt:penalty` and `tt:result`.
    pub fn takes_penalties(self) -> bool {
        matches!(
            self,
            Self::Dijkstra
                | Self::DijkstraVia
                | Self::Ksp
                | Self::AlternativeRoutes
                | Self::RouteStaged
        )
    }

    /// Functions that take `pgr:via` vertices instead of start and end vertices.
    pub fn is_via(self) -> bool {
        matches!(self, Self::DijkstraVia | Self::TrspVia)
    }

    /// Functions that read no edge set.
    pub fn without_edges(self) -> bool {
        self.is_vrp()
            || matches!(
                self,
                Self::Tsp
                    | Self::TspEuclidean
                    | Self::Version
                    | Self::FullVersion
                    | Self::CompatibilityShapes
                    | Self::ShaclRules
            )
    }

    /// Flow functions, which read `?capacity` (and `?reverse_capacity`) from the edge set.
    pub fn is_flow(self) -> bool {
        matches!(
            self,
            Self::MaxFlow
                | Self::BoykovKolmogorov
                | Self::EdmondsKarp
                | Self::PushRelabel
                | Self::MaxFlowMinCost
                | Self::MaxFlowMinCostCost
        )
    }

    /// Path and distance functions, which a points sub-select can add vertices to.
    fn accepts_points(self) -> bool {
        matches!(self, Self::DrivingDistance | Self::Isochrone)
            || !(self.is_graph_analysis()
                || self.is_one_sided()
                || self.is_flow()
                || matches!(
                    self,
                    Self::EdgeDisjointPaths
                        | Self::RouteAt
                        | Self::RouteHierarchical
                        | Self::Refine
                        | Self::ParetoRoutes
                ))
    }

    /// Functions that read the costs of the edge set (the others only need its arcs, so their
    /// edge sub-select may leave `?cost` out).
    pub fn needs_cost(self) -> bool {
        !self.without_edges()
            && !self.is_topology()
            && !matches!(
                self,
                Self::MaxFlow
                    | Self::BoykovKolmogorov
                    | Self::EdmondsKarp
                    | Self::PushRelabel
                    | Self::ConnectedComponents
                    | Self::StrongComponents
                    | Self::ArticulationPoints
                    | Self::Bridges
                    | Self::MaxCardinalityMatch
                    | Self::BiconnectedComponents
                    | Self::Degree
                    | Self::ExtractVertices
                    | Self::TopologicalSort
                    | Self::TransitiveClosure
                    | Self::MakeConnected
                    | Self::IsPlanar
                    | Self::LengauerTarjanDominatorTree
                    | Self::SequentialVertexColoring
                    | Self::Bipartite
                    | Self::EdgeColoring
                    | Self::Bandwidth
                    | Self::KingOrdering
                    | Self::SloanOrdering
                    | Self::NetworkInfo
                    | Self::ParetoRoutes
            )
    }
}

impl PgrFunction {
    /// The function an IRI names, and whether it is a `withPoints` form (which runs the same
    /// search on the network with the points of `points_sql` added).
    fn from_iri(iri: &str) -> Option<(Self, bool)> {
        let local = local_name(iri)?;
        if let Some((_, f)) = TT_FUNCTIONS.iter().find(|(name, _)| *name == local) {
            return iri.starts_with(TT).then_some((*f, false));
        }
        let local = local.strip_prefix("pgr_").unwrap_or(local);
        let with_points = match local {
            "withPoints" => Some(Self::Dijkstra),
            "withPointsCost" | "withPointsCostMatrix" => Some(Self::DijkstraCost),
            "withPointsKSP" | "withPointsKsp" => Some(Self::Ksp),
            "withPointsDD" => Some(Self::DrivingDistance),
            "withPointsVia" => Some(Self::DijkstraVia),
            "trsp_withPoints" => Some(Self::Trsp),
            "trspVia_withPoints" => Some(Self::TrspVia),
            _ => None,
        };
        if let Some(f) = with_points {
            return Some((f, true));
        }
        Self::from_local(local).map(|f| (f, false))
    }

    /// A name added here also goes in [`PGROUTING_FUNCTIONS`] or [`OWN_FUNCTIONS`], for the
    /// "did you mean" of a misspelt function (#1440).
    fn from_local(local: &str) -> Option<Self> {
        Some(match local {
            "dijkstra" => Self::Dijkstra,
            "dijkstraCost" | "dijkstraCostMatrix" => Self::DijkstraCost,
            "bdDijkstra" => Self::BdDijkstra,
            "aStar" => Self::AStar,
            "drivingDistance" => Self::DrivingDistance,
            "KSP" | "ksp" => Self::Ksp,
            "trsp" => Self::Trsp,
            "turnRestrictedPath" => Self::TurnRestrictedPath,
            "dijkstraVia" => Self::DijkstraVia,
            "connectedComponents" => Self::ConnectedComponents,
            "strongComponents" => Self::StrongComponents,
            "articulationPoints" => Self::ArticulationPoints,
            "bridges" => Self::Bridges,
            "dijkstraNear" => Self::DijkstraNear,
            "dijkstraNearCost" => Self::DijkstraNearCost,
            "bdDijkstraCost" | "bdDijkstraCostMatrix" => Self::BdDijkstraCost,
            "aStarCost" | "aStarCostMatrix" => Self::AStarCost,
            "bdAstar" | "bdAStar" => Self::BdAStar,
            "bdAstarCost" | "bdAStarCost" | "bdAstarCostMatrix" => Self::BdAStarCost,
            "kruskal" => Self::Kruskal,
            "prim" => Self::Prim,
            "floydWarshall" => Self::FloydWarshall,
            "johnson" => Self::Johnson,
            "bellmanFord" => Self::BellmanFord,
            "edwardMoore" => Self::EdwardMoore,
            "dagShortestPath" => Self::DagShortestPath,
            "breadthFirstSearch" => Self::BreadthFirstSearch,
            "binaryBreadthFirstSearch" => Self::BinaryBreadthFirstSearch,
            "depthFirstSearch" => Self::DepthFirstSearch,
            "trspVia" => Self::TrspVia,
            "kruskalBFS" => Self::KruskalBfs,
            "kruskalDFS" => Self::KruskalDfs,
            "kruskalDD" => Self::KruskalDd,
            "primBFS" => Self::PrimBfs,
            "primDFS" => Self::PrimDfs,
            "primDD" => Self::PrimDd,
            "maxFlow" => Self::MaxFlow,
            "boykovKolmogorov" => Self::BoykovKolmogorov,
            "edmondsKarp" => Self::EdmondsKarp,
            "pushRelabel" => Self::PushRelabel,
            "edgeDisjointPaths" => Self::EdgeDisjointPaths,
            "maxCardinalityMatch" => Self::MaxCardinalityMatch,
            "maxFlowMinCost" => Self::MaxFlowMinCost,
            "maxFlowMinCost_Cost" => Self::MaxFlowMinCostCost,
            "stoerWagner" => Self::StoerWagner,
            "TSP" | "tsp" => Self::Tsp,
            "TSPeuclidean" | "tspEuclidean" => Self::TspEuclidean,
            "lineGraph" => Self::LineGraph,
            "lineGraphFull" => Self::LineGraphFull,
            "contraction" => Self::Contraction,
            "biconnectedComponents" => Self::BiconnectedComponents,
            "degree" => Self::Degree,
            "extractVertices" => Self::ExtractVertices,
            "topologicalSort" => Self::TopologicalSort,
            "transitiveClosure" => Self::TransitiveClosure,
            "makeConnected" => Self::MakeConnected,
            "isPlanar" => Self::IsPlanar,
            "lengauerTarjanDominatorTree" => Self::LengauerTarjanDominatorTree,
            "hawickCircuits" => Self::HawickCircuits,
            "sequentialVertexColoring" => Self::SequentialVertexColoring,
            "bipartite" => Self::Bipartite,
            "edgeColoring" => Self::EdgeColoring,
            "bandwidth" => Self::Bandwidth,
            "kingOrdering" => Self::KingOrdering,
            "sloanOrdering" => Self::SloanOrdering,
            "chinesePostman" => Self::ChinesePostman,
            "chinesePostmanCost" => Self::ChinesePostmanCost,
            "version" => Self::Version,
            "full_version" => Self::FullVersion,
            // Our own, written in the tt: namespace (`rail:` and `pgr:` are aliases, #1934).
            "route" => Self::Dijkstra,
            "reachable" => Self::DrivingDistance,
            "isochrone" => Self::Isochrone,
            "routeAt" => Self::RouteAt,
            "routeHierarchical" => Self::RouteHierarchical,
            "refine" => Self::Refine,
            "checkTopology" => Self::CheckTopology,
            "analyzeGraph" => Self::AnalyzeGraph,
            "buildTopology" | "createTopology" => Self::BuildTopology,
            "nodeNetwork" => Self::NodeNetwork,
            "separateCrossing" => Self::SeparateCrossing,
            "separateTouching" => Self::SeparateTouching,
            "findCloseEdges" => Self::FindCloseEdges,
            "pickDeliver" => Self::PickDeliver,
            "pickDeliverEuclidean" => Self::PickDeliverEuclidean,
            "vrpOneDepot" => Self::VrpOneDepot,
            "compatibilityShapes" => Self::CompatibilityShapes,
            "networkInfo" => Self::NetworkInfo,
            "paretoRoutes" => Self::ParetoRoutes,
            "shaclRules" => Self::ShaclRules,
            "compatibilityReport" => Self::CompatibilityReport,
            _ => return None,
        })
    }
}

/// Whether a SERVICE pattern of the pgr service takes the query's `LIMIT` (#952): a
/// `tt:compatibilityReport`, whose rows are found edge by edge and may stop early.
pub fn takes_limit(pattern: &GraphPattern) -> bool {
    Request::parse(pattern).is_ok_and(|r| r.function == PgrFunction::CompatibilityReport)
}

/// Where the edge set comes from.
#[derive(Debug, Clone)]
pub enum EdgeSource {
    /// A sub-select evaluated at query time (pgRouting's `edges_sql`).
    Query(GraphPattern),
    /// A named network described in the store.
    Network(NamedNode),
}

/// The criterion of `tt:paretoRoutes` that is what the rules add to a route (#944).
pub(crate) const PENALTY: &str = "penalty";

/// A rule to check, of a `?rule ?fail ?unknown` sub-select.
#[derive(Debug, Clone, PartialEq)]
pub struct ChosenRule {
    pub rule: Term,
    /// What an edge that fails the rule costs more, as a multiple of its cost; `None`: it is
    /// left out.
    pub fail: Option<f64>,
    /// The same for an edge the rule cannot tell about; `None`: as `tt:unknown` says.
    pub unknown: Option<f64>,
}

/// A parsed `SERVICE <pgr>` block.
#[derive(Debug, Clone)]
pub struct Request {
    pub function: PgrFunction,
    /// At most this many rows are asked for: the query's `LIMIT` (and `OFFSET`) passed into
    /// the SERVICE, for `tt:compatibilityReport` (#952).
    pub limit: Option<usize>,
    /// The edge set; `None` only for functions that read none (pgr_TSP, pgr_version, ...).
    pub edges: Option<EdgeSource>,
    pub restrictions: Option<GraphPattern>,
    /// pgRouting's `points_sql`: `?pid ?edge ?fraction` rows placing extra vertices on edges.
    pub points: Option<GraphPattern>,
    /// pgr_TSP's and pgr_pickDeliver's `matrix_cell_sql`: `?start_vid ?end_vid ?agg_cost`
    /// rows (pgr_vrpOneDepot's `?src_id ?dest_id ?traveltime` too).
    pub matrix: Option<GraphPattern>,
    /// The orders of the vehicle routing functions: rows projecting `?demand` (or
    /// `?order_unit` for pgr_vrpOneDepot).
    pub orders: Option<GraphPattern>,
    /// The vehicles of the vehicle routing functions: rows projecting `?capacity`.
    pub vehicles: Option<GraphPattern>,
    /// `depot_id` of pgr_vrpOneDepot.
    pub depot: Option<Term>,
    /// `initial_sol` of the vehicle routing functions (accepted, see docs/routing.md).
    pub initial_sol: i64,
    /// pgr_TSPeuclidean's `coordinates_sql`: `?id ?x ?y` rows.
    pub coordinates: Option<GraphPattern>,
    pub start_vids: Vec<Term>,
    pub end_vids: Vec<Term>,
    /// `via_vertices` of pgr_dijkstraVia and pgr_trspVia, in the order written.
    pub vias: Vec<Term>,
    /// The paths of the searches before this one, when pgr_KSP runs once per start: its
    /// `path_id` numbers on.
    pub paths_before: i64,
    /// `strict` of the via functions: no result at all if one leg has no path.
    pub strict: bool,
    /// `U_turn_on_edge` of the via functions: a leg may leave along the edge the last one
    /// arrived by.
    pub u_turn_on_edge: bool,
    pub directed: bool,
    pub heuristic: i64,
    pub factor: f64,
    pub distance: Option<f64>,
    /// `max_depth` of the traversals.
    pub max_depth: u64,
    /// `K` of pgr_KSP and of the alternative routes.
    pub k: usize,
    /// `tt:max_shared` of the alternative routes: the largest share of a route's cost on
    /// edges of any one cheaper route.
    pub max_shared: f64,
    /// `tt:max_stretch` of the alternative routes: the most a route may cost, as a multiple of
    /// the best one's cost.
    pub max_stretch: f64,
    /// `tt:group_by` of the alternative routes: the `?c_*` column whose value says which edges
    /// count as the same.
    pub group_by: Option<String>,
    /// `heap_paths` of pgr_KSP.
    pub heap_paths: bool,
    /// `equicost` of pgr_drivingDistance: a vertex is a result of its nearest start only.
    pub equicost: bool,
    /// `stop_on_first` of pgr_turnRestrictedPath.
    pub stop_on_first: bool,
    /// `tt:engine "ch"` (or `"cch"`): answer shortest-path searches from a customizable
    /// contraction hierarchy.
    pub contracted: bool,
    /// `cap` of pgr_dijkstraNear: how many of the nearest paths to return.
    pub cap: usize,
    /// `global` of pgr_dijkstraNear: `cap` counts over all starts together (the default), or
    /// for each start.
    pub global: bool,
    /// `methods` of pgr_contraction (1 dead end, 2 linear), in the order written.
    pub methods: Vec<i64>,
    /// `cycles` of pgr_contraction, `max_cycles` of the vehicle routing functions.
    pub cycles: usize,
    /// `forbidden` vertices of pgr_contraction.
    pub forbidden: Vec<Term>,
    /// `start_id` and `end_id` of pgr_TSP.
    pub start_id: Option<Term>,
    pub end_id: Option<Term>,
    /// `tt:constraint`: a boolean expression over the edge set's `?c_*` columns; edges it
    /// rejects are left out of the search.
    pub constraint: Option<String>,
    /// `tt:shapes`: a named graph of SHACL shapes; edges whose focus node does not conform
    /// are left out of the search.
    pub shapes: Option<NamedNode>,
    /// `tt:shape`: shapes every focus node is checked against, whatever their targets (in
    /// `tt:shapes`); for `tt:compatibilityShapes`, the IRI of the shape it makes.
    pub shape_nodes: Vec<NamedNode>,
    /// `tt:focus`: the `?c_*` column holding each edge's focus node (default: `?id`).
    pub focus: Option<String>,
    /// `tt:vehicle` and `tt:rules`: a vehicle and a named graph of compatibility rules,
    /// compiled into shapes like those of `tt:shapes`.
    pub vehicle: Option<Term>,
    /// The sub-select or `VALUES` block giving vehicles' values in the query (#942):
    /// `?v_property ?v_value`, and `?vehicle` when they are of several.
    pub vehicle_values: Option<GraphPattern>,
    /// The vehicle's values read from it (see [`Request::give`]).
    pub given: Vec<(NamedNode, Term)>,
    pub rules: Option<NamedNode>,
    /// The sub-select or `VALUES` block that gives the rules to check, as `?rule` (#1951).
    pub rule_choice: Option<GraphPattern>,
    /// The rules read from it (see [`Request::choose`]), sorted; `None`: all of the graph.
    pub chosen: Option<Vec<ChosenRule>>,
    /// The sub-select or `VALUES` block that gives the places to change vehicles (#947):
    /// `?h_node ?h_cost`, and `?h_from ?h_to` where not every vehicle may.
    pub handovers: Option<GraphPattern>,
    /// `tt:max_handovers` of tt:routeStaged: how often a route may change.
    pub max_handovers: u32,
    /// `tt:unknown`: whether an edge a rule cannot tell about (`compat:whenMissing
    /// compat:Unknown`) passes, as by default, or fails (#941).
    pub unknown: Unknown,
    /// `tt:data_graph`: the graph shapes validate against (default: the default graph).
    pub data_graph: Option<NamedNode>,
    /// `tt:departure` of tt:routeAt (a number or an `xsd:dateTime`).
    pub departure: Option<Term>,
    /// `tt:wait` of tt:routeAt: whether a train may wait at a vertex for an edge to open.
    pub wait: bool,
    /// `pgr:tolerance` of the topology functions.
    pub tolerance: Option<f64>,
    /// `tt:concavity` of tt:isochrone.
    pub concavity: f64,
    /// `pgr:point` geometries of pgr_findCloseEdges.
    pub point_geoms: Vec<Term>,
    /// pgr_findCloseEdges' points as a sub-select: `?pid ?geom` rows.
    pub point_rows: Option<GraphPattern>,
    /// tt:routeAt's periods: `?edge ?t_from ?t_to [?t_cost] [?t_reverse_cost]` rows.
    pub periods: Option<GraphPattern>,
    /// The fine network of tt:routeHierarchical: `tt:fine_network <iri>`, or a sub-select
    /// projecting `?fine_id ?fine_source ?fine_target ?fine_cost ...`.
    pub fine: Option<EdgeSource>,
    /// `?coarse_edge ?fine_edge` rows: which fine edges make up each coarse edge.
    pub mapping: Option<GraphPattern>,
    /// tt:refine's coarse route: `?coarse_edge` rows.
    pub coarse_route: Option<GraphPattern>,
    /// Start and end vertices in the fine network of tt:routeHierarchical (by default
    /// `start_vids` and `end_vids`); several are alternatives.
    pub fine_start_vids: Vec<Term>,
    pub fine_end_vids: Vec<Term>,
    /// `tt:criteria` of tt:paretoRoutes: the cost columns (`cost`, `penalty` or
    /// `c_*`), in order.
    pub criteria: Vec<String>,
    /// `tt:max_paths` of tt:paretoRoutes: at most this many paths, and labels per vertex.
    pub max_paths: usize,
    /// Result column name (pgRouting's) -> SPARQL variable.
    pub outputs: Vec<(String, Variable)>,
}

impl Request {
    pub fn parse(pattern: &GraphPattern) -> Result<Self, PgrError> {
        let mut triples = Vec::new();
        let mut subselects = Vec::new();
        collect(pattern, &mut triples, &mut subselects)?;

        let mut function = None;
        let mut with_points = false;
        // A `*CostMatrix` form, which takes one vertex set (#817).
        let mut one_set = false;
        let mut network = None;
        let mut start_vids = Vec::new();
        let mut end_vids = Vec::new();
        let mut vias = Vec::new();
        let mut strict = false;
        let mut u_turn_on_edge = true;
        let mut directed = true;
        let mut heuristic = 5;
        let mut factor = 1.0;
        let mut distance = None;
        let mut max_depth = None;
        let mut k = None;
        let mut max_shared = None;
        let mut max_stretch = None;
        let mut max_handovers = None;
        let mut group_by = None;
        let mut heap_paths = false;
        let mut equicost = false;
        let mut stop_on_first = true;
        let mut cap = 1.0;
        let mut global = true;
        let mut contracted = false;
        let mut methods = Vec::new();
        let mut cycles = None;
        let mut initial_sol = 4.0;
        let mut depot = None;
        let mut forbidden = Vec::new();
        let mut start_id = None;
        let mut end_id = None;
        let mut constraint = None;
        let mut shapes = None;
        let mut shape_nodes = Vec::new();
        let mut focus = None;
        let mut vehicle = None;
        let mut rules = None;
        let mut data_graph = None;
        let mut unknown = None;
        let mut departure = None;
        let mut wait = true;
        let mut tolerance = None;
        let mut concavity = 2.0;
        let mut point_geoms = Vec::new();
        let mut fine_network = None;
        let mut fine_start_vids = Vec::new();
        let mut fine_end_vids = Vec::new();
        let mut criteria: Vec<String> = Vec::new();
        let mut max_paths = 100.0;
        let mut outputs = Vec::new();
        let mut single = HashMap::new();
        for (predicate, object) in triples {
            let name = parameter_name(&predicate)?.to_owned();
            // Parameters whose value is a vertex, given as an IRI or a literal.
            let vertex: Option<Term> = match &object {
                TermPattern::NamedNode(n) => Some(n.clone().into()),
                TermPattern::Literal(l) => Some(l.clone().into()),
                _ => None,
            };
            if let Some(v) = vertex.clone() {
                given_once(&mut single, &name, &v)?;
                match name.as_str() {
                    "start_vid" | "root_vid" | "root_vertex" => {
                        start_vids.push(v);
                        continue;
                    }
                    "end_vid" => {
                        end_vids.push(v);
                        continue;
                    }
                    "via" => {
                        vias.push(v);
                        continue;
                    }
                    "forbidden" | "forbidden_vertices" => {
                        forbidden.push(v);
                        continue;
                    }
                    "start_id" => {
                        start_id = Some(v);
                        continue;
                    }
                    "end_id" => {
                        end_id = Some(v);
                        continue;
                    }
                    "depot_id" | "depot" => {
                        depot = Some(v);
                        continue;
                    }
                    "fine_start_vid" => {
                        fine_start_vids.push(v);
                        continue;
                    }
                    "fine_end_vid" => {
                        fine_end_vids.push(v);
                        continue;
                    }
                    "point" => {
                        point_geoms.push(v);
                        continue;
                    }
                    "departure" | "departure_time" => {
                        departure = Some(v);
                        continue;
                    }
                    "vehicle" => {
                        vehicle = Some(v);
                        continue;
                    }
                    "constraint" => {
                        let Term::Literal(l) = v else {
                            return Err(PgrError::Request(
                                "tt:constraint is a string holding an expression".into(),
                            ));
                        };
                        constraint = Some(l.value().to_owned());
                        continue;
                    }
                    _ => {}
                }
            }
            match object {
                TermPattern::Variable(v) => outputs.push((name, v)),
                TermPattern::NamedNode(n) => match name.as_str() {
                    "function" => {
                        let (f, points) = PgrFunction::from_iri(n.as_str())
                            .ok_or_else(|| PgrError::Request(unknown_function(n.as_str())))?;
                        function = Some(f);
                        with_points = points;
                        one_set = n.as_str().ends_with("CostMatrix");
                    }
                    "network" => network = Some(n),
                    "shapes" => shapes = Some(n),
                    "shape" => shape_nodes.push(n),
                    "rules" => rules = Some(n),
                    "data_graph" => data_graph = Some(n),
                    "fine_network" => fine_network = Some(n),
                    _ => return Err(unknown_or(&predicate, &name, "unexpected IRI for")),
                },
                TermPattern::Literal(l) => {
                    let value = l.value();
                    let number = || {
                        value.parse::<f64>().map_err(|_| {
                            PgrError::Request(format!("{} must be numeric", written(&name)))
                        })
                    };
                    // Of the parameters that count something: 2.9 paths is a mistake, not 2.
                    let whole = || match number()? {
                        n if n.fract() == 0.0 || n.is_infinite() => Ok(n),
                        _ => Err(PgrError::Request(format!(
                            "{} takes a whole number, not {value}",
                            written(&name)
                        ))),
                    };
                    let not_negative = || match number()? {
                        n if n >= 0.0 => Ok(n),
                        _ => Err(PgrError::Request(format!(
                            "{} must be at least 0, not {value}",
                            written(&name)
                        ))),
                    };
                    let flag = || boolean(value).ok_or_else(|| not_boolean(&name, value));
                    match name.as_str() {
                        "unknown" => {
                            unknown = Some(match value {
                                "pass" => Unknown::Pass,
                                "fail" => Unknown::Fail,
                                _ => {
                                    return Err(PgrError::Request(
                                        "tt:unknown is \"pass\" or \"fail\"".into(),
                                    ));
                                }
                            });
                        }
                        "strict" => strict = flag()?,
                        "U_turn_on_edge" | "u_turn_on_edge" => u_turn_on_edge = flag()?,
                        "directed" => directed = flag()?,
                        "heuristic" => heuristic = whole()? as i64,
                        "factor" => factor = number()?,
                        "distance" | "max_cost" => distance = Some(not_negative()?),
                        "wait" => wait = flag()?,
                        "tolerance" => tolerance = Some(not_negative()?),
                        "concavity" => concavity = number()?,
                        "max_depth" => max_depth = Some(whole()?),
                        "K" | "k" => k = Some(whole()?),
                        "max_shared" => max_shared = Some(number()?),
                        "max_stretch" => max_stretch = Some(number()?),
                        "max_handovers" => {
                            not_negative()?;
                            max_handovers = Some(whole()?);
                        }
                        "group_by" => group_by = Some(value.trim_start_matches('?').to_owned()),
                        "heap_paths" => heap_paths = flag()?,
                        "equicost" => equicost = flag()?,
                        "stop_on_first" => stop_on_first = flag()?,
                        "focus" => focus = Some(value.trim_start_matches('?').to_owned()),
                        "cap" => cap = whole()?,
                        "global" => global = flag()?,
                        "max_paths" => max_paths = whole()?,
                        "criteria" | "criterion" => criteria.extend(
                            value
                                .split(|c: char| c.is_whitespace() || c == ',')
                                .filter(|c| !c.is_empty())
                                .map(|c| c.trim_start_matches('?').to_owned()),
                        ),
                        "methods" | "contraction_order" => methods.push(whole()? as i64),
                        "cycles" | "max_cycles" => cycles = Some(whole()?),
                        "initial_sol" => initial_sol = whole()?,
                        "engine" => {
                            contracted = match value {
                                "ch" | "cch" => true,
                                "dijkstra" => false,
                                _ => {
                                    return Err(PgrError::Request(
                                        "tt:engine is \"dijkstra\" or \"ch\"".into(),
                                    ));
                                }
                            }
                        }
                        _ => return Err(unknown_or(&predicate, &name, "unexpected literal for")),
                    }
                }
                _ => return Err(unknown_or(&predicate, &name, "unsupported object for")),
            }
        }

        let mut edges = None;
        let mut restrictions = None;
        let mut points = None;
        let mut matrix = None;
        let mut coordinates = None;
        let mut periods = None;
        let mut mapping = None;
        let mut coarse_route = None;
        let mut fine_edges = None;
        let mut point_rows = None;
        let mut orders = None;
        let mut vehicles = None;
        let mut vehicle_values = None;
        let mut rule_choice = None;
        let mut handovers = None;
        for sub in subselects {
            let vars = crate::bound::projected(&sub);
            let has = |name: &str| vars.iter().any(|v| v.as_str() == name);
            let slot = if crate::bound::is_vehicle_values(&sub) {
                (&mut vehicle_values, "vehicle values")
            } else if crate::bound::is_handovers(&sub) {
                if !has("h_cost") {
                    return Err(PgrError::Request(
                        "a handovers sub-select projects ?h_node ?h_cost [?h_from ?h_to]".into(),
                    ));
                }
                (&mut handovers, "handovers")
            } else if has("demand") || has("order_unit") {
                (&mut orders, "orders")
            } else if has("fraction") {
                if !(has("pid") && has("edge")) {
                    return Err(PgrError::Request(
                        "a points sub-select projects ?pid ?edge ?fraction".into(),
                    ));
                }
                (&mut points, "points")
            } else if has("t_from") || has("t_to") {
                if !has("edge") {
                    return Err(PgrError::Request(
                        "a periods sub-select projects ?edge ?t_from ?t_to [?t_cost]".into(),
                    ));
                }
                (&mut periods, "periods")
            } else if has("coarse_edge") && has("fine_edge") {
                (&mut mapping, "mapping")
            } else if has("coarse_edge") {
                (&mut coarse_route, "coarse route")
            } else if has("fine_source") {
                (&mut fine_edges, "fine edge")
            } else if has("source") {
                (&mut edges, "edge")
            } else if has("capacity") {
                (&mut vehicles, "vehicles")
            } else if has("agg_cost") || (has("src_id") && has("dest_id")) {
                (&mut matrix, "matrix")
            } else if has("x") && has("y") {
                (&mut coordinates, "coordinates")
            } else if has("pid") && has("geom") {
                (&mut point_rows, "points")
            } else if has("id") && has("geom") && function.is_some_and(PgrFunction::is_topology) {
                (&mut edges, "edge")
            } else if has("path") || has("edge") {
                (&mut restrictions, "restriction")
            } else if crate::bound::is_rule_choice(&sub) {
                (&mut rule_choice, "rules")
            } else {
                return Err(PgrError::Request(
                    "a sub-select must project ?source/?target (edges), ?pid ?edge ?fraction (points), ?path or ?edge (restrictions), ?start_vid ?end_vid ?agg_cost (a cost matrix), ?id ?x ?y (coordinates), ?demand or ?order_unit (orders), ?capacity (vehicles), ?v_property ?v_value (a vehicle's values), ?rule (the rules to check), ?h_node ?h_cost (handovers), ?edge ?t_from ?t_to (periods), ?coarse_edge ?fine_edge (a mapping), ?fine_id ?fine_source ?fine_target (fine edges) or ?id ?geom (edge geometries)"
                        .into(),
                ));
            };
            if slot.0.replace(sub).is_some() {
                return Err(PgrError::Request(format!(
                    "more than one {} sub-select",
                    slot.1
                )));
            }
        }
        let function = function.ok_or_else(|| PgrError::Request("missing tt:function".into()))?;
        // A vertex parameter given only as a variable that nothing binds (#785).
        let missing = |name: &str, alt: &[&str]| -> PgrError {
            match outputs
                .iter()
                .find(|(n, _)| n == name || alt.contains(&n.as_str()))
            {
                Some((_, v)) => PgrError::Request(format!(
                    "{} ?{v} has no values: bind ?{v} to IRIs or literals in the pattern before \
                     the SERVICE (up to {} distinct rows of the variables the SERVICE shares \
                     with it), or inside the SERVICE with VALUES or with a sub-select that \
                     projects ?{v}",
                    written(name),
                    crate::bound::MAX_VALUES,
                    v = v.as_str()
                )),
                None => PgrError::Request(format!("missing {}", written(name))),
            }
        };
        let edges = match (edges, network) {
            (Some(_), Some(_)) => {
                return Err(PgrError::Request(
                    "give either tt:network or an edge sub-select".into(),
                ));
            }
            (Some(e), None) => Some(EdgeSource::Query(e)),
            (None, Some(n)) => Some(EdgeSource::Network(n)),
            (None, None) if function.without_edges() => None,
            (None, None) => {
                return Err(PgrError::Request(
                    "missing edge sub-select or tt:network".into(),
                ));
            }
        };
        match function {
            PgrFunction::Tsp if matrix.is_none() => {
                return Err(PgrError::Request(
                    "pgr_TSP needs a sub-select projecting ?start_vid ?end_vid ?agg_cost".into(),
                ));
            }
            PgrFunction::TspEuclidean if coordinates.is_none() => {
                return Err(PgrError::Request(
                    "pgr_TSPeuclidean needs a sub-select projecting ?id ?x ?y".into(),
                ));
            }
            _ => {}
        }
        if matrix.is_some()
            && !matches!(
                function,
                PgrFunction::Tsp | PgrFunction::PickDeliver | PgrFunction::VrpOneDepot
            )
        {
            return Err(PgrError::Request(
                "a cost matrix sub-select is only for pgr_TSP, pgr_pickDeliver and pgr_vrpOneDepot"
                    .into(),
            ));
        }
        if function.is_vrp() {
            if orders.is_none() || vehicles.is_none() {
                return Err(PgrError::Request(
                    "the vehicle routing functions need an orders sub-select (projecting ?demand, or ?order_unit for pgr_vrpOneDepot) and a vehicles sub-select (projecting ?capacity)".into(),
                ));
            }
            if function == PgrFunction::PickDeliver && matrix.is_none() {
                return Err(PgrError::Request(
                    "pgr_pickDeliver needs a sub-select projecting ?start_vid ?end_vid ?agg_cost"
                        .into(),
                ));
            }
            if (function == PgrFunction::VrpOneDepot) != depot.is_some() {
                return Err(PgrError::Request(
                    "pgr_vrpOneDepot needs pgr:depot_id (and only it takes one)".into(),
                ));
            }
            if !(1.0..=6.0).contains(&initial_sol) {
                return Err(PgrError::Request(
                    "pgr:initial_sol is between 1 and 6".into(),
                ));
            }
            if !(factor > 0.0 && factor.is_finite()) {
                return Err(PgrError::Request("pgr:factor must be positive".into()));
            }
            if cycles.is_some_and(|c| c < 0.0) {
                return Err(PgrError::Request(
                    "pgr:max_cycles must be at least 0".into(),
                ));
            }
        } else if orders.is_some() || vehicles.is_some() {
            return Err(PgrError::Request(
                "orders and vehicles sub-selects are only for pgr_pickDeliver, pgr_pickDeliverEuclidean and pgr_vrpOneDepot".into(),
            ));
        } else if depot.is_some() {
            return Err(PgrError::Request(
                "pgr:depot_id is only for pgr_vrpOneDepot".into(),
            ));
        }
        let cycles = cycles.unwrap_or(if function.is_vrp() { 10.0 } else { 1.0 });
        if coordinates.is_some() && function != PgrFunction::TspEuclidean {
            return Err(PgrError::Request(
                "a coordinates sub-select is only for pgr_TSPeuclidean".into(),
            ));
        }
        let needs_ends =
            !function.is_graph_analysis() && !function.is_one_sided() && !function.is_via();
        if function.is_via() {
            if vias.len() < 2 {
                return Err(PgrError::Request(
                    "the via functions need at least two pgr:via vertices".into(),
                ));
            }
        } else if function == PgrFunction::CompatibilityReport {
            // Route mode (#953): a route from pgr:start_vid to pgr:end_vid, or through the
            // pgr:via vertices, as tt:route and pgr_dijkstraVia find it.
            let ends = !start_vids.is_empty() || !end_vids.is_empty();
            if (start_vids.is_empty() != end_vids.is_empty())
                || (ends && !vias.is_empty())
                || vias.len() == 1
            {
                return Err(PgrError::Request(
                    "tt:compatibilityReport checks a route with pgr:start_vid and pgr:end_vid, or with two or more pgr:via, or every edge with neither"
                        .into(),
                ));
            }
        } else if !vias.is_empty() {
            return Err(PgrError::Request(
                "pgr:via is only for pgr_dijkstraVia and pgr_trspVia".into(),
            ));
        } else if start_vids.is_empty() && !function.is_graph_analysis() {
            return Err(missing("start_vid", &["root_vid", "root_vertex"]));
        }
        if matches!(
            function,
            PgrFunction::DrivingDistance | PgrFunction::KruskalDd | PgrFunction::PrimDd
        ) && distance.is_none()
        {
            return Err(PgrError::Request(
                "the driving distance functions need pgr:distance".into(),
            ));
        }
        // pgRouting's `pgr_dijkstraCostMatrix(edges, vids)` takes one set of vertices and
        // answers every ordered pair among them (#817): without `pgr:end_vid`, the ends are
        // the starts.
        if one_set && end_vids.is_empty() {
            end_vids.clone_from(&start_vids);
        }
        if needs_ends && end_vids.is_empty() {
            return Err(missing("end_vid", &[]));
        }
        let k = match (function, k) {
            (PgrFunction::Ksp, None) => {
                return Err(PgrError::Request("pgr_KSP needs pgr:K".into()));
            }
            (PgrFunction::TurnRestrictedPath, None) => {
                return Err(PgrError::Request(
                    "pgr_turnRestrictedPath needs pgr:K".into(),
                ));
            }
            (PgrFunction::AlternativeRoutes, None) => {
                return Err(PgrError::Request(format!(
                    "tt:{ALTERNATIVE_ROUTES} needs pgr:K, the most routes to return"
                )));
            }
            (_, Some(k)) if k < 1.0 => {
                return Err(PgrError::Request("pgr:K must be at least 1".into()));
            }
            (_, k) => k.unwrap_or(1.0) as usize,
        };
        let max_depth = match max_depth {
            Some(d) if d < 0.0 => {
                return Err(PgrError::Request("pgr:max_depth must be at least 0".into()));
            }
            Some(d) => d as u64,
            None => u64::MAX,
        };
        if with_points && points.is_none() {
            return Err(PgrError::Request(
                "pgr_withPoints functions need a points sub-select (?pid ?edge ?fraction)".into(),
            ));
        }
        if points.is_some() && !function.accepts_points() {
            return Err(PgrError::Request(
                "a points sub-select only works with path and distance functions".into(),
            ));
        }
        if cap < 1.0 {
            return Err(PgrError::Request("pgr:cap must be at least 1".into()));
        }
        if cycles < 1.0 && !function.is_vrp() {
            return Err(PgrError::Request("pgr:cycles must be at least 1".into()));
        }
        if let Some(m) = methods.iter().find(|m| !matches!(m, 1 | 2)) {
            return Err(PgrError::Request(format!(
                "pgr:methods are 1 (dead end) and 2 (linear), not {m}"
            )));
        }
        if methods.is_empty() {
            methods = vec![1, 2];
        }
        if restrictions.is_some()
            && !matches!(
                function,
                PgrFunction::Trsp | PgrFunction::TrspVia | PgrFunction::TurnRestrictedPath
            )
        {
            return Err(PgrError::Request(
                "a restriction sub-select needs pgr_trsp, pgr_trspVia or pgr_turnRestrictedPath"
                    .into(),
            ));
        }
        if matches!(
            function,
            PgrFunction::DrivingDistance | PgrFunction::Isochrone
        ) && distance.is_none()
        {
            return Err(PgrError::Request(
                "tt:isochrone and tt:reachable need pgr:distance".into(),
            ));
        }
        if periods.is_some() && function != PgrFunction::RouteAt {
            return Err(PgrError::Request(
                "a periods sub-select is only for tt:routeAt".into(),
            ));
        }
        if function == PgrFunction::RouteAt && departure.is_none() {
            return Err(PgrError::Request("tt:routeAt needs tt:departure".into()));
        }
        let hierarchical = matches!(
            function,
            PgrFunction::RouteHierarchical | PgrFunction::Refine
        );
        if mapping.is_some() != hierarchical {
            return Err(PgrError::Request(
                "tt:routeHierarchical and tt:refine need a ?coarse_edge ?fine_edge mapping sub-select (and only they take one)".into(),
            ));
        }
        if (coarse_route.is_some()) != (function == PgrFunction::Refine) {
            return Err(PgrError::Request(
                "tt:refine needs a ?coarse_edge route sub-select (and only it takes one)".into(),
            ));
        }
        let fine = match (fine_edges, fine_network) {
            (Some(_), Some(_)) => {
                return Err(PgrError::Request(
                    "give either tt:fine_network or a fine edge sub-select".into(),
                ));
            }
            (Some(e), None) => Some(EdgeSource::Query(e)),
            (None, Some(n)) => Some(EdgeSource::Network(n)),
            (None, None) => None,
        };
        if fine.is_some() != (function == PgrFunction::RouteHierarchical) {
            return Err(PgrError::Request(
                "tt:routeHierarchical needs tt:fine_network or a ?fine_id ?fine_source ?fine_target ?fine_cost sub-select (and only it takes one)".into(),
            ));
        }
        if function == PgrFunction::RouteHierarchical
            && (start_vids.len() != 1 || end_vids.len() != 1)
        {
            return Err(PgrError::Request(
                "tt:routeHierarchical takes one pgr:start_vid and one pgr:end_vid".into(),
            ));
        }
        if function == PgrFunction::FindCloseEdges {
            if point_geoms.is_empty() == point_rows.is_none() {
                return Err(PgrError::Request(
                    "pgr_findCloseEdges takes pgr:point geometries or a ?pid ?geom sub-select"
                        .into(),
                ));
            }
            if tolerance.is_none() {
                return Err(PgrError::Request(
                    "pgr_findCloseEdges needs pgr:tolerance".into(),
                ));
            }
        } else if point_rows.is_some() || !point_geoms.is_empty() {
            return Err(PgrError::Request(
                "pgr:point and ?pid ?geom sub-selects are only for pgr_findCloseEdges".into(),
            ));
        }
        if constraint.is_some()
            && (function.without_edges()
                || function.is_topology()
                || function == PgrFunction::NetworkInfo)
        {
            return Err(PgrError::Request(
                "tt:constraint applies to the functions that run on a network of edges with \
                 ?source and ?target"
                    .into(),
            ));
        }
        if function == PgrFunction::ParetoRoutes {
            if criteria.is_empty() {
                return Err(PgrError::Request(
                    "tt:paretoRoutes needs tt:criteria (cost, penalty or ?c_* columns)".into(),
                ));
            }
            if let Some(c) = criteria
                .iter()
                .find(|c| *c != "cost" && *c != PENALTY && !c.starts_with("c_"))
            {
                return Err(PgrError::Request(format!(
                    "tt:criteria names cost, penalty or ?c_* columns, not {c}"
                )));
            }
            if max_paths < 1.0 {
                return Err(PgrError::Request("tt:max_paths must be at least 1".into()));
            }
            if contracted {
                return Err(PgrError::Request(
                    "tt:paretoRoutes does not run on a contraction hierarchy".into(),
                ));
            }
        } else if !criteria.is_empty() {
            return Err(PgrError::Request(
                "tt:criteria is only for tt:paretoRoutes".into(),
            ));
        }
        let several = vehicle_values.as_ref().is_some_and(|values| {
            let mut given = crate::bound::projected(values).iter();
            given.any(|v| v.as_str() == "vehicle")
        });
        if function == PgrFunction::RouteStaged {
            if !several || vehicle.is_some() || rules.is_none() || handovers.is_none() {
                return Err(PgrError::Request(format!(
                    "tt:{ROUTE_STAGED} takes tt:rules, the vehicles as a ?vehicle ?v_property \
                     ?v_value sub-select (tt:vehicle is a result), and the places to change as a \
                     ?h_node ?h_from ?h_to ?h_cost sub-select"
                )));
            }
            if contracted {
                return Err(PgrError::Request(format!(
                    "tt:{ROUTE_STAGED} does not run on a contraction hierarchy"
                )));
            }
        } else if handovers.is_some() || max_handovers.is_some() {
            return Err(PgrError::Request(format!(
                "tt:max_handovers and a handovers sub-select are only for tt:{ROUTE_STAGED}"
            )));
        } else if vehicle_values.is_some()
            && vehicle.is_none()
            && (several || outputs.iter().any(|(name, _)| name == "vehicle"))
        {
            return Err(PgrError::Request(
                    "tt:vehicle names one of the vehicles whose values the query gives, or is a variable for a run of each"
                        .into(),
                ));
        }
        let has_vehicle = vehicle.is_some() || vehicle_values.is_some();
        if function == PgrFunction::AlternativeRoutes {
            if contracted {
                return Err(PgrError::Request(format!(
                    "tt:{ALTERNATIVE_ROUTES} does not run on a contraction hierarchy"
                )));
            }
            if max_shared.is_some_and(|m| !(0.0..=1.0).contains(&m)) {
                return Err(PgrError::Request(
                    "tt:max_shared is a share between 0 and 1".into(),
                ));
            }
            if max_stretch.is_some_and(|m: f64| !(m >= 1.0 && m.is_finite())) {
                return Err(PgrError::Request(
                    "tt:max_stretch is a multiple of the best route's cost, at least 1".into(),
                ));
            }
            if let Some(c) = group_by.as_ref().filter(|c| !c.starts_with("c_")) {
                return Err(PgrError::Request(format!(
                    "tt:group_by names a ?c_* column, not {c}"
                )));
            }
        } else if max_shared.is_some() || max_stretch.is_some() || group_by.is_some() {
            return Err(PgrError::Request(format!(
                "tt:max_shared, tt:max_stretch and tt:group_by are only for tt:{ALTERNATIVE_ROUTES}"
            )));
        }
        if function == PgrFunction::CompatibilityShapes {
            if !has_vehicle || rules.is_none() || shape_nodes.len() > 1 {
                return Err(PgrError::Request(
                    "tt:compatibilityShapes takes tt:vehicle, tt:rules and at most one tt:shape"
                        .into(),
                ));
            }
        } else if function == PgrFunction::ShaclRules {
            if shapes.is_none() || has_vehicle || !shape_nodes.is_empty() {
                return Err(PgrError::Request(
                    "tt:shaclRules takes tt:shapes (and optionally tt:data_graph)".into(),
                ));
            }
        } else {
            if function == PgrFunction::CompatibilityReport
                && constraint.is_none()
                && shapes.is_none()
                && !has_vehicle
            {
                return Err(PgrError::Request(
                    "tt:compatibilityReport checks tt:vehicle with tt:rules, tt:shapes or tt:constraint"
                        .into(),
                ));
            }
            if (shapes.is_some() || has_vehicle)
                && function != PgrFunction::CompatibilityReport
                && (function.is_graph_analysis() || function.is_flow() || function.without_edges())
            {
                return Err(PgrError::Request(
                    "tt:shapes and tt:vehicle apply to the path and distance functions".into(),
                ));
            }
            if unknown.is_some() && rules.is_none() {
                return Err(PgrError::Request("tt:unknown goes with tt:rules".into()));
            }
            if function.takes_penalties()
                && !has_vehicle
                && outputs.iter().any(|(n, _)| n == "result")
            {
                return Err(PgrError::Request(
                    "tt:result is what the rules of tt:rules say of a step: give tt:vehicle and \
                     tt:rules"
                        .into(),
                ));
            }
            if rule_choice.is_some() && rules.is_none() {
                return Err(PgrError::Request(
                    "a ?rule sub-select chooses among the rules of tt:rules".into(),
                ));
            }
            if has_vehicle != rules.is_some() {
                return Err(PgrError::Request(
                    "tt:vehicle (or a vehicle's values as ?v_property ?v_value) and tt:rules go together".into(),
                ));
            }
            if !shape_nodes.is_empty() && shapes.is_none() {
                return Err(PgrError::Request(
                    "tt:shape names shapes in the tt:shapes graph".into(),
                ));
            }
            if (focus.is_some() || data_graph.is_some()) && shapes.is_none() && !has_vehicle {
                return Err(PgrError::Request(
                    "tt:focus and tt:data_graph go with tt:shapes or tt:vehicle".into(),
                ));
            }
        }
        // The parameters of one function that another would ignore, answering another question
        // than the one asked (#2477).
        for (name, taken, by) in [
            ("departure", function == PgrFunction::RouteAt, "tt:routeAt"),
            ("wait", function == PgrFunction::RouteAt, "tt:routeAt"),
            (
                "concavity",
                function == PgrFunction::Isochrone,
                "tt:isochrone",
            ),
            (
                "max_paths",
                function == PgrFunction::ParetoRoutes,
                "tt:paretoRoutes",
            ),
            (
                "equicost",
                function == PgrFunction::DrivingDistance,
                "pgr_drivingDistance and pgr_withPointsDD",
            ),
        ] {
            if single.contains_key(name) && !taken {
                return Err(PgrError::Request(format!(
                    "{} is only for {by}",
                    written(name)
                )));
            }
        }
        for (name, vertices) in [
            ("fine_start_vid", &fine_start_vids),
            ("fine_end_vid", &fine_end_vids),
        ] {
            if !vertices.is_empty() && function != PgrFunction::RouteHierarchical {
                return Err(PgrError::Request(format!(
                    "{} is only for tt:routeHierarchical",
                    written(name)
                )));
            }
        }
        Ok(Self {
            limit: None,
            constraint,
            shapes,
            shape_nodes,
            focus,
            vehicle,
            vehicle_values,
            given: Vec::new(),
            unknown: unknown.unwrap_or_default(),
            rules,
            rule_choice,
            chosen: None,
            handovers,
            max_handovers: max_handovers.unwrap_or(2.0) as u32,
            data_graph,
            departure,
            wait,
            tolerance,
            concavity,
            point_geoms,
            point_rows,
            periods,
            fine,
            mapping,
            coarse_route,
            fine_start_vids,
            fine_end_vids,
            criteria,
            max_paths: max_paths as usize,
            function,
            k,
            max_shared: max_shared.unwrap_or(0.6),
            max_stretch: max_stretch.unwrap_or(1.5),
            group_by,
            heap_paths,
            equicost,
            stop_on_first,
            cap: cap as usize,
            global,
            contracted,
            edges,
            restrictions,
            points,
            matrix,
            orders,
            vehicles,
            depot,
            initial_sol: initial_sol as i64,
            coordinates,
            start_vids,
            end_vids,
            vias,
            paths_before: 0,
            strict,
            u_turn_on_edge,
            directed,
            heuristic,
            factor,
            distance,
            max_depth,
            methods,
            cycles: cycles as usize,
            forbidden,
            start_id,
            end_id,
            outputs,
        })
    }
}

/// The parameters that may be given several times: each value adds to the ones before it.
const REPEATED: [&str; 15] = [
    "contraction_order",
    "criteria",
    "criterion",
    "end_vid",
    "fine_end_vid",
    "fine_start_vid",
    "forbidden",
    "forbidden_vertices",
    "methods",
    "point",
    "root_vertex",
    "root_vid",
    "shape",
    "start_vid",
    "via",
];

/// Refuses a second, different value of a parameter that takes one (#1717): keeping either
/// would answer another question than the one asked. `seen` holds the values so far.
fn given_once(
    seen: &mut HashMap<&'static str, Term>,
    name: &str,
    value: &Term,
) -> Result<(), PgrError> {
    // Two names of one parameter.
    let one = match name {
        "max_cost" => "distance",
        "k" => "K",
        "u_turn_on_edge" => "U_turn_on_edge",
        "max_cycles" => "cycles",
        "depot" => "depot_id",
        "departure_time" => "departure",
        name => name,
    };
    if REPEATED.contains(&one) {
        return Ok(());
    }
    // An unknown name is refused where the parameters are read.
    let Some(key) = PARAMETERS.iter().find(|p| **p == one) else {
        return Ok(());
    };
    let Some(first) = seen.insert(key, value.clone()) else {
        return Ok(());
    };
    if same_value(&first, value) {
        return Ok(());
    }
    let advice = if one == "constraint" {
        "join the conditions with && in one string"
    } else {
        "it takes one"
    };
    Err(PgrError::Request(format!(
        "{} is given two different values, {first} and {value}: {advice}",
        written(name)
    )))
}

/// The parameters and results that came after our own names moved to `tt:` (#1934): they have no
/// older spelling and are read in `tt:` only.
const TT_PARAMETERS: [&str; 6] = [
    "group_by",
    "leg",
    "max_handovers",
    "max_shared",
    "max_stretch",
    "reason",
];

/// The local name of the parameter or result `predicate`. One of [`TT_PARAMETERS`] is known in
/// `tt:` only, any other in the three namespaces.
fn parameter_name(predicate: &str) -> Result<&str, PgrError> {
    let name = local_name(predicate)
        .ok_or_else(|| PgrError::Request(format!("unknown predicate <{predicate}>")))?;
    if TT_PARAMETERS.contains(&name) && !predicate.starts_with(TT) {
        return Err(PgrError::Request(format!(
            "unknown parameter {}{name}; did you mean tt:{name}?",
            prefix(predicate)
        )));
    }
    Ok(name)
}

/// Whether two values of a parameter say the same: `2` and `2.0`, `true` and `"1"`.
fn same_value(a: &Term, b: &Term) -> bool {
    let (Term::Literal(x), Term::Literal(y)) = (a, b) else {
        return a == b;
    };
    let number = |l: &Literal| l.value().parse::<f64>().ok();
    x.value() == y.value()
        || boolean(x.value()).is_some_and(|v| boolean(y.value()) == Some(v))
        || number(x).is_some_and(|v| number(y) == Some(v))
}

/// The value of a boolean parameter, as `xsd:boolean` writes it.
fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

impl Request {
    /// Takes the rows of `vehicle_values` as the vehicle's values (#942). A row without a
    /// property or a value gives nothing. Without a name, the vehicle is a new node.
    pub(crate) fn give(
        &mut self,
        variables: &[Variable],
        rows: &[Vec<Option<Term>>],
    ) -> Result<(), PgrError> {
        let position = |name: &str| variables.iter().position(|v| v.as_str() == name);
        let (Some(property), Some(value)) = (position("v_property"), position("v_value")) else {
            unreachable!("checked by Request::parse")
        };
        let of = position("vehicle");
        if matches!(self.vehicle, Some(Term::Literal(_))) {
            return Err(PgrError::Request("tt:vehicle is an IRI".into()));
        }
        let vehicle = self
            .vehicle
            .get_or_insert_with(|| oxigraph::model::BlankNode::default().into());
        self.given.clear();
        for row in rows {
            if of.is_some_and(|i| row[i].as_ref() != Some(&*vehicle)) {
                continue;
            }
            let (Some(p), Some(v)) = (&row[property], &row[value]) else {
                continue;
            };
            let Term::NamedNode(p) = p else {
                return Err(PgrError::Request(format!(
                    "?v_property is a property's IRI, not {p}"
                )));
            };
            self.given.push((p.clone(), v.clone()));
        }
        Ok(())
    }

    /// Takes the rows of `rule_choice` as the rules to check (#1951). None is an error: with
    /// nothing to check every edge would pass.
    pub(crate) fn choose(
        &mut self,
        variables: &[Variable],
        rows: Vec<Vec<Option<Term>>>,
    ) -> Result<(), PgrError> {
        let Some(rule) = variables.iter().position(|v| v.as_str() == "rule") else {
            unreachable!("checked by Request::parse")
        };
        let position = |name: &str| variables.iter().position(|v| v.as_str() == name);
        let (fail, unknown) = (position("fail"), position("unknown"));
        let penalty = |row: &[Option<Term>], column: Option<usize>, name: &str| {
            let Some(term) = column.and_then(|c| row[c].as_ref()) else {
                return Ok(None);
            };
            crate::network::number(term)
                .filter(|p| p.is_finite() && *p >= 0.0)
                .map(Some)
                .ok_or_else(|| {
                    PgrError::Request(format!(
                        "?{name} is a penalty: a number of at least 0, not {term}"
                    ))
                })
        };
        let mut chosen = Vec::with_capacity(rows.len());
        for row in &rows {
            if let Some(rule) = &row[rule] {
                chosen.push(ChosenRule {
                    rule: rule.clone(),
                    fail: penalty(row, fail, "fail")?,
                    unknown: penalty(row, unknown, "unknown")?,
                });
            }
        }
        chosen.sort_by_cached_key(|c| c.rule.to_string());
        chosen.dedup();
        if let Some(twice) = chosen.windows(2).find(|w| w[0].rule == w[1].rule) {
            return Err(PgrError::Request(format!(
                "the ?rule sub-select gives {} two different penalties",
                twice[0].rule
            )));
        }
        if chosen.is_empty() {
            return Err(PgrError::Request(
                "the ?rule sub-select gives no rule, so nothing would be checked".into(),
            ));
        }
        self.chosen = Some(chosen);
        if self.has_penalties() {
            self.check_penalties()?;
        }
        Ok(())
    }

    /// Whether a rule adds to the cost of an edge instead of leaving it out (#944).
    pub(crate) fn has_penalties(&self) -> bool {
        let mut chosen = self.chosen.iter().flatten();
        chosen.any(|c| c.fail.is_some() || c.unknown.is_some())
    }

    fn check_penalties(&self) -> Result<(), PgrError> {
        if self.function == PgrFunction::ParetoRoutes {
            if self.criteria.iter().any(|c| c == PENALTY) {
                return Ok(());
            }
            return Err(PgrError::Request(
                "tt:paretoRoutes weighs ?fail and ?unknown as a criterion: add penalty to \
                 tt:criteria"
                    .into(),
            ));
        }
        if self.function.takes_penalties() || self.function == PgrFunction::RouteBlockers {
            return Ok(());
        }
        Err(PgrError::Request(
            "?fail and ?unknown are penalties, for tt:route, pgr_dijkstra, pgr_dijkstraVia, \
             pgr_KSP, tt:alternativeRoutes, tt:routeBlockers, tt:routeStaged and tt:paretoRoutes; \
             without them a rule leaves out the edges that fail"
                .into(),
        ))
    }

    /// The chosen rules, without their penalties.
    pub(crate) fn chosen_rules(&self) -> Option<Vec<Term>> {
        let chosen = self.chosen.as_ref()?;
        Some(chosen.iter().map(|c| c.rule.clone()).collect())
    }

    /// Whether the request needs what each rule says of an edge, and not only which edges
    /// are left.
    pub(crate) fn graded(&self) -> bool {
        self.chosen.is_some()
            || (self.function.takes_penalties() && self.outputs.iter().any(|(n, _)| n == "result"))
    }
}

/// The error of a boolean parameter with another value (#1718), which would otherwise be taken
/// as false: `pgr:directed "yes"` would send a route against a one-way street.
fn not_boolean(name: &str, value: &str) -> PgrError {
    PgrError::Request(format!(
        "{} must be true or false, not \"{value}\"",
        written(name)
    ))
}

fn collect(
    pattern: &GraphPattern,
    triples: &mut Vec<(String, TermPattern)>,
    subselects: &mut Vec<GraphPattern>,
) -> Result<(), PgrError> {
    match pattern {
        GraphPattern::Bgp { patterns } => {
            for t in patterns {
                let NamedNodePattern::NamedNode(p) = &t.predicate else {
                    return Err(PgrError::Request(
                        "variable predicates are not allowed".into(),
                    ));
                };
                triples.push((p.as_str().to_owned(), t.object.clone()));
            }
            Ok(())
        }
        GraphPattern::Join { left, right } => {
            collect(left, triples, subselects)?;
            collect(right, triples, subselects)
        }
        GraphPattern::Project { .. }
        | GraphPattern::Distinct { .. }
        | GraphPattern::Reduced { .. }
        | GraphPattern::Slice { .. }
        | GraphPattern::OrderBy { .. } => {
            subselects.push(pattern.clone());
            Ok(())
        }
        GraphPattern::Values { variables, .. }
            if crate::bound::is_vehicle_values(pattern)
                || crate::bound::is_rule_choice(pattern)
                || crate::bound::is_handovers(pattern) =>
        {
            subselects.push(GraphPattern::Project {
                variables: variables.clone(),
                inner: Box::new(pattern.clone()),
            });
            Ok(())
        }
        other => Err(PgrError::Request(format!(
            "unsupported pattern in pgr SERVICE: {other}"
        ))),
    }
}

/// The names of the parameters a routing call takes (`pgr:name value`, `tt:name value`), any function's.
pub(crate) const PARAMETERS: [&str; 59] = [
    "K",
    "U_turn_on_edge",
    "cap",
    "concavity",
    "constraint",
    "contraction_order",
    "criteria",
    "criterion",
    "cycles",
    "data_graph",
    "departure",
    "departure_time",
    "depot",
    "depot_id",
    "directed",
    "distance",
    "end_id",
    "end_vid",
    "engine",
    "equicost",
    "factor",
    "fine_end_vid",
    "fine_network",
    "fine_start_vid",
    "focus",
    "forbidden",
    "forbidden_vertices",
    "function",
    "global",
    "group_by",
    "heap_paths",
    "heuristic",
    "initial_sol",
    "k",
    "max_cost",
    "max_cycles",
    "max_depth",
    "max_handovers",
    "max_paths",
    "max_shared",
    "max_stretch",
    "methods",
    "network",
    "point",
    "root_vertex",
    "root_vid",
    "rules",
    "shape",
    "shapes",
    "start_id",
    "start_vid",
    "stop_on_first",
    "strict",
    "tolerance",
    "u_turn_on_edge",
    "unknown",
    "vehicle",
    "via",
    "wait",
];

/// The pgRouting functions TripleTrail runs, by their local name without `pgr_` (written
/// `pgr:pgr_dijkstra`), for the "did you mean" of a misspelt function (#1440). The
/// `withPoints` forms are in [`PgrFunction::from_iri`]; a test checks every name here runs.
pub const PGROUTING_FUNCTIONS: &[&str] = &[
    "analyzeGraph",
    "aStar",
    "aStarCost",
    "aStarCostMatrix",
    "articulationPoints",
    "bandwidth",
    "bdAstar",
    "bdAstarCost",
    "bdAstarCostMatrix",
    "bdDijkstra",
    "bdDijkstraCost",
    "bdDijkstraCostMatrix",
    "bellmanFord",
    "biconnectedComponents",
    "binaryBreadthFirstSearch",
    "bipartite",
    "boykovKolmogorov",
    "breadthFirstSearch",
    "bridges",
    "chinesePostman",
    "chinesePostmanCost",
    "connectedComponents",
    "contraction",
    "createTopology",
    "dagShortestPath",
    "degree",
    "depthFirstSearch",
    "dijkstra",
    "dijkstraCost",
    "dijkstraCostMatrix",
    "dijkstraNear",
    "dijkstraNearCost",
    "dijkstraVia",
    "drivingDistance",
    "edgeColoring",
    "edgeDisjointPaths",
    "edmondsKarp",
    "edwardMoore",
    "extractVertices",
    "findCloseEdges",
    "floydWarshall",
    "full_version",
    "hawickCircuits",
    "isPlanar",
    "johnson",
    "KSP",
    "kingOrdering",
    "kruskal",
    "kruskalBFS",
    "kruskalDD",
    "kruskalDFS",
    "lengauerTarjanDominatorTree",
    "lineGraph",
    "lineGraphFull",
    "makeConnected",
    "maxCardinalityMatch",
    "maxFlow",
    "maxFlowMinCost",
    "maxFlowMinCost_Cost",
    "nodeNetwork",
    "pickDeliver",
    "pickDeliverEuclidean",
    "separateCrossing",
    "separateTouching",
    "prim",
    "primBFS",
    "primDD",
    "primDFS",
    "pushRelabel",
    "sequentialVertexColoring",
    "sloanOrdering",
    "stoerWagner",
    "strongComponents",
    "topologicalSort",
    "transitiveClosure",
    "trsp",
    "trspVia",
    "trspVia_withPoints",
    "trsp_withPoints",
    "TSP",
    "TSPeuclidean",
    "turnRestrictedPath",
    "version",
    "vrpOneDepot",
    "withPoints",
    "withPointsCost",
    "withPointsCostMatrix",
    "withPointsDD",
    "withPointsKSP",
    "withPointsVia",
];

/// TripleTrail's own functions, beyond pgRouting (written `tt:route`).
pub const OWN_FUNCTIONS: &[&str] = &[
    "buildTopology",
    "checkTopology",
    "compatibilityReport",
    "compatibilityShapes",
    "isochrone",
    "networkInfo",
    "paretoRoutes",
    "reachable",
    "refine",
    "route",
    "routeAt",
    "routeHierarchical",
    "shaclRules",
];

/// pgRouting functions TripleTrail does not have (pgRouting's function list, experimental and
/// proposed ones included): named as such, not as misspelt (#1440).
const PGROUTING_MISSING: &[&str] = &[
    "betweennessCentrality",
    "contractionDeadEnd",
    "contractionHierarchies",
    "contractionLinear",
    "cuthillMckeeOrdering",
];

/// The parameters and result columns that are TripleTrail's own, written `tt:name`; the others
/// are pgRouting's (or another spelling of one of its names) and are written `pgr:name`
/// (#1934). Both are read in either namespace.
pub const OWN_NAMES: &[&str] = &[
    "arcs",
    "build_time",
    "cached",
    "coarse_edge",
    "columns",
    "component_size",
    "components",
    "concavity",
    "conforms",
    "constraint",
    "corridor",
    "criteria",
    "criterion",
    "customize_time",
    "customized",
    "data_graph",
    "dead_ends",
    "departure",
    "edge_query_time",
    "edges",
    "engine",
    "filters",
    "fine_end_vid",
    "fine_network",
    "fine_start_vid",
    "focus",
    "focus_node",
    "function",
    "gaps",
    "has_cost",
    "hierarchy",
    "hierarchy_time",
    "intersections",
    "isolated",
    "max_paths",
    "message",
    "network",
    "object",
    "path",
    "penalty",
    "persisted",
    "predicate",
    "problem",
    "result",
    "ring_geometries",
    "routeAsList",
    "routeGeometry",
    "route_as_list",
    "route_geom",
    "route_geometry",
    "route_list",
    "rows",
    "rule",
    "rules",
    "self_loops",
    "shape",
    "shapes",
    "size",
    "subject",
    "time",
    "total_cost",
    "unknown",
    "value",
    "vehicle",
    "vehicle_value",
    "vertices",
    "wait",
    "x1",
    "x2",
    "y1",
    "y2",
];

/// How a parameter or result column is written: `tt:vehicle`, `pgr:start_vid`. The columns
/// of `tt:paretoRoutes` named after an edge set's `?c_*` columns are ours too.
pub(crate) fn written(name: &str) -> String {
    let base = name
        .strip_prefix("agg_")
        .or_else(|| name.strip_prefix("total_"))
        .unwrap_or(name);
    if OWN_NAMES.contains(&name) || TT_PARAMETERS.contains(&name) || base.starts_with("c_") {
        format!("tt:{name}")
    } else {
        format!("pgr:{name}")
    }
}

/// The prefix of the namespace an IRI was written in.
fn prefix(iri: &str) -> &'static str {
    if iri.starts_with(PGR) {
        "pgr:"
    } else if iri.starts_with(TT) {
        "tt:"
    } else {
        "rail:"
    }
}

/// The error for a `tt:function` TripleTrail does not run (#1440): a pgRouting function it
/// lacks is named as one, any other name as unknown, with the nearest function when one is near.
fn unknown_function(iri: &str) -> String {
    let Some(local) = local_name(iri) else {
        return format!("unknown function <{iri}>; routing functions are in pgr: or tt:");
    };
    let prefix = prefix(iri);
    let (pgr_, bare) = match local.strip_prefix("pgr_") {
        Some(bare) => ("pgr_", bare),
        None => ("", local),
    };
    if PGROUTING_MISSING.contains(&bare) {
        return format!(
            "{prefix}{local} is a pgRouting function TripleTrail does not have; see the routing reference for the ones it runs"
        );
    }
    let names = PGROUTING_FUNCTIONS
        .iter()
        .chain(OWN_FUNCTIONS)
        .copied()
        .chain(TT_FUNCTIONS.map(|(name, _)| name));
    match tripletrail_store::names::nearest(bare, names) {
        Some(near)
            if TT_FUNCTIONS.iter().any(|(name, _)| *name == near)
                || OWN_FUNCTIONS.contains(&near) =>
        {
            format!("unknown function {prefix}{local}; did you mean tt:{near}?")
        }
        Some(near) => {
            format!("unknown function {prefix}{local}; did you mean pgr:{pgr_}{near}?")
        }
        None => format!("unknown function {prefix}{local}"),
    }
}

/// The error for the parameter `name` with a value it does not take (#467): a name no routing call takes
/// is named as unknown, with the nearest parameter when one is near; a known one gets
/// `otherwise` ("unexpected IRI for", …).
fn unknown_or(iri: &str, name: &str, otherwise: &str) -> PgrError {
    if PARAMETERS.contains(&name) {
        return PgrError::Request(format!("{otherwise} {}", written(name)));
    }
    let prefix = prefix(iri);
    PgrError::Request(match tripletrail_store::names::nearest(name, PARAMETERS) {
        Some(near) => format!(
            "unknown parameter {prefix}{name}; did you mean {}?",
            written(near)
        ),
        None => format!("unknown parameter {prefix}{name}"),
    })
}

#[cfg(test)]
mod function_names {
    use super::*;
    use crate::RAIL;

    #[test]
    fn every_listed_function_runs_and_no_missing_one_does() {
        for name in PGROUTING_FUNCTIONS {
            assert!(
                PgrFunction::from_iri(&format!("{PGR}pgr_{name}")).is_some(),
                "pgr_{name}"
            );
        }
        for name in OWN_FUNCTIONS {
            assert!(
                PgrFunction::from_iri(&format!("{TT}{name}")).is_some(),
                "{name}"
            );
        }
        for (name, _) in TT_FUNCTIONS {
            let read = |ns: &str| PgrFunction::from_iri(&format!("{ns}{name}"));
            assert!(read(TT).is_some());
            assert!(read(PGR).or(read(RAIL)).is_none());
        }
        for name in PGROUTING_MISSING {
            assert!(
                PgrFunction::from_iri(&format!("{PGR}pgr_{name}")).is_none(),
                "{name}"
            );
        }
    }

    #[test]
    fn a_misspelt_function_names_the_nearest_one() {
        assert_eq!(
            unknown_function(&format!("{PGR}pgr_dijkstr")),
            "unknown function pgr:pgr_dijkstr; did you mean pgr:pgr_dijkstra?"
        );
        assert_eq!(
            unknown_function(&format!("{RAIL}rout")),
            "unknown function rail:rout; did you mean tt:route?"
        );
        for (ns, name, prefix) in [
            (TT, "alternativeRoute", "tt:"),
            (RAIL, ALTERNATIVE_ROUTES, "rail:"),
        ] {
            assert_eq!(
                unknown_function(&format!("{ns}{name}")),
                format!("unknown function {prefix}{name}; did you mean tt:alternativeRoutes?")
            );
        }
        assert_eq!(
            unknown_function(&format!("{PGR}nothing_like_it")),
            "unknown function pgr:nothing_like_it"
        );
        assert!(
            unknown_function(&format!("{PGR}pgr_cuthillMckeeOrdering")).starts_with(
                "pgr:pgr_cuthillMckeeOrdering is a pgRouting function TripleTrail does not have"
            )
        );
    }

    /// #1934: a function of ours or of pgRouting's is read in all three namespaces.
    #[test]
    fn every_function_is_read_in_each_namespace() {
        for name in PGROUTING_FUNCTIONS.iter().chain(OWN_FUNCTIONS) {
            let own = PgrFunction::from_iri(&format!("{TT}{name}"));
            assert!(own.is_some(), "{name}");
            for ns in [PGR, RAIL] {
                assert_eq!(PgrFunction::from_iri(&format!("{ns}{name}")), own, "{name}");
            }
        }
    }

    /// #1934: messages write each name in the namespace it belongs to.
    #[test]
    fn names_are_written_in_their_own_namespace() {
        assert_eq!(written("vehicle"), "tt:vehicle");
        assert_eq!(written("agg_c_time"), "tt:agg_c_time");
        assert_eq!(written("start_vid"), "pgr:start_vid");
        assert_eq!(written("agg_cost"), "pgr:agg_cost");
        let ours: Vec<_> = PARAMETERS
            .into_iter()
            .filter(|p| written(p).starts_with("tt:"))
            .collect();
        assert_eq!(
            ours,
            [
                "concavity",
                "constraint",
                "criteria",
                "criterion",
                "data_graph",
                "departure",
                "engine",
                "fine_end_vid",
                "fine_network",
                "fine_start_vid",
                "focus",
                "function",
                "group_by",
                "max_handovers",
                "max_paths",
                "max_shared",
                "max_stretch",
                "network",
                "rules",
                "shape",
                "shapes",
                "unknown",
                "vehicle",
                "wait",
            ]
        );
    }
}
