//! tripletrail: the patterns of `REGEX` and `REPLACE` matched so that a match stops with its query.
//!
//! `regex` goes through a text in one call, and at each character may go through all of the
//! pattern. Where that may take long, the text is read here, with the same library's lazy
//! automaton, which looks at the query's token every so many characters. What that automaton can't
//! read (`\b` next to a character that is not ASCII) and long groups go through [`Threads`].

use crate::CancellationToken;
use crate::expression::{ReplacementPiece, parse_replacement};
use regex::{Captures, Regex};
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::nfa::thompson::{self, NFA, State, WhichCaptures};
use regex_automata::util::primitives::StateID;
use regex_automata::util::syntax;
use regex_automata::{Anchored, Input, MatchKind};
use std::borrow::Cow;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The bytes of a compiled pattern times those of a text from which a match is read in steps: it
/// may take tens of milliseconds.
const IN_STEPS: usize = 1 << 28;
/// That product for the steps between two looks at the token.
const LOOK_EVERY: usize = 1 << 27;
/// The most of it for a match that can't be read in steps: a few seconds.
const MOST_AT_ONCE: usize = 32 << 30;
/// The states that [`Threads`] goes through between two looks at the token: some milliseconds.
const STATES_EVERY: usize = 1 << 18;
/// The most places that [`Threads`] keeps, for the groups of all states.
const MOST_PLACES: usize = 8 << 20;

/// What a match does for its query or validation.
pub trait Watch {
    /// Whether to stop.
    fn stops(&self) -> bool;
    /// More `bytes` are kept for the pattern.
    fn keeps(&self, _bytes: usize) {}
    /// The match could take too long and can't be stopped, so there is none: ends the query.
    fn refuse(&self, why: String);
}

impl Watch for CancellationToken {
    fn stops(&self) -> bool {
        self.is_cancelled()
    }

    fn keeps(&self, bytes: usize) {
        self.keep_bytes(bytes);
    }

    fn refuse(&self, why: String) {
        self.pattern_too_large(why);
    }
}

/// The token of a query, for its matches.
pub fn watch(token: Option<&CancellationToken>) -> Option<&dyn Watch> {
    match token {
        Some(token) => Some(token),
        None => None,
    }
}

/// A compiled pattern of a query or a shape.
pub struct Pattern {
    regex: Regex,
    /// The bytes it takes compiled, to a factor of four.
    size: usize,
    spaced: bool,
    flags: [bool; 3],
    /// For matches in steps, once one is needed; `None` within when the library can't.
    steps: OnceLock<Option<Box<Steps>>>,
    /// The bytes counted so far against the query's memory, for this pattern and those that it
    /// takes the place of.
    counted: Arc<AtomicUsize>,
}

struct Steps {
    forward: Automaton,
    /// Finds where a match starts, from its end.
    reverse: OnceLock<Option<Automaton>>,
    /// For what the automatons can't read, and the groups of long matches.
    states: OnceLock<Option<States>>,
}

struct Automaton {
    dfa: DFA,
    /// Those not in use: a thread takes one for a match.
    caches: Mutex<Vec<Cache>>,
}

struct States {
    nfa: NFA,
    /// Those not in use: a thread takes one for a match.
    threads: Mutex<Vec<Threads>>,
}

/// The states of a pattern that a text is in at one character, those that come first in the
/// pattern first, each with the places where its groups start and end.
#[derive(Default)]
struct Threads {
    now: Set,
    next: Set,
    stack: Vec<Visit>,
    /// The places of the state that is followed.
    places: Vec<usize>,
}

#[derive(Default)]
struct Set {
    states: Vec<StateID>,
    /// Where each state is in `states`, if it is there.
    index: Vec<usize>,
    /// Those of all `states`, one after the other.
    places: Vec<usize>,
}

enum Visit {
    State(StateID),
    /// Put the place back that a group had before.
    Place(usize, usize),
}

/// No place: the group is not in the match.
const NOWHERE: usize = usize::MAX;

/// The groups of a match.
enum Groups<'t> {
    Found(Captures<'t>),
    Places(Vec<usize>),
}

