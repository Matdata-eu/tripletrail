//! `SELECT` results as a text table, as Jena writes them for `output=text` and
//! `Accept: text/plain` (#2078):
//!
//! ```text
//! ---------------------------
//! | s               | n     |
//! ===========================
//! | <urn:example:a> | 1     |
//! | <urn:example:b> | "two" |
//! ---------------------------
//! ```
//!
//! The columns are as wide as their widest value in the first [`MEASURED`] rows, so that a long
//! answer is written as it is read: a wider value further on moves the rest of its row.

use std::io::Write;
use tripletrail::oxigraph::model::vocab::xsd;
use tripletrail::oxigraph::model::{Term, Variable};
use tripletrail::oxigraph::sparql::QuerySolution;

/// The rows held to find the widths of the columns.
const MEASURED: usize = 1000;

pub const TEXT: &str = "text/plain; charset=utf-8";

pub struct TextResults<W: Write> {
    variables: Vec<Variable>,
    /// The first rows, until they are measured.
    held: Vec<Vec<String>>,
    /// The widths of the columns, once the head is written.
    widths: Option<Vec<usize>>,
    out: W,
}

impl<W: Write> TextResults<W> {
    pub fn start(variables: Vec<Variable>, out: W) -> Self {
        Self {
            variables,
            held: Vec::new(),
            widths: None,
            out,
        }
    }

    pub fn serialize(&mut self, row: &QuerySolution) -> std::io::Result<()> {
        let cells: Vec<String> = self
            .variables
            .iter()
            .map(|v| row.get(v).map(cell).unwrap_or_default())
            .collect();
        if let Some(widths) = &self.widths {
            return line(&mut self.out, &cells, widths);
        }
        self.held.push(cells);
        if self.held.len() == MEASURED {
            self.head()?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<()> {
        self.head()?;
        self.rule('-')?;
        self.out.flush()
    }

    /// The head and the rows held, once.
    fn head(&mut self) -> std::io::Result<()> {
        if self.widths.is_some() {
            return Ok(());
        }
        let names: Vec<String> = self
            .variables
            .iter()
            .map(|v| v.as_str().to_owned())
            .collect();
        let held = std::mem::take(&mut self.held);
        let widths: Vec<usize> = (0..names.len())
            .map(|i| {
                held.iter()
                    .chain([&names])
                    .map(|r| r[i].chars().count())
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        self.widths = Some(widths.clone());
        self.rule('-')?;
        line(&mut self.out, &names, &widths)?;
        self.rule('=')?;
        for row in &held {
            line(&mut self.out, row, &widths)?;
        }
        Ok(())
    }

    fn rule(&mut self, with: char) -> std::io::Result<()> {
        let widths = self.widths.as_deref().unwrap_or_default();
        let width = widths.iter().map(|w| w + 3).sum::<usize>() + 1;
        writeln!(self.out, "{}", with.to_string().repeat(width))
    }
}

fn line(out: &mut impl Write, cells: &[String], widths: &[usize]) -> std::io::Result<()> {
    for (cell, width) in cells.iter().zip(widths) {
        write!(out, "| {cell:<width$} ")?;
    }
    writeln!(out, "|")
}

/// A term as Turtle has it: numbers and booleans without quotes.
fn cell(term: &Term) -> String {
    match term {
        Term::Literal(l)
            if [xsd::INTEGER, xsd::DECIMAL, xsd::DOUBLE, xsd::BOOLEAN].contains(&l.datatype()) =>
        {
            l.value().to_owned()
        }
        term => term.to_string(),
    }
}
