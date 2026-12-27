//! Every path the server answers, as one table (#402), so that a test can list them.
//!
//! `tests/leaks.rs` asks each of these routes as a caller who may read only some of the data,
//! of two servers, one holding more than the caller may see, and fails when a route is neither
//! asked there nor exempted with a reason. A new endpoint is therefore an entry here and one in
//! the leak suite. The same test reads the match arms of the routers below (`admin.rs`,
//! `workspace.rs`, `rdf4j.rs`) and fails when one of them is not in this table.
//!
//! A pattern is a path whose segments are literal, `{}` (any one segment) or a last `**` (any
//! rest, also none): the dataset's sub-routers (OGC API, tiles, the REST API, import) and the
//! admin sub-routers (access, shapes, replication, the web UI's files) are one entry each.

/// The services of a dataset, at `/{ds}/{service}` (and at `/{service}` when the server has
/// one dataset).
pub(crate) const DATASET_SERVICES: [&str; 15] = [
    "sparql",
    "query",
    "update",
    "data",
    "get",
    "explain",
    "why-empty",
    "void",
    "describe",
    "graphql",
    "shacl",
    "patch",
    "mcp",
    "examples",
    "data-shape",
];

/// The services of a dataset with paths below them, at `/{ds}/{service}/…`.
pub(crate) const DATASET_TREES: [&str; 5] = ["ogc", "tiles", "api", "search", "import"];

/// What `/{ds}/search/{what}` answers.
pub(crate) const SEARCH: [&str; 8] = [
    "labels", "classes", "graphs", "results", "sparql", "values", "similar", "vectors",
];

/// The routes below `/$/` (`admin.rs`).
const ADMIN: &[&str] = &[
    "/$/ping",
    "/$/ready",
    "/$/role/{}",
    "/$/status",
    "/$/replication/{}/**",
    "/$/server",
    "/$/license",
    "/$/access/**",
    "/$/metrics",
    "/$/limits",
    "/$/limits/{}",
    "/$/datasets",
    "/$/datasets/{}",
    "/$/datasets/{}/profile",
    "/$/datasets/{}/shapes/**",
    "/$/datasets/{}/validate",
    "/$/datasets/{}/infer",
    "/$/datasets/{}/swap",
    "/$/datasets/{}/snapshot",
    "/$/datasets/{}/entailment",
    "/$/datasets/{}/empty-collections",
    "/$/datasets/{}/generated-shapes",
    "/$/datasets/{}/on-violation",
    "/$/datasets/{}/upgrade",
    "/$/backup/{}",
    "/$/compact/{}",
    "/$/sleep",
    "/$/logs",
    "/$/validate/{}",
    "/$/digest/{}",
    "/$/diff/{}",
    "/$/backups-list",
    "/$/backups/{}/verify",
    "/$/tasks",
    "/$/tasks/{}",
    "/$/stats",
    "/$/stats/{}",
    "/$/ui/**",
    // Browser sign-in (#198), before the admin router.
    "/$/sso/**",
];

/// The routes of the Workbench's workspaces (`workspace.rs`).
const WORKSPACES: &[&str] = &[
    "/$/workspaces",
    "/$/workspaces/{}",
    "/$/workspaces/{}/history",
    "/$/workspaces/{}/history/{}",
    "/$/workspaces/{}/pull",
    "/$/workspaces/{}/files/**",
    "/$/workspaces/{}/sample",
    "/$/workspaces/{}/overlay/**",
    "/$/workspaces/{}/validate",
    "/$/workspaces/{}/infer",
    "/$/workspaces/{}/reason",
    "/$/workspaces/{}/reason/why",
    "/$/workspaces/{}/check",
    "/$/workspaces/{}/tests",
    "/$/workspaces/{}/pipeline",
    "/$/workspaces/{}/pipeline/export",
    "/$/workspaces/{}/pipeline/blame",
    "/$/workspaces/{}/pipeline/{}/complete",
    // The SPARQL services of a workspace, and of a pipeline step's store.
    "/$/workspaces/{}/{}",
    "/$/workspaces/{}/pipeline/{}/{}",
];

