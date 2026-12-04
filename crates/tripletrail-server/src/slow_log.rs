//! Where the time of a slow map, OGC, REST or GraphQL request went (#885), for the slow
//! query log (`--slow-query-ms`): its steps and the queries it ran inside, each with its time.

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The most steps one line lists one by one: the queries past them are summed as one step.
const MOST: usize = 50;

/// The steps of one request so far, shared by the threads that answer it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Steps(Arc<Mutex<Recorded>>);

#[derive(Debug, Default)]
struct Recorded {
    steps: Vec<Step>,
    /// Keep the text of each query (`--slow-query-internal-text`).
    texts: bool,
}

#[derive(Debug)]
struct Step {
    name: &'static str,
    ms: f64,
    /// How many times the step ran, its times summed.
    n: u32,
    hash: Option<u64>,
    text: Option<String>,
}

impl Steps {
    pub(crate) fn new(texts: bool) -> Self {
        Self(Arc::new(Mutex::new(Recorded {
            steps: Vec::new(),
            texts,
        })))
    }

    /// Runs `f` as the step `name`. A step that runs again (each facet read from an index)
    /// is one step with its times summed and `n`.
    pub(crate) fn time<T>(&self, name: &'static str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let out = f();
        self.add(name, started, None);
        out
    }

    /// Runs `f`, the query `text`, as a step with the query's hash.
    pub(crate) fn query<T>(&self, text: &str, f: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let out = f();
        self.add("query", started, Some(text));
        out
    }

    fn add(&self, name: &'static str, started: Instant, query: Option<&str>) {
        let ms = started.elapsed().as_secs_f64() * 1e3;
        let mut recorded = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let one_by_one = query.is_some() && recorded.steps.len() < MOST;
        if !one_by_one
            && let Some(step) = recorded
                .steps
                .iter_mut()
                .find(|s| s.name == name && s.hash.is_none())
        {
            step.ms += ms;
            step.n += 1;
            return;
        }
        let texts = recorded.texts;
        recorded.steps.push(Step {
            name,
            ms,
            n: 1,
            hash: query.filter(|_| one_by_one).map(crate::text_hash),
            text: query.filter(|_| one_by_one && texts).map(str::to_owned),
        });
    }

    /// The steps, in the order they ended, for the log line.
    pub(crate) fn json(&self) -> serde_json::Value {
        let recorded = self.0.lock().unwrap_or_else(|e| e.into_inner());
        recorded
            .steps
            .iter()
            .map(|s| {
                let mut out = serde_json::json!({
                    "step": s.name,
                    "ms": (s.ms * 100.0).round() / 100.0,
                });
                if s.n > 1 {
                    out["n"] = s.n.into();
                }
                if let Some(h) = s.hash {
                    out["query_hash"] = format!("{h:016x}").into();
                }
                if let Some(text) = &s.text {
                    out["text"] = text.clone().into();
                }
                out
            })
            .collect()
    }
}

/// A request's parameters as a JSON object; a parameter given more than once has its values
/// in a list.
pub(crate) fn params(query: &str) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for (k, v) in form_urlencoded::parse(query.as_bytes()) {
        match out.get_mut(k.as_ref()) {
            None => {
                out.insert(k.into_owned(), v.into_owned().into());
            }
            Some(serde_json::Value::Array(values)) => values.push(v.into_owned().into()),
            Some(one) => *one = serde_json::json!([one.take(), v]),
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_are_listed_one_by_one_and_other_steps_summed() {
        let steps = Steps::new(false);
        steps.time("facet index", || ());
        steps.query("SELECT * {}", || ());
        steps.time("facet index", || ());
        let json = steps.json();
        assert_eq!(json.as_array().unwrap().len(), 2, "{json}");
        assert_eq!(json[0]["step"], "facet index");
        assert_eq!(json[0]["n"], 2);
        assert_eq!(json[1]["step"], "query");
        assert_eq!(
            json[1]["query_hash"],
            format!("{:016x}", crate::text_hash("SELECT * {}"))
        );
        assert!(json[1].get("text").is_none(), "{json}");
    }

    #[test]
    fn the_queries_past_the_most_are_one_step() {
        let steps = Steps::new(true);
        for i in 0..MOST + 10 {
            steps.query(&format!("SELECT * {{}} LIMIT {i}"), || ());
        }
        let json = steps.json();
        let listed = json.as_array().unwrap();
        assert_eq!(listed.len(), MOST + 1, "{json}");
        assert_eq!(listed[0]["text"], "SELECT * {} LIMIT 0");
        assert_eq!(listed[MOST]["n"], 10);
        assert!(listed[MOST].get("query_hash").is_none(), "{json}");
    }

    #[test]
    fn a_repeated_parameter_is_a_list() {
        assert_eq!(
            params("bbox=1,2,3,4&f=a&f=b&f=c"),
            serde_json::json!({"bbox": "1,2,3,4", "f": ["a", "b", "c"]})
        );
    }
}
