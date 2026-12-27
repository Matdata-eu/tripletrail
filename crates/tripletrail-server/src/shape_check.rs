//! What is wrong with a row rule's shape while it is typed (enterprise#332): what saving it
//! would refuse, each with the line it is on, for the marks in the Access page's Turtle view.
//! The reasons are those of the save itself: [`policy_edit::write_shape`], then
//! [`check_row_shapes`] on the policy file with the shape in it.

use crate::{policy_edit, row_form};
use serde_json::{Value, json};
use tripletrail::oxigraph::io::{RdfFormat, RdfParser, RdfSyntaxError};
use tripletrail::oxigraph::model::{Graph, NamedNode, Term, Triple};
use tripletrail::{RowRule, check_row_shapes};

const SH: &str = "http://www.w3.org/ns/shacl#";

/// Problems told at most.
const MOST: usize = 50;

/// A rule of `kind` ("visibleIf", …) with the shape `id`.
fn rule(kind: &str, id: &NamedNode) -> Option<RowRule> {
    let shape = Term::from(id.clone());
    Some(match kind {
        "visibleIf" => RowRule::VisibleIf {
            shape,
            references: true,
        },
        "editableIf" => RowRule::EditableIf { shape },
        "hideProperties" => RowRule::HideProperties { shape },
        _ => return None,
    })
}

/// What saving `turtle` as the shape `id` of a `kind` rule in the policy file `file` refuses:
/// `{problems: [{line, message}], form}`. `line` counts from 1 in `turtle`, or is null for what
/// is on no line of it; `form` is the builder's form of the shape, if it has one.
pub(crate) fn check(file: &str, id: &str, turtle: &str, kind: &str) -> Result<Value, String> {
    let iri = NamedNode::new(id).map_err(|e| format!("Shape id {id}: {e}"))?;
    let rule = rule(kind, &iri).ok_or_else(|| format!("No kind of row rule: {kind}"))?;
    let answer = |problems: Vec<Value>, form| Ok(json!({ "problems": problems, "form": form }));
    let problem = |line: Option<usize>, message: &str| json!({ "line": line, "message": message });
    // The file's prefixes may be used, as when it is saved.
    let head = policy_edit::file_directives(file);
    let before = head.matches('\n').count();
    let text = format!("{head}{turtle}\n");
    let mut triples = Vec::new();
    for t in RdfParser::from_format(RdfFormat::Turtle).for_slice(text.as_bytes()) {
        match t {
            Ok(t) => triples.push(Triple::from(t)),
            Err(e) => {
                let (line, message) = syntax(&e, before);
                return answer(vec![problem(line, &message)], None);
            }
        }
    }
    let form = row_form::form(id, &triples);
    let written = match policy_edit::write_shape(file, id, turtle) {
        Ok(w) => w,
        // Of a term of sparql-guard's as a predicate or type: on its line.
        Err(e) => {
            let sg = triples.iter().find_map(|t| {
                let object = match &t.object {
                    Term::NamedNode(n) => n.as_str(),
                    _ => "",
                };
                let of = |iri: &str| iri.starts_with(crate::policy::SG).then(|| iri.to_owned());
                of(t.predicate.as_str()).or_else(|| {
                    let types = t.predicate.as_str().ends_with("#type");
                    types.then(|| of(object)).flatten()
                })
            });
            let line = sg.and_then(|iri| {
                lines_of(&text, &iri)
                    .into_iter()
                    .find_map(|l| l.checked_sub(before))
            });
            return answer(vec![problem(line.filter(|l| *l > 0), &e)], form);
        }
    };
    // The whole file, for the shapes that this one names.
    let mut graph = Graph::new();
    for t in RdfParser::from_format(RdfFormat::Turtle).for_slice(written.as_bytes()) {
        graph.insert(&Triple::from(t.map_err(|e| e.to_string())?));
    }
    let mut problems = Vec::new();
    // The check stops at the first term it refuses: the next is found without that one.
    while let Err(message) = check_row_shapes(&graph, std::slice::from_ref(&rule)) {
        let term = unsupported(&message);
        let at: Vec<usize> = match &term {
            Some(term) if !of_another(&message, id) => lines_of(&text, term)
                .into_iter()
                .filter(|l| *l > before)
                .map(|l| l - before)
                .collect(),
            _ => Vec::new(),
        };
        let told = without_blank(&message);
        if at.is_empty() {
            problems.push(problem(None, told));
            break;
        }
        problems.extend(at.into_iter().map(|l| problem(Some(l), told)));
        let term = term.unwrap_or_default();
        let gone: Vec<Triple> = graph
            .iter()
            .filter(|t| t.predicate.as_str() == term)
            .map(|t| t.into_owned())
            .collect();
        if gone.is_empty() || problems.len() >= MOST {
            break;
        }
        for t in &gone {
            graph.remove(t);
        }
    }
    problems.truncate(MOST);
    problems.sort_by_key(|p| p["line"].as_u64().unwrap_or(u64::MAX));
    answer(problems, form)
}

/// The line of `turtle` that a syntax error is on, after `before` lines of prefixes, and what it
/// says, without the parser's own count of lines.
fn syntax(e: &RdfSyntaxError, before: usize) -> (Option<usize>, String) {
    let all = e.to_string();
    let line = e.location().map(|l| l.start.line as usize + 1);
    let said = match all.strip_prefix("Parser error") {
        Some(rest) => rest.split_once(": ").map_or(rest, |(_, said)| said),
        None => &all,
    };
    let line = line.and_then(|l| l.checked_sub(before)).filter(|l| *l > 0);
    (line, format!("The Turtle does not parse: {said}"))
}