impl Groups<'_> {
    fn get<'t>(&self, text: &'t str, group: usize) -> &'t str {
        let range = match self {
            Self::Found(captures) => captures.get(group).map(|m| m.range()),
            Self::Places(places) => match (places.get(2 * group), places.get(2 * group + 1)) {
                (Some(&start), Some(&end)) if end != NOWHERE => Some(start..end),
                _ => None,
            },
        };
        range.and_then(|r| text.get(r)).unwrap_or("")
    }
}

impl Set {
    fn insert(&mut self, state: StateID) -> bool {
        let at = self.index[state.as_usize()];
        if self.states.get(at) == Some(&state) {
            return false;
        }
        self.index[state.as_usize()] = self.states.len();
        self.states.push(state);
        true
    }

    fn clear(&mut self) {
        self.states.clear();
        self.places.clear();
    }
}

impl Threads {
    /// Adds `state` and all that follows from it at `at` without a character, to `next`.
    fn follow(&mut self, nfa: &NFA, text: &str, at: usize, state: StateID) {
        let count = self.places.len();
        self.stack.push(Visit::State(state));
        while let Some(visit) = self.stack.pop() {
            let mut state = match visit {
                Visit::State(state) => state,
                Visit::Place(slot, place) => {
                    self.places[slot] = place;
                    continue;
                }
            };
            while self.next.insert(state) {
                // Every state has places, for its index: only some are read.
                self.next.places.extend_from_slice(&self.places);
                match nfa.state(state) {
                    State::Look { look, next } => {
                        if !nfa.look_matcher().matches(*look, text.as_bytes(), at) {
                            break;
                        }
                        state = *next;
                    }
                    State::Union { alternates } => {
                        let Some((first, others)) = alternates.split_first() else {
                            break;
                        };
                        let others = others.iter().rev();
                        self.stack.extend(others.map(|s| Visit::State(*s)));
                        state = *first;
                    }
                    State::BinaryUnion { alt1, alt2 } => {
                        self.stack.push(Visit::State(*alt2));
                        state = *alt1;
                    }
                    State::Capture { next, slot, .. } => {
                        let slot = slot.as_usize();
                        if slot < count {
                            self.stack.push(Visit::Place(slot, self.places[slot]));
                            self.places[slot] = at;
                        }
                        state = *next;
                    }
                    State::ByteRange { .. }
                    | State::Sparse(_)
                    | State::Dense(_)
                    | State::Fail
                    | State::Match { .. } => break,
                }
            }
        }
    }

    /// The first `count` places (two for each group, of which the first is the whole match) of
    /// the first match in `text` from `at`, or, with `anchored`, of the match there. With `any`,
    /// of any match. `None` within when there is none.
    fn find(
        &mut self,
        nfa: &NFA,
        text: &str,
        at: usize,
        (anchored, any): (bool, bool),
        count: usize,
        token: &dyn Watch,
    ) -> Result<Option<Vec<usize>>, Stop> {
        self.now.index.resize(nfa.states().len(), 0);
        self.next.index.resize(nfa.states().len(), 0);
        self.now.clear();
        self.next.clear();
        self.stack.clear();
        let bytes = text.as_bytes();
        let mut found = None;
        let mut left = 0;
        for i in at..=bytes.len() {
            // `next` has what the characters before `i` led to. A match may start here, after
            // those that started before; never within a character.
            if found.is_none() && (i == at || !anchored) && text.is_char_boundary(i) {
                self.places.clear();
                self.places.resize(count, NOWHERE);
                self.follow(nfa, text, i, nfa.start_anchored());
            }
            std::mem::swap(&mut self.now, &mut self.next);
            self.next.clear();
            if self.now.states.is_empty() && (found.is_some() || anchored) {
                break;
            }
            let work = 1 + self.now.states.len() * (1 + count / 8);
            if left < work {
                if token.stops() {
                    return Err(Stop);
                }
                left = STATES_EVERY.max(work);
            }
            left -= work;
            for n in 0..self.now.states.len() {
                let to = match nfa.state(self.now.states[n]) {
                    State::ByteRange { trans } => trans.matches(bytes, i).then_some(trans.next),
                    State::Sparse(all) => all.matches(bytes, i),
                    State::Dense(all) => all.matches(bytes, i),
                    State::Match { .. } => {
                        found = Some(self.now.places[n * count..][..count].to_vec());
                        if any {
                            return Ok(found);
                        }
                        // The states after this one come later in the pattern.
                        break;
                    }
                    _ => None,
                };
                if let Some(to) = to {
                    self.places.clear();
                    let places = &self.now.places[n * count..][..count];
                    self.places.extend_from_slice(places);
                    self.follow(nfa, text, i + 1, to);
                }
            }
        }
        Ok(found)
    }
}

