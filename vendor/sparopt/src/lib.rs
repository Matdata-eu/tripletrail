#![cfg_attr(doc, doc = include_str!("../README.md"))]
#![doc(test(attr(deny(warnings))))]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]

pub use crate::optimizer::Optimizer;
// tripletrail: the choice between a hash join and lookups per row (#2231).
#[cfg(feature = "sep-0006")]
pub use crate::optimizer::hash_join_is_cheaper;

pub mod algebra;
// tripletrail: cardinality estimates from the data.
pub mod estimate;
mod optimizer;
mod type_inference;
