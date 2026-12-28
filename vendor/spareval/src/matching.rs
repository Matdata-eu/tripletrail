//! tripletrail: the patterns of `REGEX` and `REPLACE` matched so that a match stops with its query.
//!
//! `regex` goes through a text in one call, and at each character may go through all of the
//! pattern. Where that may take long, the text is read here, with the same library's lazy
//! automaton, which looks at the query's token every so many characters.

use crate::CancellationToken;
use crate::expression::{ReplacementPiece, parse_replacement};
use regex::{Captures, Regex};
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::nfa::thompson::{self, WhichCaptures};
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
}

struct Automaton {
    dfa: DFA,
    /// Those not in use: a thread takes one for a match.
    caches: Mutex<Vec<Cache>>,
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
                Err(Some(CannotRead)) => self.at_once(text, token)?,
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
                        self.at_once(text, token)?;
                        steps = None;
                        continue;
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
            let captures = if grouped {
                Some(self.captures(text, start, end, token.filter(|_| steps.is_some()))?)
            } else {
                None
            };
            for piece in pieces {
                let piece = match piece {
                    ReplacementPiece::Text(t) => t.as_str(),
                    ReplacementPiece::Group(0) => &text[start..end],
                    ReplacementPiece::Group(g) => captures
                        .as_ref()
                        .and_then(|c| c.get(*g))
                        .map_or("", |m| m.as_str()),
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

    /// The groups of the match of `text` from `start` to `end`, which `regex` finds again.
    fn captures<'t>(
        &self,
        text: &'t str,
        start: usize,
        end: usize,
        token: Option<&dyn Watch>,
    ) -> Option<Captures<'t>> {
        let Some(token) = token else {
            return self.regex.captures_at(text, start);
        };
        if self.size.saturating_mul(text.len() - start) <= MOST_AT_ONCE {
            return self.regex.captures_at(text, start);
        }
        // It may look far past the end: here it has the match and the character after it.
        let near = &text[..next_character(text, end).min(text.len())];
        self.at_once(&near[start..], token)?;
        let captures = self.regex.captures_at(near, start)?;
        let whole = captures.get(0)?;
        if (whole.start(), whole.end()) == (start, end) {
            return Some(captures);
        }
        self.at_once(&text[start..], token)?;
        self.regex.captures_at(text, start)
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
            "one of {} bytes when compiled, with `\\b` or long groups, is for texts of up \
             to {} bytes, not {}",
            self.size,
            MOST_AT_ONCE / self.size,
            text.len()
        ));
        None
    }

    fn automaton(&self, reverse: bool) -> Option<Automaton> {
        let [dot_new_line, multi_line, ignores_case] = self.flags;
        let nfa = thompson::Compiler::new()
            .syntax(
                syntax::Config::new()
                    .ignore_whitespace(self.spaced)
                    .dot_matches_new_line(dot_new_line)
                    .multi_line(multi_line)
                    .case_insensitive(ignores_case),
            )
            .configure(
                thompson::Config::new()
                    .which_captures(WhichCaptures::None)
                    .reverse(reverse)
                    // Written backwards a class of many characters takes more.
                    .nfa_size_limit(Some(self.size.saturating_mul(8).max(1 << 20))),
            )
            .build(self.regex.as_str())
            .ok()?;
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
        steps
            .forward
            .with_cache(|dfa, cache| self.end_with(dfa, cache, text, at, any, token))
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
                    if any {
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
}
