#![cfg_attr(doc, doc = include_str!("../README.md"))]
#![doc(test(attr(deny(warnings))))]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]
#![doc(html_logo_url = "https://raw.githubusercontent.com/oxigraph/oxigraph/main/logo.svg")]

pub mod algebra;
mod explain;
pub mod limits;
mod parser;
mod query;
pub mod term;
mod update;

pub use parser::{SparqlParser, SparqlSyntaxError, unescape_unicode_codepoints};
pub use query::*;
pub use update::*;

/// tripletrail: the variables of the `INSERT … WHERE` that `COPY`, `MOVE` and `ADD` become
/// (#782). No query can name them (`-` is not allowed in a variable name), so an engine can
/// tell these operations from an update written the same way.
pub const COPY_VARIABLES: [&str; 3] = ["copy-s", "copy-p", "copy-o"];

/// tripletrail: the XPath function that resolves its first argument, an IRI or its text, against
/// its second. `IRI(e)` in an update takes it after a `BASE` that is not the first one (#2175).
pub const RESOLVE_URI: &str = "http://www.w3.org/2005/xpath-functions#resolve-uri";

/// tripletrail: what a copy from a named graph was written as, told by the name of its subject
/// variable (#2077): the engine leaves the target of a `COPY` or `MOVE` alone when the source
/// does not exist, and without `SILENT` such a copy is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CopyFrom {
    /// `COPY` and `MOVE`, which a `DROP SILENT` of the target precedes; not `ADD`.
    pub replaces: bool,
    pub silent: bool,
}

impl CopyFrom {
    /// The subject variable of such a copy.
    pub fn subject(self) -> &'static str {
        match (self.replaces, self.silent) {
            (true, true) => COPY_VARIABLES[0],
            (true, false) => "copy-s-strict",
            (false, true) => "add-s",
            (false, false) => "add-s-strict",
        }
    }

    /// The copy whose subject variable has this name.
    pub fn of_subject(name: &str) -> Option<Self> {
        [(true, true), (true, false), (false, true), (false, false)]
            .into_iter()
            .map(|(replaces, silent)| Self { replaces, silent })
            .find(|c| c.subject() == name)
    }
}
