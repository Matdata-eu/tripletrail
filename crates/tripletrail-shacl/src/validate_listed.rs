//! Checks of recursive shapes (#2559), and of shapes nested so deep that the stack would not
//! hold them.
//!
//! SHACL leaves the meaning of recursive shapes open. Here a node conforms to a recursive shape
//! unless its data shows that it does not: two persons who know each other are both valid when
//! a person's acquaintances must be valid persons and nothing else is wrong. In other words,
//! the answer is the largest set of nodes and shapes that agrees with every constraint.
//!
//! So a check of a node against such a shape is an entry of a list. Every entry starts with
//! the answer "conforms"; the entries are checked one after the other, each with the answers
//! the others have at that time, and an entry whose answer turns has those that read it checked
//! again. No answer turns back, so this ends, with one answer whatever the order. Only then are
//! the answers kept as facts, for the next focus nodes too: until then one may hang on another
//! that turns.
//!
//! Where a recursive shape refers to itself through `sh:not`, `sh:xone`, `sh:qualifiedMaxCount`
//! or the siblings of `sh:qualifiedValueShapesDisjoint`, an answer that turns could turn others
//! back. So there are two answers for each node and shape: whether it *may* conform, which
//! starts with yes, and whether it *must*, which starts with no. A negation asks for the other
//! one: a node may conform to "not S" unless it must conform to S. Both only turn once. A
//! node that may conform, conforms.

use super::{MAX_REMEMBERED, Validator};
use crate::shapes::ShapeId;
use oxigraph::model::Term;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use tripletrail_store::TermId;

/// How many lists may wait for another: one is made where a negation needs the final answer of
/// another recursive shape. Deeper, it is read as part of the same recursion.
const MAX_LISTS: usize = 8;

/// From where a nested shape is asked for.
#[derive(Debug, Clone, Copy)]
pub(super) struct At {
    /// The shape that refers to it; `None` for the shape of a focus node.
    from: Option<ShapeId>,
    /// Whether the question is if the node must conform, rather than if it may.
    must: bool,
}

impl At {
    pub const TOP: Self = Self {
        from: None,
        must: false,
    };

    pub fn shape(from: ShapeId) -> Self {
        Self {
            from: Some(from),
            must: false,
        }
    }

    pub fn within(self, shape: ShapeId) -> Self {
        Self {
            from: Some(shape),
            must: self.must,
        }
    }

    /// What to ask where the answer is negated.
    pub fn negated(self) -> Self {
        Self {
            must: !self.must,
            ..self
        }
    }