impl States {
    /// As [`Threads::find`].
    fn find(
        &self,
        text: &str,
        at: usize,
        how: (bool, bool),
        count: usize,
        token: &dyn Watch,
    ) -> Result<Option<Vec<usize>>, Stop> {
        let threads = || self.threads.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = threads().pop();
        let mut taken = kept.unwrap_or_default();
        let found = taken.find(&self.nfa, text, at, how, count, token);
        threads().push(taken);
        found
    }
}

impl std::fmt::Debug for Pattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.regex.fmt(f)
    }
}

impl Automaton {
    fn with_cache<R>(&self, f: impl FnOnce(&DFA, &mut Cache) -> R) -> R {
        let caches = || self.caches.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = caches().pop();
        let mut cache = kept.unwrap_or_else(|| self.dfa.create_cache());
        let value = f(&self.dfa, &mut cache);
        caches().push(cache);
        value
    }
}

/// The query is to stop.
struct Stop;

impl Pattern {
    pub(crate) fn new(regex: Regex, size: usize, flags: &str) -> Self {
        Self {
            regex,
            size,
            spaced: flags.contains('x') && !flags.contains('q'),
            flags: ['s', 'm', 'i'].map(|f| flags.contains(f)),
            steps: OnceLock::new(),
            counted: Arc::default(),
        }
    }

    /// This pattern, counted against the query's memory where it goes past what `counted` has.
    pub(crate) fn counting(mut self, counted: Arc<AtomicUsize>) -> Self {
        self.counted = counted;
        self
    }

    /// Counts what is kept for the pattern: `bytes`.
    pub(crate) fn count(&self, bytes: usize, token: &dyn Watch) {
        let counted = self.counted.load(Ordering::Relaxed);
        if bytes > counted {
            token.keeps(bytes - counted);
            self.counted.store(bytes, Ordering::Relaxed);
        }
    }

    /// Whether the pattern matches somewhere in `text`; `None` when the query is to stop.
    pub fn is_match(&self, text: &str, token: Option<&dyn Watch>) -> Option<bool> {
        let Some(token) = token else {
            return Some(self.regex.is_match(text));
        };
        let Ok(steps) = self.steps_for(text, token) else {
            return None;
        };
        match steps {
            Some(steps) => match self.end(steps, text, 0, true, token) {
                Ok(end) => return Some(end.is_some()),
                Err(None) => return None,
                // The text has what the automaton can't read.
                Err(Some(CannotRead)) => match self.states(steps, 0, token) {
                    Some(states) => {
                        let found = states.find(text, 0, (false, true), 0, token);
                        return found.ok().map(|found| found.is_some());
                    }
                    None => self.at_once(text, token)?,
                },
            },
            None => {}
        }
        Some(self.regex.is_match(text))
    }

