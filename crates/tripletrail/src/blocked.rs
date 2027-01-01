//! What a user is told of a `SERVICE` call to another server that isn't made (#2656): the
//! endpoint, the rule, and who can change it. Never the list itself.

/// How the messages go on after `SERVICE <endpoint>`: a server answers these with 403.
const WAS_BLOCKED: &str = " was blocked: ";

/// The message for an endpoint that the server's list does not have, or for any without a list.
pub(crate) fn not_listed(endpoint: &str) -> String {
    format!(
        "SERVICE <{endpoint}>{WAS_BLOCKED}this endpoint is not on the server's list of allowed \
         endpoints (rule: not listed). An administrator can add it with --service-allow."
    )
}

/// The message for the server's own address, at a path that no query may call.
#[cfg(feature = "remote-service")]
pub(crate) fn own_address(endpoint: &str) -> String {
    format!(
        "SERVICE <{endpoint}>{WAS_BLOCKED}of this server itself, only the query endpoint of a \
         dataset can be called, /{{dataset}}/sparql (rule: own address)."
    )
}

/// What a caller's access is limited to.
#[derive(Clone, Copy)]
pub(crate) enum Limit {
    Graphs,
    Rows,
}

impl Limit {
    fn of(self) -> &'static str {
        match self {
            Limit::Graphs => "graphs",
            Limit::Rows => "rows",
        }
    }

    /// Why the query or update `text` of such a caller is refused for its services.
    pub(crate) fn refusal(self, text: &str, built_in: &str) -> crate::Error {
        match remote_service(text) {
            Some(endpoint) => crate::Error::Forbidden(format!(
                "SERVICE {endpoint}{WAS_BLOCKED}your access is limited to some {}, and such callers \
                 may not send data to other servers (rule: limited access).",
                self.of()
            )),
            None => crate::Error::Request(format!("SERVICE is not available {built_in}")),
        }
    }
}

/// The first service in `text`, a query or update as `spargebra` writes it, that is another
/// server, or may be one: `<http://…>` or `?endpoint`.
fn remote_service(text: &str) -> Option<&str> {
    text.split("SERVICE ").skip(1).find_map(|rest| {
        let rest = rest.strip_prefix("SILENT ").unwrap_or(rest);
        if let Some(variable) = rest.strip_prefix('?') {
            let end = variable
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(variable.len());
            return Some(&rest[..=end]);
        }
        let end = rest.starts_with('<').then(|| rest.find('>')).flatten()?;
        let iri = &rest[1..end];
        // The built-in services are named there.
        let remote = (iri.starts_with("http://") || iri.starts_with("https://"))
            && !iri.starts_with("http://w3id.org/tripletrail/");
        remote.then(|| &rest[..=end])
    })
}

/// Whether `message`, of a query or update that failed, says that a `SERVICE` of its own was
/// blocked. An endpoint's answer, which comes after the name of the endpoint, doesn't count.
pub fn says_blocked(message: &str) -> bool {
    after_service(message).is_some_and(|rest| rest.starts_with(WAS_BLOCKED))
}

/// What `message` says after the first `SERVICE <endpoint>` in it.
fn after_service(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once("SERVICE <")?;
    Some(rest.split_once('>')?.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_remote_service() {
        let first = |query: &str| {
            let query = spargebra::SparqlParser::new().parse_query(query).unwrap();
            remote_service(&query.to_string()).map(str::to_owned)
        };
        for (query, expected) in [
            (
                "SELECT * { SERVICE <https://e.org/s> { ?s ?p ?o } }",
                "<https://e.org/s>",
            ),
            (
                "SELECT * { SERVICE SILENT <https://e.org/s> { ?s ?p ?o } }",
                "<https://e.org/s>",
            ),
            (
                "SELECT * { ?s ?p ?ep_1 SERVICE ?ep_1 { ?a ?b ?c } }",
                "?ep_1",
            ),
            (
                "SELECT * { ?s ?p ?o FILTER EXISTS { SERVICE <http://e.org/s> { ?s ?p ?o } } }",
                "<http://e.org/s>",
            ),
            (
                "SELECT * { SERVICE <http://w3id.org/tripletrail/window> { SERVICE <http://e.org/s> { ?s ?p ?o } } }",
                "<http://e.org/s>",
            ),
        ] {
            assert_eq!(first(query).as_deref(), Some(expected), "{query}");
        }
        for query in [
            "SELECT * { SERVICE <http://w3id.org/tripletrail/path> { ?s ?p ?o } }",
            "SELECT * { SERVICE <x-sparql-anything:table=t> { ?s ?p ?o } }",
            "SELECT * { ?s ?p ?o }",
        ] {
            assert_eq!(first(query), None, "{query}");
        }
    }

    #[test]
    fn only_the_servers_own_word_counts() {
        let blocked = not_listed("https://e.org/s");
        assert!(says_blocked(&blocked));
        assert!(says_blocked(&format!("the query failed: {blocked}")));
        assert!(!says_blocked(&format!(
            "SERVICE <https://other.org/s>: HTTP 403: {blocked}"
        )));
    }
}