    pub fn is_top(self) -> bool {
        self.from.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Node {
    Id(TermId),
    /// One that the store does not hold, or of a graph that is not read by ids.
    Term(Term),
}

/// A node, a shape, and whether the question is if it must conform.
type Question = (Node, ShapeId, bool);

struct Entry {
    question: Question,
    /// Whether the answer is no longer the one it started with.
    turned: bool,
    waiting: bool,
    /// The entries that read the answer.
    readers: Vec<u32>,
}

#[derive(Default)]
pub(super) struct List {
    entries: Vec<Entry>,
    numbers: FxHashMap<Question, u32>,
    waiting: VecDeque<u32>,
    /// The entry being checked.
    current: u32,
    /// `(entry, reader)`, so that a reader is noted once.
    reads: FxHashSet<(u32, u32)>,
    /// Answers of other shapes, which hang on entries that may still turn: they hold while one
    /// entry is checked, as none turns meanwhile.
    kept: FxHashMap<Question, bool>,
}

impl List {
    fn entry(&mut self, question: Question) -> u32 {
        if let Some(&n) = self.numbers.get(&question) {
            return n;
        }
        let n = self.entries.len() as u32;
        self.numbers.insert(question.clone(), n);
        self.entries.push(Entry {
            question,
            turned: false,
            waiting: true,
            readers: Vec::new(),
        });
        self.waiting.push_back(n);
        n
    }

    fn turn(&mut self, n: u32) {
        let entry = &mut self.entries[n as usize];
        entry.turned = true;
        for reader in std::mem::take(&mut entry.readers) {
            let e = &mut self.entries[reader as usize];
            if !e.turned && !e.waiting {
                e.waiting = true;
                self.waiting.push_back(reader);
            }
        }
    }
}

/// What a validator keeps for these checks.
#[derive(Default)]
pub(super) struct Listed {
    /// The final answers.
    facts: FxHashMap<Question, bool>,
    /// The lists being worked on: the last one, for which the others wait.
    lists: Vec<List>,
    /// Whether an answer was read that may still turn.
    open: bool,
}

impl Validator<'_> {
    /// The answer for a shape that is not listed: the one kept, or the one that `check` gives.
    /// It is then kept if `keep`: for the whole focus node, unless it hangs on an answer that
    /// may still turn.
    pub(super) fn kept_or(
        &self,
        keep: bool,
        node: impl Fn() -> Node,
        shape: ShapeId,
        at: At,
        check: impl FnOnce() -> bool,
    ) -> bool {
        if !keep {
            return check();
        }
        let key = (node(), shape);
        if let Some(&ok) = self.known.borrow().get(&key) {
            return ok;
        }
        let question = (key.0.clone(), shape, at.must);
        let before = {
            let mut listed = self.listed.borrow_mut();
            let kept = listed.lists.last().and_then(|l| l.kept.get(&question));
            if let Some(&ok) = kept {
                listed.open = true;
                return ok;
            }
            std::mem::take(&mut listed.open)
        };
        let ok = check();
        let mut listed = self.listed.borrow_mut();
        if self.halted.get() {
            return ok;
        }
        if !listed.open {
            listed.open = before;
            let mut known = self.known.borrow_mut();
            if known.len() < MAX_REMEMBERED {
                known.insert(key, ok);
            }
        } else if let Some(list) = listed.lists.last_mut()
            && list.kept.len() < MAX_REMEMBERED
        {
            list.kept.insert(question, ok);
        }
        ok
    }

    /// Whether `focus` conforms to a shape whose checks are listed ([`crate::recursion`]).
    pub(super) fn check_listed(&self, focus: &Term, shape: ShapeId, at: At) -> bool {
        let node = match self.focus_id(focus) {
            Some((_, id)) => Node::Id(id),
            None => Node::Term(focus.clone()),
        };
        self.answer(node, shape, at)
    }

    pub(super) fn check_listed_id(&self, focus: TermId, shape: ShapeId, at: At) -> bool {
        self.answer(Node::Id(focus), shape, at)
    }

    fn answer(&self, node: Node, shape: ShapeId, at: At) -> bool {
        let links = self.shapes.links(shape);
        // A shape that does not refer back to the one that asks has one answer.
        let settled = at
            .from
            .is_none_or(|f| self.shapes.links(f).group != links.group);
        let mut question = (node, shape, at.must);
        let mut listed = self.listed.borrow_mut();
        let apart = listed.lists.len() < MAX_LISTS
            && (at.from.is_none() || settled && links.reaches && at.must);
        if apart || listed.lists.is_empty() {
            question.2 &= !settled;
            if let Some(&known) = listed.facts.get(&question) {
                return known;
            }
            let open = listed.open;
            drop(listed);
            let answer = self.work_off(question);
            self.listed.borrow_mut().open = open;
            return answer;
        }
        if let Some(&known) = listed.facts.get(&question) {
            return known;
        }
        let must = question.2;
        let Listed { lists, open, .. } = &mut *listed;
        let Some(list) = lists.last_mut() else {
            return false;
        };
        let n = list.entry(question);
        if list.entries[n as usize].turned {
            return must;
        }
        if list.reads.insert((n, list.current)) {
            list.entries[n as usize].readers.push(list.current);
        }
        *open = true;
        !must
    }

    /// The answer to `question`, with those to every question it leads to.
    fn work_off(&self, question: Question) -> bool {
        let mut list = List::default();
        list.entry(question);
        self.listed.borrow_mut().lists.push(list);
        loop {
            let mut listed = self.listed.borrow_mut();
            let Some(list) = listed.lists.last_mut() else {
                return false;
            };
            let Some(n) = list.waiting.pop_front() else {
                break;
            };
            list.current = n;
            list.kept.clear();
            let entry = &mut list.entries[n as usize];
            entry.waiting = false;
            let (node, shape, must) = entry.question.clone();
            drop(listed);
            let at = At {
                from: Some(shape),
                must,
            };
            let ok = match (&node, self.data.ids()) {
                (Node::Id(id), Some(ids)) => self.holds_id(ids, *id, shape, at),
                (Node::Term(focus), _) => self.holds(focus, shape, at),
                (Node::Id(_), None) => false,
            };
            if self.stopped() {
                break;
            }
            if ok == must
                && let Some(list) = self.listed.borrow_mut().lists.last_mut()
            {
                list.turn(n);
            }
        }
        let mut listed = self.listed.borrow_mut();
        let Some(list) = listed.lists.pop() else {
            return false;
        };
        // A run that was stopped knows nothing.
        if self.halted.get() {
            return false;
        }
        let answer = |e: &Entry| e.turned == e.question.2;
        let first = list.entries.first().is_some_and(answer);
        listed.facts.extend(list.entries.into_iter().map(|e| {
            let answer = answer(&e);
            (e.question, answer)
        }));
        first
    }
}
