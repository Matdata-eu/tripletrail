//! A row filter brought up to date after a write judges again only the triple terms the write
//! or the compiler's changes reach (#251), and hides what a filter compiled anew hides. The
//! compiler here is a small stand-in for the enterprise one, written the same way: it clones
//! the earlier filter, forgets what the write touched and the nodes that depend on it, and
//! judges those again.

use std::sync::Arc;
use tripletrail::oxigraph::model::{Graph, NamedNode, NamedNodeRef, Term, TermRef};
use tripletrail::store::{Dataset, Snapshot, TermId};
use tripletrail::{Engine, Error, RowCompiler, RowFilter, RowRule, RowRules, RowShapes};

const EX: &str = "http://example.org/";

fn ex(local: &str) -> NamedNode {
    NamedNode::new_unchecked(format!("{EX}{local}"))
}

/// Hides an employee that is not public, or that works for a secret department.
struct Stand;

impl Stand {
    fn has(snapshot: &Snapshot, s: NamedNodeRef<'_>, p: &str, o: Option<TermRef<'_>>) -> bool {
        snapshot
            .quads_for_pattern(Some(s.into()), Some(ex(p).as_ref()), o, None)
            .next()
            .is_some()
    }

    fn hidden(snapshot: &Snapshot, node: &Term) -> bool {
        let Term::NamedNode(n) = node else {
            return false;
        };
        let rdf_type = NamedNode::new_unchecked("http://www.w3.org/1999/02/22-rdf-syntax-ns#type");
        let employee = ex("Employee");
        let typed = snapshot
            .quads_for_pattern(
                Some(n.as_ref().into()),
                Some(rdf_type.as_ref()),
                Some(employee.as_ref().into()),
                None,
            )
            .next()
            .is_some();
        if !typed {
            return false;
        }
        let yes = tripletrail::oxigraph::model::Literal::from(true);
        if !Self::has(snapshot, n.as_ref(), "public", Some(yes.as_ref().into())) {
            return true;
        }
        snapshot
            .quads_for_pattern(
                Some(n.as_ref().into()),
                Some(ex("worksFor").as_ref()),
                None,
                None,
            )
            .any(|q| match &q.object {
                Term::NamedNode(d) => {
                    Self::has(snapshot, d.as_ref(), "secret", Some(yes.as_ref().into()))
                }
                _ => false,
            })
    }

    fn judge_into(snapshot: &Snapshot, filter: &mut RowFilter, ids: &[u64]) {
        for &id in ids {
            if let Ok(node) = snapshot.term(TermId(id))
                && Self::hidden(snapshot, &node)
            {
                filter.hide_resource(TermId(id), true);
            }
        }
    }
}

impl RowCompiler for Stand {
    fn check(&self, _: &Graph, _: &[RowRule]) -> Result<(), String> {
        Ok(())
    }

    fn compile(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        _: &dyn Fn() -> bool,
    ) -> Result<RowFilter, Error> {
        let mut ids: Vec<u64> = snapshot
            .quads_for_pattern(None, None, None, None)
            .filter_map(|q| snapshot.term_id(q.subject.as_ref().into()))
            .map(|t| t.0)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut filter = RowFilter::new();
        Self::judge_into(snapshot, &mut filter, &ids);
        Ok(filter)
    }

    fn compile_incremental(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        before: &RowFilter,
        resources: &[u64],
        _: &[u64],
        _: &dyn Fn() -> bool,
    ) -> Result<Option<RowFilter>, Error> {
        // The employees of a touched department depend on it.
        let mut judged = resources.to_vec();
        for &id in resources {
            if let Ok(node) = snapshot.term(TermId(id)) {
                judged.extend(
                    snapshot
                        .quads_for_pattern(
                            None,
                            Some(ex("worksFor").as_ref()),
                            Some(node.as_ref()),
                            None,
                        )
                        .filter_map(|q| snapshot.term_id(q.subject.as_ref().into()))
                        .map(|t| t.0),
                );
            }
        }
        judged.sort_unstable();
        judged.dedup();
        let mut filter = before.clone();
        filter.forget(&judged);
        Self::judge_into(snapshot, &mut filter, &judged);
        Ok(Some(filter))
    }

    fn judge(
        &self,
        snapshot: &Snapshot,
        _: &RowRules,
        resources: &[u64],
        _: &dyn Fn() -> bool,
    ) -> Result<RowFilter, Error> {
        let mut filter = RowFilter::new();
        Self::judge_into(snapshot, &mut filter, resources);
        Ok(filter)
    }

    fn judge_editable(
        &self,
        _: &Snapshot,
        _: &RowRules,
        _: &[u64],
        _: &dyn Fn() -> bool,
    ) -> Result<Option<RowFilter>, Error> {
        Ok(None)
    }
}

/// Random writes of employees, departments and triple terms about them (nested too): after
/// each, the filter brought up to date hides exactly what one compiled anew hides.
#[test]
fn a_filter_brought_up_to_date_hides_the_triple_terms_a_new_one_hides() {
    tripletrail::install_row_compiler(Box::new(Stand));
    let engine = Engine::new_tripletrail();
    let rules = RowRules {
        shapes: Arc::new(RowShapes::new(Graph::new())),
        rules: vec![RowRule::VisibleIf {
            shape: ex("Shape").into(),
            references: true,
        }],
        agent: None,
        graphs: None,
    };
    let mut setup = format!("PREFIX : <{EX}> INSERT DATA {{\n");
    for e in 0..12 {
        setup.push_str(&format!(
            ":e{e} a :Employee ; :salary {e} ; :worksFor :d{} .\n",
            e % 3
        ));
        if e % 2 == 0 {
            setup.push_str(&format!(":e{e} :public true .\n"));
        }
        setup.push_str(&format!(":r{e} :about <<( :e{e} :salary {e} )>> .\n"));
    }
    setup.push_str(":d1 :secret true .\n}");
    engine.update(&setup).unwrap();
    let Dataset::TripleTrail(store) = engine.store() else {
        panic!("a tripletrail store");
    };
    let check = |step: &str| {
        let snapshot = store.snapshot();
        let kept = engine.row_filter_for(&snapshot, &rules).unwrap();
        let fresh = engine.compile_row_rules(&rules).unwrap();
        assert!(*kept == fresh, "{step}:\nkept {kept:?}\nfresh {fresh:?}");
    };
    check("setup");
    // A small linear congruential generator: the same writes on every run.
    let mut seed: u64 = 251;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for step in 0..300 {
        let (e, f, d, k) = (next(12), next(12), next(3), next(5));
        let verb = if next(3) == 0 { "DELETE" } else { "INSERT" };
        let data = match next(7) {
            0 => format!(":e{e} :public true"),
            1 => format!(":d{d} :secret true"),
            2 => format!(":e{e} :worksFor :d{d}"),
            3 => format!(":r{e} :about <<( :e{f} :salary {k} )>>"),
            4 => format!(":r{e} :about <<( :e{f} :says <<( :e{e} :salary {k} )>> )>>"),
            5 => format!(":r{e} :about <<( :d{d} :head :e{f} )>>"),
            _ => format!(":e{e} a :Employee"),
        };
        let update = format!("PREFIX : <{EX}> {verb} DATA {{ {data} }}");
        engine.update(&update).unwrap();
        check(&format!("{step}: {update}"));
    }
}