/// The RDF4J REST API (`rdf4j.rs`), also below `/rdf4j-server/`.
const RDF4J: &[&str] = &["/protocol", "/repositories", "/repositories/{}/**"];

/// Every route the server answers, as patterns.
pub fn routes() -> Vec<String> {
    let mut all: Vec<String> = vec!["/".to_owned(), "/{}".to_owned()];
    all.extend(DATASET_SERVICES.iter().map(|s| format!("/{{}}/{s}")));
    for tree in DATASET_TREES {
        if tree == "search" {
            all.extend(SEARCH.iter().map(|s| format!("/{{}}/search/{s}")));
        } else {
            all.push(format!("/{{}}/{tree}/**"));
        }
    }
    all.extend([
        "/.well-known/void".to_owned(),
        "/.well-known/dcat".to_owned(),
    ]);
    all.extend(
        ADMIN
            .iter()
            .chain(WORKSPACES)
            .chain(RDF4J)
            .map(|s| (*s).to_owned()),
    );
    // The tools app (`--ui tools`, #1334), before the datasets.
    all.push("/~/**".to_owned());
    // Any other path, a dataset's own IRI under its `--base-iri` (Linked Data, #141).
    all.push("/**".to_owned());
    all
}

/// Whether `path` (without its query string) is one of `pattern`'s paths.
pub fn matches(pattern: &str, path: &str) -> bool {
    let want: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let got: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let mut i = 0;
    for w in &want {
        if *w == "**" {
            return true;
        }
        match got.get(i) {
            Some(g) if *w == "{}" || w == g => i += 1,
            _ => return false,
        }
    }
    i == got.len()
}

/// The route that answers `path`: of the patterns it matches, the one with the most literal
/// segments, then the longest (so `/**`, Linked Data, only for the paths nothing else takes).
pub fn route_of(path: &str) -> Option<String> {
    let path = path.split('?').next().unwrap_or_default();
    let score = |p: &str| {
        let segs: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
        let literal = segs.iter().filter(|s| !matches!(**s, "{}" | "**")).count();
        let any = segs.iter().filter(|s| **s == "{}").count();
        (literal, any, !segs.contains(&"**"))
    };
    routes()
        .into_iter()
        .filter(|p| matches(p, path))
        .max_by_key(|p| score(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(matches("/{}/search/labels", "/ds/search/labels"));
        assert!(!matches("/{}/search/labels", "/ds/search/labels/x"));
        assert!(matches("/$/datasets/{}/shapes/**", "/$/datasets/ds/shapes"));
        assert!(matches(
            "/$/datasets/{}/shapes/**",
            "/$/datasets/ds/shapes/a/b"
        ));
        assert!(matches("/", "/"));
        assert!(!matches("/", "/ds"));
        assert!(matches("/**", "/id/x"));
        assert_eq!(
            route_of("/ds/sparql?query=x").as_deref(),
            Some("/{}/sparql")
        );
        assert_eq!(route_of("/$/stats/ds").as_deref(), Some("/$/stats/{}"));
        assert_eq!(
            route_of("/$/workspaces/w/query").as_deref(),
            Some("/$/workspaces/{}/{}")
        );
        assert_eq!(
            route_of("/$/workspaces/w/history").as_deref(),
            Some("/$/workspaces/{}/history")
        );
        assert_eq!(route_of("/id/x").as_deref(), Some("/**"));
        assert_eq!(route_of("/ds").as_deref(), Some("/{}"));
        assert_eq!(route_of("/").as_deref(), Some("/"));
        assert_eq!(
            route_of("/ds/ogc/collections").as_deref(),
            Some("/{}/ogc/**")
        );
        let all = routes();
        let unique: std::collections::BTreeSet<&String> = all.iter().collect();
        assert_eq!(unique.len(), all.len(), "a route twice");
    }
}
