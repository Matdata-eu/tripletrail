//! Bringing a profile up to date after a write, for a view under row rules (enterprise#360).
//!
//! Most of a profile comes from a sample of each class, which costs the same on any dataset.
//! Four things are told from every instance: whether a property has one value on each, the
//! values of a code list, and whether the class is an umbrella or holds geometry nodes. What
//! those reads found is kept beside the profile, with an instance that shows it where one does.
//! After a write, only the resources it touched and those that the rules now hide or show are
//! read; where that cannot tell, the class is read whole again.

use super::{MAX_LISTED_VALUES, Profiler};
use crate::Error;
use oxigraph::model::{NamedNode, NamedOrBlankNode};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tripletrail_store::{Dataset, GraphSelector, Kind, RowFilter, Snapshot, TermId};

/// Resources followed at most: past it the classes are read whole.
const MAX_TOUCHED: usize = 1_000;
/// Quads read at most to find the resources to follow, or an instance that has a value.
const MAX_READ: usize = 10_000;

/// What the reads of whole classes found, for one view.
pub(super) struct Whole {
    epoch: u64,
    rows: Arc<RowFilter>,
    classes: HashMap<NamedNode, ClassWhole>,
}

#[derive(Default)]
struct ClassWhole {
    /// By property, an instance with two values (`None`: each has at most one).
    single: HashMap<NamedNode, Option<TermId>>,
    /// By property, whether it is a code list, and its values; of one that is none, enough of
    /// them to show it.
    lists: HashMap<NamedNode, (bool, HashSet<TermId>)>,
    umbrella: Option<Umbrella>,
    nodes: Option<Nodes>,
}

/// What the read for [`super::ClassProfile::umbrella`] found.
#[derive(Clone)]
pub(super) enum Umbrella {
    /// Every instance has another type; the other types seen.
    Yes(HashSet<NamedNode>),
    /// An instance that has none, or one that is not narrower.
    No(NamedOrBlankNode),
}

/// What the read for [`super::ClassProfile::geometry_nodes`] found.
#[derive(Clone, Copy)]
pub(super) enum Nodes {
    /// Every instance is held or blank; one that is held, if any.
    Held(Option<TermId>),
    /// An instance that is neither.
    Loose(TermId),
}

/// What a profile being made keeps for the next one, and what it follows from the last.
pub(super) struct Follow {
    now: RefCell<Whole>,
    before: Option<(Arc<Whole>, Vec<TermId>)>,
}

impl Follow {
    /// For a profile of `view`; `before`: what the profile of an earlier generation found.
    pub(super) fn new(store: &Dataset, view: &Snapshot, before: Option<(u64, Arc<Whole>)>) -> Self {
        let whole = Whole {
            epoch: view.data_epoch(),
            // None when the rules hide nothing.
            rows: view.rows().cloned().unwrap_or_default(),
            classes: HashMap::new(),
        };
        let before = before.and_then(|(generation, before)| {
            let touched = touched(store, view, &whole, generation, &before)?;
            Some((before, touched))
        });
        Self {
            now: RefCell::new(whole),
            before,
        }
    }

    /// Whether there is an earlier profile to follow.
    pub(super) fn follows(&self) -> bool {
        self.before.is_some()
    }

    pub(super) fn done(self) -> Whole {
        self.now.into_inner()
    }

    fn keep(&self, class: &NamedNode, set: impl FnOnce(&mut ClassWhole)) {
        set(self
            .now
            .borrow_mut()
            .classes
            .entry(class.clone())
            .or_default());
    }

    pub(super) fn keep_single(&self, class: &NamedNode, p: &NamedNode, two: Option<TermId>) {
        self.keep(class, |c| {
            c.single.insert(p.clone(), two);
        });
    }

    pub(super) fn keep_list(
        &self,
        class: &NamedNode,
        p: &NamedNode,
        list: bool,
        values: HashSet<TermId>,
    ) {
        self.keep(class, |c| {
            c.lists.insert(p.clone(), (list, values));
        });
    }

    pub(super) fn keep_umbrella(&self, class: &NamedNode, umbrella: Umbrella) {
        self.keep(class, |c| c.umbrella = Some(umbrella));
    }

    pub(super) fn keep_nodes(&self, class: &NamedNode, nodes: Nodes) {
        self.keep(class, |c| c.nodes = Some(nodes));
    }

    fn of(&self, class: &NamedNode) -> Option<(&ClassWhole, &[TermId])> {
        let (before, touched) = self.before.as_ref()?;
        Some((before.classes.get(class)?, touched))
    }

    /// Whether every instance of the class has at most one value of `p`. `two` tells an
    /// instance that has more.
    pub(super) fn single(
        &self,
        class: &NamedNode,
        p: &NamedNode,
        two: impl Fn(TermId) -> bool,
    ) -> Option<bool> {
        let (before, touched) = self.of(class)?;
        let found = match before.single.get(p)? {
            Some(shown) => Some(*shown).filter(|s| two(*s)).map(Some)?,
            None => touched.iter().copied().find(|s| two(*s)),
        };
        self.keep_single(class, p, found);
        Some(found.is_none())
    }

