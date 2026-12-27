//! Limits on the size of a query, checked before it is planned (#483).
//!
//! The parser, the optimizer, the planner and the evaluator are recursive, and the trees they
//! walk get as deep as the query is nested or long: 3,000 triple patterns, `UNION`s or
//! `FILTER`s become a chain of 3,000 joins, unions or filters. A query deep enough for a
//! thread's stack aborts the whole process, which no `catch_unwind` can stop. The parser refuses
//! such a query with an error (a 400 from the server), wherever it is used:
//!
//! - [`check_nesting`](spargebra::limits::check_nesting) looks at the text, before the parser
//!   recurses into it: brackets nested more than [`MAX_NESTING`] deep, or a longer run of `!`,
//!   `-` and `+` signs.
//! - [`check_query`](spargebra::limits::check_query) and
//!   [`check_update`](spargebra::limits::check_update) count the nodes of the parsed algebra,
//!   without recursing: graph patterns, triple patterns, path steps and expression nodes. More
//!   than [`MAX_NODES`] in a query, or in one operation of an update, is refused (#2441). The values of `VALUES`, `IN` lists of constants and the data
//!   of `INSERT DATA` do not count: those are lists that every step reads in a loop.
//!
//! The limits leave room on the stack of the threads the server and the command line run
//! queries on ([`QUERY_STACK`]); on such a stack 30,000 nodes of each shape still answered
//! when this was written. The default stack of a thread (2 MB) holds about 1,000 levels.
//!
//! A program that uses [`crate::Engine`] as a library (or through Python) and runs queries
//! on its own threads should give them a stack of [`QUERY_STACK`]
//! (`std::thread::Builder::stack_size`): on a 2 MB stack, a query of 3,000 triple patterns,
//! well within the limits, still aborts the process.

pub use spargebra::limits::{MAX_NESTING, MAX_NODES};

/// The stack size of a thread that parses, plans or evaluates queries: 256 MB of address
/// space, of which only what a query uses is ever touched.
pub const QUERY_STACK: usize = 256 << 20;

// Facade-X `slice=true` evaluates its pattern on a thread of its own: as deep a stack.
const _: () = assert!(tripletrail_fx::SLICE_STACK >= QUERY_STACK);
