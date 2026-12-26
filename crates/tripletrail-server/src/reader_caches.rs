//! What the REST and Search APIs, GraphQL and the shapes' SPARQL keep of a dataset (#1445): the
//! datasets the shapes give each view and reader (`rest.rs`), the GraphQL schemas made of them
//! (`rest/graphql.rs`), the Search page's class counts (`rest/search.rs`) and the history of the
//! shapes read so far (`shapes/history.rs`). They belong to the dataset's entry, as the map's
//! caches do ([`crate::map_state::MapState`], #584): dropped with it, counted in `/$/stats` as
//! `readerCaches`, and dropped under the dataset's memory quota after the map's caches and
//! before the engine's indexes (#583).

use std::sync::{Mutex, MutexGuard};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(crate) struct ReaderCaches {
    pub(crate) sets: Mutex<crate::rest::SetCache>,
    /// The REST API's, for data that REST writes have changed since (#2245), and the shapes that
    /// records are checked against.
    pub(crate) carried: Mutex<crate::rest::SetCache>,
    pub(crate) checks: Mutex<crate::rest::kept::CheckCache>,
    /// The keys of `sets` being made again on a thread after a write (#1466).
    pub(crate) refreshing: Mutex<std::collections::HashSet<crate::rest::SetKey>>,
    pub(crate) schemas: Mutex<crate::rest::graphql::SchemaCache>,
    pub(crate) counts: Mutex<crate::rest::search::CountCache>,
    /// The history of the dataset's shapes read so far, for `…/shapes/sparql` and
    /// `…/shapes/history`.
    pub(crate) history: Mutex<Option<crate::shapes::history::Read>>,
}

impl ReaderCaches {
    /// Roughly the bytes these caches hold (`readerCaches` in `/$/stats` and `/$/metrics`).
    pub(crate) fn bytes(&self) -> usize {
        crate::rest::sets_bytes(&lock(&self.sets))
            + crate::rest::sets_bytes(&lock(&self.carried))
            + lock(&self.checks)
                .values()
                .map(|(_, c)| c.bytes())
                .sum::<usize>()
            + crate::rest::graphql::schemas_bytes(&lock(&self.schemas))
            + crate::rest::search::counts_bytes(&lock(&self.counts))
            + lock(&self.history)
                .as_ref()
                .map_or(0, crate::shapes::history::Read::bytes)
    }

    /// Drops these caches until they hold at most `target` bytes, cheapest to make again first:
    /// the GraphQL schemas, then the datasets, then the class counts (a count may take a
    /// query per class), then the shapes history (read again from all its files). Answers what went, by its name in the log.
    pub(crate) fn shrink(&self, target: usize) -> Vec<&'static str> {
        let steps: [(&'static str, &dyn Fn()); 4] = [
            ("graphqlSchemas", &|| lock(&self.schemas).clear()),
            ("apiSets", &|| {
                lock(&self.sets).clear();
                lock(&self.carried).clear();
                lock(&self.checks).clear();
            }),
            ("searchCounts", &|| lock(&self.counts).clear()),
            ("shapesHistory", &|| *lock(&self.history) = None),
        ];
        let mut dropped = Vec::new();
        for (name, step) in steps {
            let before = self.bytes();
            if before <= target {
                break;
            }
            step();
            if self.bytes() < before {
                dropped.push(name);
            }
        }
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::lock;
    use std::sync::Arc;
    use std::time::Duration;

    /// Deleting a dataset frees what its REST, GraphQL and Search requests kept (#1445), which
    /// another dataset's caches never hold; and `shrink` drops all of it when asked to.
    #[test]
    fn deleting_a_dataset_frees_its_reader_caches() {
        use tripletrail::Engine;
        use tripletrail::oxigraph::io::RdfFormat;
        let engine = Engine::new_tripletrail();
        engine
            .load(
                RdfFormat::Turtle,
                "@prefix ex: <http://example.com/> .\n\
                 @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
                 ex:a a ex:Station ; rdfs:label \"Aalst\" .\n\
                 ex:b a ex:Station ; rdfs:label \"Brugge\" .\n"
                    .as_bytes(),
            )
            .unwrap();
        let server = crate::Server::bind(
            "127.0.0.1:0",
            vec![
                ("kg".to_owned(), engine),
                ("other".to_owned(), Engine::new_tripletrail()),
            ],
            crate::Options {
                threads: 2,
                admin_token: Some("t".to_owned()),
                ..crate::Options::default()
            },
        )
        .unwrap();
        let base = format!("http://{}", server.address());
        let state = Arc::clone(&server.state);
        server.spawn();
        let fill = || {
            let r = ureq::get(&format!("{base}/kg/api/v1")).call().unwrap();
            assert_eq!(r.status(), 200);
            let r = ureq::get(&format!("{base}/kg/search/classes"))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            let r = ureq::post(&format!("{base}/kg/graphql"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"query": "{ __typename }"}"#)
                .unwrap();
            assert_eq!(r.status(), 200);
        };
        fill();
        let entry = Arc::clone(&state.registry.read().unwrap().datasets["kg"]);
        let other = Arc::clone(&state.registry.read().unwrap().datasets["other"]);
        assert!(!lock(&entry.readers.sets).is_empty(), "the datasets kept");
        assert!(!lock(&entry.readers.schemas).is_empty(), "a schema kept");
        assert!(!lock(&entry.readers.counts).is_empty(), "the counts kept");
        // A history read (an in-memory dataset has no shapes folder, so one of its own).
        let dir = tripletrail_testdir::tempdir("reader-caches-history");
        let folder = dir.join("shapes");
        crate::shapes::history::record(
            &folder,
            crate::shapes::history::Change::new("files", None),
            &tripletrail::oxigraph::model::Graph::new(),
            &tripletrail::oxigraph::model::Graph::new(),
            crate::shapes::history::Made::Version {
                made: 1,
                from: None,
            },
        );
        crate::shapes::history::with_graph(&entry.readers.history, &folder, |_| ());
        assert!(lock(&entry.readers.history).is_some(), "the history kept");
        assert!(entry.readers.bytes() > 0);
        assert_eq!(other.readers.bytes(), 0);
        assert_eq!(
            entry.readers.shrink(0),
            ["graphqlSchemas", "apiSets", "searchCounts", "shapesHistory"]
        );
        assert_eq!(entry.readers.bytes(), 0);

        fill();
        let sets = lock(&entry.readers.sets)
            .values()
            .map(|(_, s)| Arc::downgrade(s))
            .next()
            .unwrap();
        let counting = lock(&entry.readers.counts)
            .values()
            .map(|(_, c, _)| Arc::downgrade(c))
            .next()
            .unwrap();
        drop(other);
        let kept = Arc::downgrade(&entry);
        drop(entry);
        let r = ureq::delete(&format!("{base}/$/datasets/kg"))
            .set("Authorization", "Bearer t")
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while kept.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the entry is still held"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            sets.upgrade().is_none(),
            "the datasets outlived their dataset"
        );
        assert!(
            counting.upgrade().is_none(),
            "the counts outlived their dataset"
        );
    }
}