    /// The values of `p` on the instances of the class, when it was a code list; else enough of
    /// them to show that it is none. `objects`: [`Profiler::list_reader`].
    pub(super) fn list(
        &self,
        class: &NamedNode,
        p: &NamedNode,
        objects: impl Fn(Option<TermId>, Option<TermId>, usize) -> Option<Vec<TermId>>,
    ) -> Option<HashSet<TermId>> {
        let (before, touched) = self.of(class)?;
        let (list, values) = before.lists.get(p)?;
        let mut now = HashSet::with_capacity(values.len());
        for v in values {
            if !objects(None, Some(*v), 1)?.is_empty() {
                now.insert(*v);
            } else if !list {
                // What showed that it is none is gone.
                return None;
            }
        }
        if *list {
            for s in touched {
                now.extend(objects(Some(*s), None, MAX_LISTED_VALUES + 1)?);
                if now.len() > MAX_LISTED_VALUES {
                    break;
                }
            }
        }
        Some(now)
    }

    /// Whether the class is an umbrella. `fails` tells an instance that shows it is not, and
    /// adds the other types it reads; `narrower` whether a type is narrower than the class.
    pub(super) fn umbrella(
        &self,
        class: &NamedNode,
        term: impl Fn(TermId) -> Result<Option<NamedOrBlankNode>, Error>,
        narrower: impl Fn(&NamedNode) -> bool,
        mut fails: impl FnMut(&NamedOrBlankNode, &mut HashSet<NamedNode>) -> Result<bool, Error>,
    ) -> Result<Option<bool>, Error> {
        let Some((before, touched)) = self.of(class) else {
            return Ok(None);
        };
        let found = match &before.umbrella {
            Some(Umbrella::No(shown)) if fails(shown, &mut HashSet::new())? => {
                Umbrella::No(shown.clone())
            }
            Some(Umbrella::Yes(types)) if types.iter().all(&narrower) => {
                let mut types = types.clone();
                let mut not = None;
                for id in touched {
                    if let Some(s) = term(*id)?
                        && fails(&s, &mut types)?
                    {
                        not = Some(s);
                        break;
                    }
                }
                not.map_or(Umbrella::Yes(types), Umbrella::No)
            }
            _ => return Ok(None),
        };
        let yes = matches!(found, Umbrella::Yes(_));
        self.keep_umbrella(class, found);
        Ok(Some(yes))
    }

    /// Whether the class holds geometry nodes. `member` tells its instances, `held` those that
    /// are another resource's geometry.
    pub(super) fn nodes(
        &self,
        class: &NamedNode,
        member: impl Fn(TermId) -> bool,
        held: impl Fn(TermId) -> bool,
    ) -> Option<bool> {
        let (before, touched) = self.of(class)?;
        let loose = |id: TermId| id.kind() != Kind::Blank && member(id) && !held(id);
        let found = match before.nodes? {
            Nodes::Loose(shown) if loose(shown) => Nodes::Loose(shown),
            Nodes::Held(Some(shown)) if member(shown) && held(shown) => touched
                .iter()
                .copied()
                .find(|id| loose(*id))
                .map_or(Nodes::Held(Some(shown)), Nodes::Loose),
            _ => return None,
        };
        self.keep_nodes(class, found);
        Some(matches!(found, Nodes::Held(Some(_))))
    }
}

impl Profiler<'_> {
    /// The reads of [`Follow::list`]: the first objects, as many as asked, of the quads of `p`
    /// with this subject or object that `member` takes, by their subject and graph. `None` when
    /// that takes too long.
    pub(super) fn list_reader(
        ids: &Snapshot,
        p: TermId,
        member: impl Fn(TermId, TermId) -> bool,
    ) -> impl Fn(Option<TermId>, Option<TermId>, usize) -> Option<Vec<TermId>> {
        move |s, o, most| {
            let mut out = Vec::new();
            let quads = ids.quad_ids_for_pattern(s, Some(p), o, GraphSelector::All);
            for (read, [s, _, o, g]) in quads.enumerate() {
                if read >= MAX_READ {
                    return None;
                }
                if !out.contains(&o) && member(s, g) {
                    out.push(o);
                    if out.len() >= most {
                        break;
                    }
                }
            }
            Some(out)
        }
    }
}

/// The resources whose quads in `view` may differ from those in the view of `before`, made at
/// `generation`, as subjects or as objects: those of the quads written since, and for a resource
/// that the rules now hide or show those it links to and from. `None` when that is not known, or
/// they are too many.
fn touched(
    store: &Dataset,
    view: &Snapshot,
    now: &Whole,
    generation: u64,
    before: &Whole,
) -> Option<Vec<TermId>> {
    let Dataset::TripleTrail(store) = store else {
        return None;
    };
    // An online compaction gives every term another id.
    if now.epoch != before.epoch {
        return None;
    }
    let triples = store.changed_between(generation, view.generation()?)?;
    let mut out: HashSet<u64> = triples.iter().flat_map(|t| [t[0], t[2]]).collect();
    let turned = now.rows.changed_since(&before.rows, MAX_TOUCHED)?;
    let all = view.clone().with_rows(None);
    let mut read = 0;
    for id in turned {
        let id = Some(TermId(id));
        for q in all
            .quad_ids_for_pattern(id, None, None, GraphSelector::All)
            .chain(all.quad_ids_for_pattern(None, None, id, GraphSelector::All))
        {
            read += 1;
            if read > MAX_READ {
                return None;
            }
            out.extend([q[0].0, q[2].0]);
        }
    }
    (out.len() <= MAX_TOUCHED).then(|| out.into_iter().map(TermId).collect())
}