    /// `REPLACE(text, pattern, replacement)`, as [`crate::regex_replace`]. `fits` says whether a
    /// result may have so many bytes: every match may put the whole text, or a long replacement,
    /// in it. `None` too when it may not, or the query is to stop.
    pub fn replace<'t>(
        &self,
        text: &'t str,
        replacement: &str,
        fits: &dyn Fn(usize) -> bool,
        token: Option<&dyn Watch>,
    ) -> Option<Cow<'t, str>> {
        let mut steps = match token {
            Some(token) => self.steps_for(text, token).ok()?,
            None => None,
        };
        let mut out = String::new();
        let mut pieces = None;
        // Where the text not copied yet starts, and the next match is looked for.
        let (mut last, mut at) = (0, 0);
        let mut last_match = None;
        while at <= text.len() {
            let found = match (steps, token) {
                (Some(s), Some(token)) => match self.find(s, text, at, token) {
                    Ok(found) => found,
                    Err(None) => return None,
                    Err(Some(CannotRead)) => {
                        let Some(states) = self.states(s, 2, token) else {
                            self.at_once(text, token)?;
                            steps = None;
                            continue;
                        };
                        let found = states.find(text, at, (false, false), 2, token).ok()?;
                        found.map(|places| (places[0], places[1]))
                    }
                },
                _ => {
                    // Each may read the text to its end.
                    if token.is_some_and(Watch::stops) {
                        return None;
                    }
                    self.regex.find_at(text, at).map(|m| (m.start(), m.end()))
                }
            };
            let Some((start, end)) = found else { break };
            // An empty match right after the last one is none, as for `find_iter`.
            if start == end && last_match == Some(end) {
                at = next_character(text, at);
                continue;
            }
            if pieces.is_none() {
                pieces = Some(parse_replacement(&self.regex, replacement)?);
            }
            let pieces = pieces.as_deref()?;
            out.push_str(&text[last..start]);
            let grouped = pieces
                .iter()
                .any(|p| matches!(p, ReplacementPiece::Group(g) if *g > 0));
            let groups = if grouped {
                Some(self.groups(text, start, end, steps.zip(token))?)
            } else {
                None
            };
            for piece in pieces {
                let piece = match piece {
                    ReplacementPiece::Text(t) => t.as_str(),
                    ReplacementPiece::Group(0) => &text[start..end],
                    ReplacementPiece::Group(g) => {
                        groups.as_ref().map_or("", |groups| groups.get(text, *g))
                    }
                };
                fits(out.len() + piece.len()).then_some(())?;
                out.push_str(piece);
            }
            (last, at, last_match) = (end, end, Some(end));
        }
        if last_match.is_none() {
            return Some(Cow::Borrowed(text));
        }
        out.push_str(&text[last..]);
        Some(Cow::Owned(out))
    }

    /// The groups of the match of `text` from `start` to `end`, which is found again.
    fn groups<'t>(
        &self,
        text: &'t str,
        start: usize,
        end: usize,
        steps: Option<(&Steps, &dyn Watch)>,
    ) -> Option<Groups<'t>> {
        let Some((steps, token)) = steps else {
            return self.regex.captures_at(text, start).map(Groups::Found);
        };
        // `regex` may look far past the end: here it has the match and the character after it.
        let near = &text[..next_character(text, end).min(text.len())];
        if self.size.saturating_mul(near.len() - start) <= IN_STEPS {
            let captures = self.regex.captures_at(near, start)?;
            let whole = captures.get(0)?;
            if (whole.start(), whole.end()) == (start, end) {
                return Some(Groups::Found(captures));
            }
        }
        let count = 2 * self.regex.captures_len();
        if let Some(states) = self.states(steps, count, token) {
            let found = states.find(text, start, (true, false), count, token);
            return found.ok()?.map(Groups::Places);
        }
        self.at_once(&text[start..], token)?;
        self.regex.captures_at(text, start).map(Groups::Found)
    }

    /// What reads any text in steps, with `count` places for each state; `None` when that takes
    /// too much memory.
    fn states<'s>(
        &self,
        steps: &'s Steps,
        count: usize,
        token: &dyn Watch,
    ) -> Option<&'s States> {
        let states = steps.states.get_or_init(|| {
            let nfa = self.nfa(false, WhichCaptures::All)?;
            let bytes = nfa.memory_usage() + nfa.states().len() * 2 * size_of::<[usize; 4]>();
            self.count(self.counted.load(Ordering::Relaxed) + bytes, token);
            Some(States {
                nfa,
                threads: Mutex::default(),
            })
        });
        let states = states.as_ref()?;
        (states.nfa.states().len().saturating_mul(count) <= MOST_PLACES).then_some(states)
    }

    /// What reads `text` in steps, when a match may take long.
    fn steps_for(&self, text: &str, token: &dyn Watch) -> Result<Option<&Steps>, Stop> {
        if token.stops() {
            return Err(Stop);
        }
        if self.size.saturating_mul(text.len()) < IN_STEPS {
            return Ok(None);
        }
        let steps = self.steps.get_or_init(|| {
            let forward = self.automaton(false)?;
            self.count(self.counted.load(Ordering::Relaxed) + held(&forward), token);
            Some(Box::new(Steps {
                forward,
                reverse: OnceLock::new(),
                states: OnceLock::new(),
            }))
        });
        if steps.is_none() {
            self.at_once(text, token).ok_or(Stop)?;
        }
        if token.stops() {
            return Err(Stop);
        }
        Ok(steps.as_deref())
    }

    /// Refuses a match that is not read in steps, when it could take too long.
    fn at_once(&self, text: &str, token: &dyn Watch) -> Option<()> {
        if self.size.saturating_mul(text.len()) <= MOST_AT_ONCE {
            return Some(());
        }
        token.refuse(format!(
            "one of {} bytes when compiled, with so many groups, is for texts of up to {} \
             bytes, not {}",
            self.size,
            MOST_AT_ONCE / self.size,
            text.len()
        ));
        None
    }

    fn nfa(&self, reverse: bool, captures: WhichCaptures) -> Option<NFA> {
        let [dot_new_line, multi_line, ignores_case] = self.flags;
        thompson::Compiler::new()
            .syntax(
                syntax::Config::new()
                    .ignore_whitespace(self.spaced)
                    .dot_matches_new_line(dot_new_line)
                    .multi_line(multi_line)
                    .case_insensitive(ignores_case),
            )
            .configure(
                thompson::Config::new()
                    .which_captures(captures)
                    .reverse(reverse)
                    // Written backwards a class of many characters takes more.
                    .nfa_size_limit(Some(self.size.saturating_mul(8).max(1 << 20))),
            )
            .build(self.regex.as_str())
            .ok()
    }

    fn automaton(&self, reverse: bool) -> Option<Automaton> {
        let nfa = self.nfa(reverse, WhichCaptures::None)?;
        let kind = if reverse {
            MatchKind::All
        } else {
            MatchKind::LeftmostFirst
        };
        let dfa = DFA::builder()
            .configure(
                DFA::config()
                    .match_kind(kind)
                    // It stops at a character that is not ASCII, where `\b` is Unicode's.
                    .unicode_word_boundary(true)
                    .skip_cache_capacity_check(true),
            )
            .build_from_nfa(nfa)
            .ok()?;
        Some(Automaton {
            dfa,
            caches: Mutex::default(),
        })
    }

    /// The first match in `text` from `at`.
    fn find(
        &self,
        steps: &Steps,
        text: &str,
        at: usize,
        token: &dyn Watch,
    ) -> Result<Option<(usize, usize)>, Option<CannotRead>> {
        let Some(end) = self.end(steps, text, at, false, token)? else {
            return Ok(None);
        };
        let reverse = steps.reverse.get_or_init(|| {
            let reverse = self.automaton(true)?;
            self.count(self.counted.load(Ordering::Relaxed) + held(&reverse), token);
            Some(reverse)
        });
        let reverse = reverse.as_ref().ok_or(Some(CannotRead))?;
        reverse
            .with_cache(|dfa, cache| self.start(dfa, cache, text, at, end, token))
            .map(|start| Some((start, end)))
    }

    /// Where the match in `text` that ends at `end` starts, from `at`.
    fn start(
        &self,
        dfa: &DFA,
        cache: &mut Cache,
        text: &str,
        at: usize,
        end: usize,
        token: &dyn Watch,
    ) -> Result<usize, Option<CannotRead>> {
        let input = Input::new(text).range(at..end).anchored(Anchored::Yes);
        let mut state = dfa
            .start_state_reverse(cache, &input)
            .map_err(|_| Some(CannotRead))?;
        let bytes = text.as_bytes();
        let mut start = None;
        let mut left = 0;
        // A match shows one byte after its last.
        for i in (at..end).rev() {
            self.look(&mut left, token)?;
            state = dfa
                .next_state(cache, state, bytes[i])
                .map_err(|_| Some(CannotRead))?;
            if state.is_match() {
                start = Some(i + 1);
            } else if state.is_dead() {
                return start.ok_or(Some(CannotRead));
            } else if state.is_quit() {
                return Err(Some(CannotRead));
            }
        }
        state = match at.checked_sub(1) {
            Some(before) => dfa.next_state(cache, state, bytes[before]),
            None => dfa.next_eoi_state(cache, state),
        }
        .map_err(|_| Some(CannotRead))?;
        if state.is_match() {
            start = Some(at);
        }
        start.ok_or(Some(CannotRead))
    }

    /// Where the first match in `text` from `at` ends, or, with `any`, whether there is one.
    fn end(
        &self,
        steps: &Steps,
        text: &str,
        at: usize,
        any: bool,
        token: &dyn Watch,
    ) -> Result<Option<usize>, Option<CannotRead>> {
        let mut at = at;
        loop {
            let end = steps
                .forward
                .with_cache(|dfa, cache| self.end_with(dfa, cache, text, at, any, token))?;
            match end {
                // An empty match within a character is none, as for `regex`. No match starts
                // before it.
                Some(end) if !text.is_char_boundary(end) => at = text.ceil_char_boundary(end),
                end => return Ok(end),
            }
        }
    }

    fn end_with(
        &self,
        dfa: &DFA,
        cache: &mut Cache,
        text: &str,
        at: usize,
        any: bool,
        token: &dyn Watch,
    ) -> Result<Option<usize>, Option<CannotRead>> {
        let input = Input::new(text).range(at..);
        let mut state = dfa
            .start_state_forward(cache, &input)
            .map_err(|_| Some(CannotRead))?;
        let mut end = None;
        let mut left = 0;
        for (i, &byte) in text.as_bytes().iter().enumerate().skip(at) {
            self.look(&mut left, token)?;
            state = dfa
                .next_state(cache, state, byte)
                .map_err(|_| Some(CannotRead))?;
            if state.is_tagged() {
                if state.is_match() {
                    end = Some(i);
                    if any && text.is_char_boundary(i) {
                        return Ok(end);
                    }
                } else if state.is_dead() {
                    return Ok(end);
                } else if state.is_quit() {
                    return Err(Some(CannotRead));
                }
            }
        }
        state = dfa
            .next_eoi_state(cache, state)
            .map_err(|_| Some(CannotRead))?;
        if state.is_match() {
            end = Some(text.len());
        }
        Ok(end)
    }

    /// Looks at the token every so many steps.
    #[inline]
    fn look(&self, left: &mut usize, token: &dyn Watch) -> Result<(), Option<CannotRead>> {
        if *left == 0 {
            if token.stops() {
                return Err(None);
            }
            *left = (LOOK_EVERY / self.size).max(1);
        }
        *left -= 1;
        Ok(())
    }
}