/// The `sh:` term that a refusal names as not supported, as an IRI.
fn unsupported(message: &str) -> Option<String> {
    let (before, _) = message.split_once(" is not in the SHACL subset")?;
    let local = before.rsplit(' ').next()?.strip_prefix("sh:")?;
    Some(format!("{SH}{local}"))
}

/// Whether a refusal is of a named shape other than `id`, which another part of the file has.
fn of_another(message: &str, id: &str) -> bool {
    message.starts_with('<') && !message.starts_with(&format!("<{id}>"))
}

/// A refusal without the label of the blank node it is about, which the text does not show.
fn without_blank(message: &str) -> &str {
    match message.split_once(": ") {
        Some((node, rest)) if node.starts_with("_:") => rest,
        _ => message,
    }
}

/// The lines of `text`, from 1, that name `iri`: written in full, or with a prefix. Comments and
/// strings are passed over.
fn lines_of(text: &str, iri: &str) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    // Each prefix as last declared up to where the text is read.
    let mut prefixes: Vec<(String, String)> = Vec::new();
    let mut declared: Option<String> = None;
    let mut expects = false;
    let bytes = text.as_bytes();
    let (mut at, mut line) = (0, 1);
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => {
                line += 1;
                at += 1;
            }
            b'#' => at += text[at..].find('\n').unwrap_or(text.len() - at),
            q @ (b'"' | b'\'') => {
                let long = [q; 3];
                let end: &[u8] = if bytes[at..].starts_with(&long) {
                    &long
                } else {
                    &long[..1]
                };
                at += end.len();
                while at < bytes.len() && !bytes[at..].starts_with(end) {
                    line += usize::from(bytes[at] == b'\n');
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += end.len();
            }
            b'<' => {
                let end = text[at..].find('>').map_or(text.len(), |e| at + e);
                let named = &text[(at + 1).min(end)..end];
                if let Some(p) = declared.take() {
                    prefixes.retain(|(n, _)| *n != p);
                    prefixes.push((p, named.to_owned()));
                } else if named == iri {
                    out.push(line);
                }
                at = end + 1;
            }
            b if b.is_ascii_alphanumeric() || b == b':' || b == b'@' || b == b'_' || b >= 128 => {
                let end = text[at..]
                    .find(|c: char| {
                        !(c.is_alphanumeric()
                            || matches!(c, ':' | '@' | '_' | '-' | '.' | '%' | '\\'))
                    })
                    .map_or(text.len(), |e| at + e)
                    .max(at + text[at..].chars().next().map_or(1, char::len_utf8));
                let word = text[at..end].trim_end_matches('.');
                if expects {
                    declared = word.strip_suffix(':').map(str::to_owned);
                    expects = false;
                } else if word.eq_ignore_ascii_case("prefix") || word == "@prefix" {
                    expects = true;
                } else if let Some((p, local)) = word.split_once(':')
                    && let Some((_, n)) = prefixes.iter().find(|(n, _)| n == p)
                    && iri.strip_prefix(n.as_str()) == Some(local)
                {
                    out.push(line);
                }
                at = end;
            }
            _ => at += 1,
        }
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .\n@prefix ex: <http://e/> .\n";

    #[test]
    fn a_term_is_found_on_its_lines_only() {
        let text = format!(
            "{HEAD}# sh:closed in a comment\nex:S sh:name \"sh:closed\" ;\n  sh:closed true ;\n  \
             sh:name '''two\nsh:closed\n''' ;\n  sh:closedX 1 ; <{SH}closed> false .\n\
             PREFIX s: <{SH}>\nex:T s:closed true.\nex:→ ex:é \"→\" .\n"
        );
        assert_eq!(lines_of(&text, &format!("{SH}closed")), [5, 9, 11]);
        // Text that stops anywhere is read to its end.
        for end in (0..text.len()).filter(|e| text.is_char_boundary(*e)) {
            lines_of(&text[..end], &format!("{SH}closed"));
        }
    }

    #[test]
    fn a_syntax_error_is_on_the_line_as_typed() {
        // The file's prefixes come before the text, and are not counted.
        let bad = "ex:S a sh:NodeShape ;\n  sh:targetClass ex:C ;\n  sh:property [ sh:path ] .";
        let got = check(HEAD, "http://e/S", bad, "visibleIf").unwrap();
        assert_eq!(got["problems"][0]["line"], 3, "{got}");
        let said = got["problems"][0]["message"].as_str().unwrap();
        assert!(said.starts_with("The Turtle does not parse: "), "{got}");
        assert!(!said.contains(" line "), "{got}");
        assert_eq!(got["problems"].as_array().unwrap().len(), 1, "{got}");
    }

    #[test]
    fn what_may_not_be_written_is_told_with_its_line() {
        let sg = crate::policy::SG;
        let text = format!("@prefix sg: <{sg}> .\nex:S a sh:NodeShape ;\n  sg:visibleIf ex:T .");
        let got = check(HEAD, "http://e/S", &text, "visibleIf").unwrap();
        assert_eq!(got["problems"][0]["line"], 3, "{got}");
        let other = check(HEAD, "http://e/S", "ex:T a sh:NodeShape .", "visibleIf").unwrap();
        assert_eq!(other["problems"][0]["line"], Value::Null, "{other}");
        assert!(check(HEAD, "http://e/S", "", "maybe").is_err());
    }
}
