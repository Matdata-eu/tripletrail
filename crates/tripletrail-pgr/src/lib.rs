//! pgRouting functions as a SPARQL `SERVICE`.
//!
//! ```sparql
//! PREFIX pgr: <http://w3id.org/tripletrail/pgr#>
//! SELECT * WHERE {
//!   SERVICE <http://w3id.org/tripletrail/pgr> {
//!     [] tt:function pgr:pgr_dijkstra ;
//!        pgr:start_vid <urn:v:1> ; pgr:end_vid <urn:v:9> ; pgr:directed true ;
//!        pgr:seq ?seq ; pgr:node ?node ; pgr:edge ?edge ; pgr:cost ?cost ; pgr:agg_cost ?agg_cost .
//!     # The edges_sql analogue: any sub-select projecting ?id ?source ?target ?cost [?reverse_cost]
//!     { SELECT ?id ?source ?target ?cost ?reverse_cost WHERE { ... } }
//!   }
//! }
//! ```
//!
//! Triples whose object is a constant are parameters (`pgr:start_vid`, `pgr:directed`, ...);
//! triples whose object is a variable bind result columns, those of pgRouting named as there.
//! Instead of a sub-select, `tt:network <iri>` names a network described in the store with
//! `<iri> tt:edgeQuery "SELECT ..."`; its graph is built once and reused until the data changes.
//!
//! Functions beyond pgRouting (constrained, time-dependent and hierarchical routing, route
//! geometries, topology checks) are ours, in the [`TT`] namespace (`tt:route`, ...), as are
//! the parameters and columns pgRouting does not have (`tt:constraint`, `tt:route_geom`, ...),
//! and run in the same SERVICE. Each name is read in [`TT`], [`PGR`] and [`RAIL`] alike.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// What a library crate has to say goes through `tripletrail_geo::messages` (#2238).
#![cfg_attr(not(test), deny(clippy::print_stderr, clippy::print_stdout))]

mod affected;
pub mod bound;
mod constraint;
mod geometry;
pub mod held;
mod network;
mod pareto;
mod request;
mod service;
mod shapes;
mod tables;
mod time;
mod topology;
mod vrp;

pub use network::{
    BuildStats, Constrained, DEFAULT_NETWORK_BUDGET, Extras, FilterReads, Network, NetworkCache,
    NetworkInfo, Renewed, predicates_read,
};
pub use request::{
    OWN_FUNCTIONS, OWN_NAMES, PGROUTING_FUNCTIONS, PgrFunction, Request, takes_limit,
};
pub use service::{PgrError, PgrService, QueryStats};

/// Vocabulary namespace of the names borrowed from pgRouting: its functions, their parameters
/// and result columns.
pub const PGR: &str = "http://w3id.org/tripletrail/pgr#";
/// Vocabulary namespace of TripleTrail's own functions, parameters and result columns.
pub const TT: &str = "http://w3id.org/tripletrail/fn#";
/// The namespace TripleTrail's own functions had before (#1934), still read as an alias.
pub const RAIL: &str = "http://w3id.org/tripletrail/rail#";

/// The local name of a function, parameter or result column of the pgr SERVICE. The three
/// namespaces are read alike (#1934), so that calls written before our own names moved to
/// `tt:` keep their answers.
pub fn local_name(iri: &str) -> Option<&str> {
    [TT, PGR, RAIL].iter().find_map(|ns| iri.strip_prefix(ns))
}
/// The SERVICE IRI the handler is registered under.
pub const PGR_SERVICE: &str = "http://w3id.org/tripletrail/pgr";