/// The automaton can't read this text or pattern: `regex` can.
struct CannotRead;

/// The bytes an automaton takes with its cache.
fn held(automaton: &Automaton) -> usize {
    let dfa = &automaton.dfa;
    dfa.memory_usage() + dfa.get_config().get_cache_capacity()
}

/// The place of the character after the one at `at`.
fn next_character(text: &str, at: usize) -> usize {
    at + text[at..].chars().next().map_or(1, char::len_utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same answers in steps as `regex` gives at once.
    #[test]
    fn steps_give_the_same_answers() {
        let texts = [
            "",
            "a",
            "abc",
            "aaab b\u{e9}t\u{e9} a.z zz",
            "x1 yy22\nabc\n",
            "\u{1F600}a\u{1F600}",
            "one two  three",
            "a\u{e9} b\u{1F600}c\u{e9}\na\u{e9} b\u{1F600}c\u{e9}\n",
            "\u{e9}\u{e8} \u{1F600}",
        ];
        for (pattern, flags) in [
            ("a", ""),
            ("a*", ""),
            ("a*?", ""),
            ("", ""),
            ("a.*z|a", ""),
            ("a|ab|abc", ""),
            ("(a+)(b?)", ""),
            (r"\w+", ""),
            (r"(\w)\w*", ""),
            (r"\s+", ""),
            ("^", "m"),
            ("$", "m"),
            ("^[a-z]+$", "m"),
            ("^.*$", "s"),
            ("B", "i"),
            (r"[^\w]", ""),
            (r"\bt", ""),
            (r"\b\w", ""),
            (r"\Ba", ""),
            (r"(?-u:\B)", ""),
            (r"(?-u:\B)|\x{e9} b", ""),
            (r"\x{e9} b|(?-u:\B)", ""),
            (r"(?-u:\b)", ""),
            (r"\B", ""),
            (r"\b", ""),
            (r"(\b\w+)\W+(\w)?", ""),
            (r"(\w+)\b|(.)", ""),
            (r"((a|\x{e9})*?)(\b|$)", ""),
            ("a b", "x"),
            ("a.z", "q"),
        ] {
            let quoted = regex::escape(pattern);
            let source = if flags == "q" { &quoted } else { pattern };
            let regex = regex::RegexBuilder::new(source)
                .multi_line(flags == "m")
                .dot_matches_new_line(flags == "s")
                .case_insensitive(flags == "i")
                .ignore_whitespace(flags == "x")
                .build()
                .unwrap();
            let token = CancellationToken::new();
            for text in texts {
                let steps = Pattern::new(regex.clone(), IN_STEPS, flags);
                let steps_for = steps.steps_for("a", &token).ok().unwrap().unwrap();
                let count = 2 * regex.captures_len();
                let states = steps.states(steps_for, count, &token).unwrap();
                for at in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
                    let groups = regex.captures_at(text, at).map(|c| {
                        let ends = |m: Option<regex::Match<'_>>| {
                            m.map_or([NOWHERE; 2], |m| [m.start(), m.end()])
                        };
                        c.iter().flat_map(ends).collect::<Vec<_>>()
                    });
                    let found = states.find(text, at, (false, false), count, &token);
                    assert_eq!(found.ok().unwrap(), groups, "{pattern} {text} {at}");
                    let any = states.find(text, at, (false, true), 0, &token);
                    assert_eq!(any.ok().unwrap().is_some(), groups.is_some());
                }
                for replacement in ["<$0>", "", "[$1]", "-"] {
                    // A size that has every text read in steps.
                    let steps = Pattern::new(regex.clone(), IN_STEPS, flags);
                    let is = steps.is_match(text, Some(&token));
                    assert_eq!(is, Some(regex.is_match(text)), "{pattern} {text}");
                    let expected = crate::regex_replace(&regex, text, replacement);
                    let found = steps.replace(text, replacement, &|_| true, Some(&token));
                    assert_eq!(found, expected, "{pattern} {text} {replacement}");
                    let once = Pattern::new(regex.clone(), 1, flags);
                    let found = once.replace(text, replacement, &|_| true, Some(&token));
                    assert_eq!(found, expected, "{pattern} {text} {replacement}");
                }
            }
            assert!(!token.is_cancelled());
        }
    }

    /// Small patterns are answered on long texts whose characters are not all ASCII.
    #[test]
    fn long_texts_with_other_characters_are_answered() {
        let text = "aaab b\u{e9}t\u{e9} a.z \u{1F600}zz\n".repeat(20_000);
        for pattern in [r"\b\w", r"(?-u:\B)", r"(\b\w+) (\w)", r"(?s)(\b.*)", r"^zz\b"] {
            let regex = Regex::new(pattern).unwrap();
            let token = CancellationToken::new();
            let steps = Pattern::new(regex.clone(), 140_000, "");
            assert_eq!(steps.is_match(&text, Some(&token)), Some(regex.is_match(&text)));
            let expected = crate::regex_replace(&regex, &text, "<$1>");
            let found = steps.replace(&text, "<$1>", &|_| true, Some(&token));
            assert!(found == expected && !token.is_cancelled(), "{pattern}");
        }
    }
}
