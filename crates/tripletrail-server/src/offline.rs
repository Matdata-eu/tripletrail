//! Offline counterparts of Jena's command-line tools (#828): `tripletrail query` (`arq`,
//! `tdb2.tdbquery`), `tripletrail update` (`tdb2.tdbupdate`), `tripletrail dump` (`tdb2.tdbdump`) and
//! `tripletrail convert` (`riot`), on a dataset on disk or on files loaded in memory, without a
//! server.

use crate::{Result, StoreKind, load_file, open};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tripletrail::Engine;
use tripletrail::geo::{MixedCrs, noting_mixed_crs};
use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
use tripletrail::oxigraph::model::{BlankNode, NamedOrBlankNode, Term, Triple};
use tripletrail::oxigraph::model::{GraphName, NamedNode, Quad};
use tripletrail::oxigraph::sparql::QueryResults;
use tripletrail::oxigraph::sparql::results::{QueryResultsFormat, QueryResultsSerializer};
use tripletrail_server::rdf_formats::{Format, QuadWriter, extension_of, read_error, read_file};

/// Where the data comes from: a dataset on disk, or files loaded in memory.
pub(crate) struct Source<'a> {
    pub location: Option<&'a Path>,
    pub dataset: &'a str,
    pub store: StoreKind,
    pub data: &'a [PathBuf],
    /// `--base`: what relative IRIs in the files are resolved against.
    pub base: Option<&'a str>,
    pub union_default_graph: bool,
    /// `--text-properties`: IRIs of more properties for full-text search to index.
    pub text_properties: &'a [String],
}

/// The base IRI of the files this command reads (`--base`): one command has one.
static BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Has the files that this command reads from now on resolve their relative IRIs against `base`
/// (#2254).
pub(crate) fn set_base(base: Option<String>) -> Result<()> {
    if let Some(base) = base {
        let _ = RdfParser::from_format(RdfFormat::Turtle)
            .with_base_iri(&*base)
            .map_err(|e| format!("--base {base:?}: {e}"))?;
        let _ = BASE.set(base);
    }
    Ok(())
}

/// A parser of a file that this command reads, with its `--base`.
pub(crate) fn rdf_parser(format: RdfFormat) -> std::result::Result<RdfParser, String> {
    let parser = RdfParser::from_format(format);
    match BASE.get() {
        Some(base) => parser
            .with_base_iri(base)
            .map_err(|e| format!("--base: {e}")),
        None => Ok(parser),
    }
}

impl Source<'_> {
    fn engine(&self) -> Result<Engine> {
        if self.location.is_some() == !self.data.is_empty() {
            return Err("give either --location or --data files".into());
        }
        if let Some(dir) = self.location
            && !dir.join(self.dataset).is_dir()
        {
            return Err(format!("no dataset {:?} in {}", self.dataset, dir.display()).into());
        }
        set_base(self.base.map(str::to_owned))?;
        let engine = open(self.location, self.dataset, self.store)?;
        let several = self.data.len() > 1;
        for (i, file) in self.data.iter().enumerate() {
            let rdf = !file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("parquet"));
            if several && rdf {
                load_scoped(&engine, file, i)?;
            } else {
                load_file(&engine, file, None)?;
            }
        }
        engine.set_union_default_graph(self.union_default_graph);
        let properties = self
            .text_properties
            .iter()
            .map(|p| NamedNode::new(p).map_err(|e| format!("--text-properties {p:?}: {e}")))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        engine.set_text_properties(&properties);
        Ok(engine)
    }
}

/// A query or update given as text, as `@file`, or as the path of a `.rq` / `.ru` file.
pub(crate) fn text(arg: &str) -> Result<String> {
    if let Some(path) = arg.strip_prefix('@') {
        return std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}").into());
    }
    let path = Path::new(arg);
    let is_file = matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("rq" | "ru" | "sparql")
    ) && path.is_file();
    Ok(if is_file {
        std::fs::read_to_string(path)?
    } else {
        arg.to_owned()
    })
}

/// Where a command writes: a file, or standard output. A file is removed again when the
/// command fails before [`Output::done`], so that half a result is never taken for one (#2052).
struct Output<'a> {
    out: Option<Box<dyn Write>>,
    /// The file to remove.
    unfinished: Option<&'a Path>,
}

fn writer(output: Option<&Path>) -> Result<Output<'_>> {
    Ok(match output {
        Some(path) => {
            let file =
                std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Output {
                out: Some(Box::new(std::io::BufWriter::new(file))),
                // Not a device, a pipe or a link.
                unfinished: std::fs::symlink_metadata(path)
                    .is_ok_and(|m| m.is_file())
                    .then_some(path),
            }
        }
        None => Output {
            out: Some(Box::new(std::io::BufWriter::new(std::io::stdout().lock()))),
            unfinished: None,
        },
    })
}

impl Output<'_> {
    /// The whole result is written.
    fn done(mut self) -> Result<()> {
        self.flush()?;
        self.unfinished = None;
        Ok(())
    }
}

impl Write for Output<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.as_mut().map_or(Ok(0), |o| o.write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.as_mut().map_or(Ok(()), |o| o.flush())
    }
}

impl Drop for Output<'_> {
    fn drop(&mut self) {
        // Closed first: Windows does not remove an open file.
        self.out = None;
        if let Some(path) = self.unfinished {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// An RDF format by name or file extension (`ttl`, `turtle`, `nt`, `nq`, `trig`, `rdf`, `rj`,
/// `trix`, …).
fn rdf_format(name: &str) -> Result<Format> {
    if let Some(f) = Format::from_name(name).or_else(|| Format::from_extension(name)) {
        return Ok(f);
    }
    let name = name.to_ascii_lowercase();
    let ext = match name.as_str() {
        "turtle" => "ttl",
        "ntriples" | "n-triples" => "nt",
        "nquads" | "n-quads" => "nq",
        "rdfxml" | "rdf/xml" | "xml" => "rdf",
        "json-ld" => "jsonld",
        other => other,
    };
    Format::from_extension(ext)
        .or_else(|| Format::from_media_type(&name))
        .ok_or_else(|| format!("unknown RDF format {name:?}").into())
}

/// The format of a file to read from its extension, before `.gz` if it is compressed.
fn input_format_of(path: &Path) -> Result<Format> {
    Format::from_extension(extension_of(path).0)
        .ok_or_else(|| format!("unknown RDF format for {}", path.display()).into())
}

/// The format of a file to write from its extension.
fn format_of(path: &Path) -> Result<Format> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    Format::from_extension(ext)
        .ok_or_else(|| format!("unknown RDF format for {}", path.display()).into())
}

fn results_format(name: &str) -> Result<QueryResultsFormat> {
    match name.to_ascii_lowercase().as_str() {
        "json" | "srj" => Ok(QueryResultsFormat::Json),
        "xml" | "srx" => Ok(QueryResultsFormat::Xml),
        "csv" => Ok(QueryResultsFormat::Csv),
        "tsv" => Ok(QueryResultsFormat::Tsv),
        other => QueryResultsFormat::from_media_type(other).ok_or_else(|| {
            format!("unknown results format {other:?} (csv, tsv, json, xml)").into()
        }),
    }
}

/// `tripletrail query`: runs a query and writes its results, rows as TSV (or `format`) and graphs
/// as Turtle (or `format`), to `output` or standard output.
pub(crate) fn query(
    source: &Source,
    query: &str,
    format: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let query = text(query)?;
    let engine = source.engine()?;
    // What the server says in its `TripleTrail-Warning` header (#1763, #2032).
    let mixed = Arc::new(MixedCrs::default());
    noting_mixed_crs(Some(Arc::clone(&mixed)), || {
        write_results(&engine, &query, format, output)
    })?;
    if let Some(warning) = mixed.warning() {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

/// Evaluates `query` and writes its results: rows are evaluated while they are written.
fn write_results(
    engine: &Engine,
    query: &str,
    format: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let results = engine.query(query)?;
    // The format of the file written to, when no format is given.
    let by_extension = || output.and_then(|p| p.extension()).and_then(|e| e.to_str());
    let mut out = writer(output)?;
    match results {
        QueryResults::Boolean(value) => {
            let format = results_format(format.or_else(by_extension).unwrap_or("tsv"))?;
            QueryResultsSerializer::from_format(format)
                .serialize_boolean_to_writer(&mut out, value)?;
            if output.is_none() {
                writeln!(out)?;
            }
        }
        QueryResults::Solutions(solutions) => {
            let format = results_format(format.or_else(by_extension).unwrap_or("tsv"))?;
            let mut serializer = QueryResultsSerializer::from_format(format)
                .serialize_solutions_to_writer(&mut out, solutions.variables().to_vec())?;
            for solution in solutions {
                serializer.serialize(&solution?)?;
            }
            serializer.finish()?;
            if output.is_none() && matches!(format, QueryResultsFormat::Json) {
                writeln!(out)?;
            }
        }
        QueryResults::Graph(triples) => {
            let format = rdf_format(format.or_else(by_extension).unwrap_or("ttl"))?;
            let mut serializer = QuadWriter::new(format, &mut out);
            for triple in triples {
                serializer.serialize_triple(&triple?)?;
            }
            serializer.finish()?;
        }
    }
    out.done()
}

/// `tripletrail update`: runs an update on a dataset on disk, where it is kept, or on files in
/// memory, whose dataset after the update is written to `output` (N-Quads on standard output
/// if omitted).
pub(crate) fn update(
    source: &Source,
    update: &str,
    format: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let update = text(update)?;
    if source.location.is_some() && output.is_some() {
        return Err(
            "--output is for --data files; with --location the dataset keeps the changes".into(),
        );
    }
    let engine = source.engine()?;
    let before = engine.store().len()?;
    engine.update(&update)?;
    let after = engine.store().len()?;
    eprintln!("{before} quads before, {after} after");
    if source.location.is_none() {
        let format = match (format, output) {
            (Some(f), _) => rdf_format(f)?,
            (None, Some(path)) => format_of(path)?,
            (None, None) => Format::Rdf(RdfFormat::NQuads),
        };
        write_quads(&engine, None, format, output)?;
    }
    Ok(())
}

/// `tripletrail dump`: writes every quad of a dataset on disk, or of one graph with `graph`
/// (`default` for the default graph), as N-Quads (or `format`).
pub(crate) fn dump(
    location: &Path,
    dataset: &str,
    store: StoreKind,
    graph: Option<&str>,
    format: Option<&str>,
    output: Option<&Path>,
) -> Result<()> {
    let source = Source {
        location: Some(location),
        dataset,
        store,
        data: &[],
        base: None,
        union_default_graph: false,
        text_properties: &[],
    };
    let engine = source.engine()?;
    let graph = match graph {
        None => None,
        Some("default") => Some(GraphName::DefaultGraph),
        Some(iri) => Some(GraphName::NamedNode(
            NamedNode::new(iri).map_err(|e| format!("--graph {iri:?}: {e}"))?,
        )),
    };
    let format = match (format, output) {
        (Some(f), _) => rdf_format(f)?,
        (None, Some(path)) => format_of(path)?,
        (None, None) => Format::Rdf(RdfFormat::NQuads),
    };
    write_quads(&engine, graph.as_ref(), format, output)
}

/// Writes the quads of `engine` (of one graph, if given): a format of triples takes one graph,
/// written as the default graph.
fn write_quads(
    engine: &Engine,
    graph: Option<&GraphName>,
    format: Format,
    output: Option<&Path>,
) -> Result<()> {
    let store = engine.store();
    // Refused before anything is written: named graphs, in a format of one graph.
    if graph.is_none() && !format.supports_datasets() {
        for g in store.named_graphs()? {
            if store
                .quads_for_pattern(None, None, None, Some(g.as_ref().into()))
                .next()
                .is_some()
            {
                return Err(format!(
                    "{} holds one graph, and the data has named graphs: give --graph, or write N-Quads or TriG",
                    format.name()
                )
                .into());
            }
        }
    }
    let mut out = writer(output)?;
    let mut serializer = QuadWriter::new(format, &mut out);
    let mut written = 0usize;
    let quads = match graph {
        Some(g) => store.quads_for_pattern(None, None, None, Some(g.as_ref())),
        None => store.iter(),
    };
    for quad in quads {
        write_quad(&mut serializer, quad?, format, graph.is_some())?;
        written += 1;
    }
    serializer.finish()?;
    out.done()?;
    eprintln!("{written} {}", plural(written, "quad"));
    Ok(())
}

/// One quad: in a format of triples, as a triple, which only the default graph's quads (or
/// those of the one graph asked for, `one_graph`) can be.
fn write_quad<W: Write>(
    serializer: &mut QuadWriter<W>,
    quad: Quad,
    format: Format,
    one_graph: bool,
) -> Result<()> {
    if format.supports_datasets() {
        serializer.serialize_quad(&quad)?;
    } else if quad.graph_name.is_default_graph() || one_graph {
        serializer.serialize_triple(quad.as_ref())?;
    } else {
        return Err(format!(
            "{} holds one graph, and the data has named graphs: give --graph, or write N-Quads or TriG",
            format.name()
        )
        .into());
    }
    Ok(())
}

/// What `tripletrail convert` does with the files.
pub(crate) struct Convert<'a> {
    pub inputs: &'a [PathBuf],
    /// The format of the input files, when their extensions don't say.
    pub syntax: Option<&'a str>,
    pub to: Option<&'a str>,
    pub output: Option<&'a Path>,
    /// Only parse, and report the first error of each file.
    pub validate: bool,
    /// Print how many triples or quads each file holds.
    pub count: bool,
    pub base: Option<&'a str>,
}

/// `tripletrail convert`: parses RDF files as they stream and writes them in another format
/// (N-Quads by default, or the extension of `output`), checks them (`validate`), or counts
/// their triples (`count`), as Jena's `riot`.
pub(crate) fn convert(c: &Convert) -> Result<()> {
    if c.inputs.is_empty() {
        return Err("give the RDF files to read".into());
    }
    let write = !c.validate && !c.count;
    let format = match (c.to, c.output) {
        (Some(f), _) => rdf_format(f)?,
        (None, Some(path)) => format_of(path)?,
        (None, None) => Format::Rdf(RdfFormat::NQuads),
    };
    let mut out = if write { Some(writer(c.output)?) } else { None };
    let mut serializer = out.as_mut().map(|o| QuadWriter::new(format, o));
    let mut failed = 0usize;
    for (index, input) in c.inputs.iter().enumerate() {
        let input_format = match c.syntax {
            Some(s) => rdf_format(s)?,
            None => input_format_of(input)?,
        };
        let parser = |f| {
            let parser = RdfParser::from_format(f);
            match c.base {
                Some(base) => parser
                    .with_base_iri(base)
                    .map_err(|e| format!("--base: {e}")),
                None => Ok(parser),
            }
        };
        let mut n = 0usize;
        let mut error = None;
        let scope = (c.inputs.len() > 1).then_some(index);
        let quads = match read_file(input_format, parser, input) {
            Ok(quads) => quads,
            // A document that can't be read at all, as a first parse error.
            Err(e) => Box::new(std::iter::once(Err(e))),
        };
        for quad in quads {
            match quad {
                Ok(quad) => {
                    n += 1;
                    if let Some(s) = serializer.as_mut() {
                        let quad = match scope {
                            Some(i) => scoped(quad, i),
                            None => quad,
                        };
                        write_quad(s, quad, format, false)?;
                    }
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        match error {
            Some(e) if c.validate || c.count => {
                failed += 1;
                let e = read_error(e, "--base IRI");
                println!("{}: {e}", input.display());
            }
            Some(e) => {
                let e = read_error(e, "--base IRI");
                return Err(format!("{}: {e}", input.display()).into());
            }
            None if c.count => println!("{}: {n} {}", input.display(), plural(n, "triple")),
            None if c.validate => {
                println!("{}: valid, {n} {}", input.display(), plural(n, "triple"));
            }
            None => {}
        }
    }
    if let Some(s) = serializer {
        s.finish()?;
    }
    if let Some(out) = out {
        out.done()?;
    }
    if failed > 0 {
        return Err(format!("{failed} of {} files are not valid", c.inputs.len()).into());
    }
    Ok(())
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        word.to_owned()
    } else {
        format!("{word}s")
    }
}

/// Loads a file whose blank nodes are its own: those of file `i` are renamed `f{i}_<label>`,
/// so files that use the same label do not share a blank node (labels are scoped to a
/// document, as Jena reads them).
fn load_scoped(engine: &Engine, path: &Path, i: usize) -> Result<()> {
    let mut error = None;
    let quads = read_file(input_format_of(path)?, rdf_parser, path)?
        .map_while(|q| q.map_err(|e| error = Some(e)).ok())
        .map(|q| scoped(q, i));
    engine.load_quads(quads)?;
    match error {
        Some(e) => Err(format!("{}: {}", path.display(), read_error(e, "--base IRI")).into()),
        None => Ok(()),
    }
}

/// `quad` with each blank node label `l` written `f{i}_l`: labels of different files stay
/// apart (no `f{i}_` is the start of another), and those of one file keep their identity.
fn scoped(quad: Quad, i: usize) -> Quad {
    let node = |b: BlankNode| BlankNode::new_unchecked(format!("f{i}_{}", b.as_str()));
    let subject = |s: NamedOrBlankNode| match s {
        NamedOrBlankNode::BlankNode(b) => NamedOrBlankNode::BlankNode(node(b)),
        s => s,
    };
    fn term(t: Term, node: &dyn Fn(BlankNode) -> BlankNode) -> Term {
        match t {
            Term::BlankNode(b) => Term::BlankNode(node(b)),
            Term::Triple(t) => {
                let t = *t;
                let s = match t.subject {
                    NamedOrBlankNode::BlankNode(b) => NamedOrBlankNode::BlankNode(node(b)),
                    s => s,
                };
                Term::Triple(Box::new(Triple::new(s, t.predicate, term(t.object, node))))
            }
            t => t,
        }
    }
    Quad::new(
        subject(quad.subject),
        quad.predicate,
        term(quad.object, &node),
        match quad.graph_name {
            GraphName::BlankNode(b) => GraphName::BlankNode(node(b)),
            g => g,
        },
    )
}

/// The store directory of `dataset` in `location`, refused when it is not a TripleTrail store.
fn store_dir(location: &Path, dataset: &str) -> Result<PathBuf> {
    let dir = location.join(dataset);
    if !dir.is_dir() {
        return Err(format!("no dataset {dataset:?} in {}", location.display()).into());
    }
    if !dir.join("FORMAT").is_file() && !dir.join("CURRENT").is_file() {
        return Err(format!(
            "{} is not a TripleTrail store (no FORMAT file): store commands read TripleTrail storage only",
            dir.display()
        )
        .into());
    }
    Ok(dir)
}

/// A store error, with what to do when a server holds the dataset.
fn store_error(
    dataset: &str,
    e: tripletrail::store::StoreError,
) -> Box<dyn std::error::Error + Send + Sync> {
    match e {
        tripletrail::store::StoreError::Locked(_) => {
            format!("dataset {dataset:?} is open in a server: stop the server first").into()
        }
        e => e.into(),
    }
}

/// The lines of `tripletrail store info` (#516).
fn store_info_text(dataset: &str, info: &tripletrail::store::StoreInfo) -> String {
    use std::fmt::Write as _;
    use tripletrail::store::{Version, bytes_text};
    let mut out = String::new();
    let _ = writeln!(
        out,
        "dataset {dataset}: store format {} (this build writes {})",
        info.format, info.build_format
    );
    if info.generation == 0 {
        let _ = writeln!(out, "no checkpoint yet");
    } else {
        let _ = writeln!(out, "checkpoint-{}:", info.generation);
        let width = info.files.iter().map(|f| f.name.len()).max().unwrap_or(0);
        for f in &info.files {
            let state = match f.version {
                Version::Current => "current",
                Version::Older => "older: rewritten by store upgrade",
                Version::Newer => "newer",
                Version::None => "",
            };
            let _ = writeln!(
                out,
                "  {:width$}  {:8}  {:>9}  {state}",
                f.name,
                f.tag.as_deref().unwrap_or("-"),
                bytes_text(f.bytes),
            );
        }
    }
    let _ = writeln!(out, "log: {}", bytes_text(info.log_bytes));
    if info.up_to_date() {
        let _ = writeln!(out, "up to date");
    } else {
        let _ = writeln!(out, "store upgrade would:");
        for step in &info.steps {
            let _ = writeln!(out, "  {} (about {})", step.what, bytes_text(step.bytes));
        }
    }
    if let Some(point) = &info.restore_point {
        let name = point.path.file_name().unwrap_or_default().to_string_lossy();
        let _ = writeln!(
            out,
            "restore point {name}: checkpoint-{} of before the upgrade by {}{}{}",
            point.generation,
            point.upgraded_by,
            if point.upgraded.is_none() {
                " (the upgrade is not done)"
            } else {
                ""
            },
            point
                .bytes_alone
                .map(|b| format!(", {} of its own", bytes_text(b)))
                .unwrap_or_default()
        );
        let _ = writeln!(
            out,
            "  store rollback goes back to it; store upgrade --finish removes it"
        );
    }
    out
}

/// `tripletrail store info` (#516).
pub(crate) fn store_info(location: &Path, dataset: &str, json: bool) -> Result<()> {
    let dir = store_dir(location, dataset)?;
    let info = tripletrail::store::Store::store_info(&dir).map_err(|e| store_error(dataset, e))?;
    if json {
        let out = tripletrail_server::store_info_json(dataset, &info);
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        print!("{}", store_info_text(dataset, &info));
    }
    Ok(())
}

/// `tripletrail store compact` (#759): the dataset rewritten without its dead terms.
pub(crate) fn store_compact(location: &Path, dataset: &str) -> Result<()> {
    let dir = store_dir(location, dataset)?;
    let started = std::time::Instant::now();
    let done = tripletrail::store::Store::compact(&dir, &mut |line| eprintln!("compact: {line}"))
        .map_err(|e| store_error(dataset, e))?;
    if done.dropped() == 0 {
        println!("dataset {dataset} has no dead terms: nothing to do");
        return Ok(());
    }
    let text = tripletrail::store::bytes_text;
    println!(
        "dataset {dataset} compacted in {:.1} s: {} of {} terms dropped, checkpoint {} instead of {}",
        started.elapsed().as_secs_f64(),
        done.dropped(),
        done.terms_before,
        text(done.bytes_after),
        text(done.bytes_before),
    );
    Ok(())
}

/// `tripletrail store upgrade` (#516).
pub(crate) fn store_upgrade(
    location: &Path,
    dataset: &str,
    dry_run: bool,
    finish: bool,
) -> Result<()> {
    let dir = store_dir(location, dataset)?;
    if finish {
        if tripletrail::store::Store::finish_upgrade(&dir).map_err(|e| store_error(dataset, e))? {
            println!("dataset {dataset}: restore point removed");
        } else {
            println!("dataset {dataset} has no restore point: nothing to do");
        }
        return Ok(());
    }
    if dry_run {
        let info =
            tripletrail::store::Store::store_info(&dir).map_err(|e| store_error(dataset, e))?;
        if info.up_to_date() {
            println!("dataset {dataset} is up to date: nothing to do");
        } else {
            println!("store upgrade would:");
            for step in &info.steps {
                println!(
                    "  {} (about {})",
                    step.what,
                    tripletrail::store::bytes_text(step.bytes)
                );
            }
        }
        return Ok(());
    }
    let started = std::time::Instant::now();
    let mut ran = false;
    let after = tripletrail::store::Store::upgrade(&dir, &mut |line| {
        ran = true;
        eprintln!("upgrade: {line}");
    })
    .map_err(|e| store_error(dataset, e))?;
    if ran {
        println!(
            "dataset {dataset} upgraded in {:.1} s: store format {}, checkpoint-{}, {}",
            started.elapsed().as_secs_f64(),
            after.format,
            after.generation,
            if after.up_to_date() {
                "up to date"
            } else {
                "not up to date (run store info)"
            }
        );
    } else {
        println!("dataset {dataset} is up to date: nothing to do");
    }
    Ok(())
}

/// `tripletrail store rollback` (#517).
pub(crate) fn store_rollback(location: &Path, dataset: &str, force: bool) -> Result<()> {
    let dir = store_dir(location, dataset)?;
    let done =
        tripletrail::store::Store::rollback(&dir, force).map_err(|e| store_error(dataset, e))?;
    println!(
        "dataset {dataset} rolled back to checkpoint-{}: {}",
        done.generation,
        if done.drops_writes() {
            format!("dropped {}", done.text())
        } else {
            done.text()
        }
    );
    Ok(())
}

/// `tripletrail disk-usage` (#152): what a dataset on disk takes, by kind of file (numbered
/// pieces and runs counted under their kind, as `dict.bin`) and, read from every key, what
/// the dictionary's keys take by kind of term, and its dead terms, which no quad uses any more
/// (#758), and the transformations its derived spatial data was built with (#523). Text, or
/// JSON with `json`.
pub(crate) fn disk_usage(location: &Path, dataset: &str, json: bool) -> Result<()> {
    let dir = location.join(dataset);
    if !dir.is_dir() {
        return Err(format!("no dataset {dataset:?} in {}", location.display()).into());
    }
    let mut files = std::collections::BTreeMap::<String, u64>::new();
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)?.flatten() {
            let meta = e.metadata()?;
            if meta.is_dir() {
                stack.push(e.path());
            } else {
                *files
                    .entry(file_kind(&e.file_name().to_string_lossy()))
                    .or_default() += meta.len();
            }
        }
    }
    // A TripleTrail store has a FORMAT file; another folder (an Oxigraph store, any
    // directory) is refused rather than reported as empty.
    if !dir.join("FORMAT").is_file() {
        return Err(format!(
            "{} is not a TripleTrail store (no FORMAT file): disk-usage reads TripleTrail storage only",
            dir.display()
        )
        .into());
    }
    let total: u64 = files.values().sum();
    let store = match tripletrail::store::Store::open_read_only(&dir) {
        Ok(store) => store,
        Err(tripletrail::store::StoreError::Locked(_)) => {
            return Err(format!(
                "dataset {dataset:?} is open in a server: stop the server, or copy the folder and run disk-usage on the copy"
            )
            .into());
        }
        Err(e) => return Err(e.into()),
    };
    let usage = store.dictionary_usage();
    // Terms no quad uses any more: the dictionary only grows (#758).
    let dead = store
        .dead_terms(&|| false)
        .ok_or("reading the dead terms was stopped")?;
    // Keys written since the last checkpoint are in the log, not yet in dict.bin.
    let in_log = files
        .iter()
        .any(|(name, &bytes)| name.starts_with("wal") && name.ends_with(".log") && bytes > 0);
    // The transformations the derived spatial data was built with (#523).
    let build_stamp = tripletrail::geo::transform_stamp();
    let (geometry_stamps, index_stamp) = match tripletrail::store::transform_stamps(&dir) {
        Some((cp, stamps)) => (stamps, tripletrail::spatial::saved_transform_stamp(&cp)),
        None => (Vec::new(), None),
    };
    // Each stamp with whether the data saved with it is current for this build: a stamp of
    // other transformations can be, for data with no BD72 geometry (#1033).
    let mut saved_stamps = geometry_stamps.clone();
    saved_stamps.extend(index_stamp);
    saved_stamps.sort_unstable();
    saved_stamps.dedup();
    let stale = saved_stamps.iter().any(|&(_, current)| !current);
    if json {
        let hex = |s: u64| format!("{s:016x}");
        let out = serde_json::json!({
            "dataset": dataset,
            "transforms": {
                "build": hex(build_stamp),
                "geometries": geometry_stamps.iter().map(|&(s, _)| hex(s)).collect::<Vec<_>>(),
                "spatialIndex": index_stamp.map(|(s, _)| hex(s)),
                "current": !stale,
            },
            "bytes": total,
            "files": files,
            "keysInLog": in_log,
            "dictionary": usage.iter().map(|u| serde_json::json!({
                "kind": u.kind,
                "keys": u.keys,
                "bytes": u.bytes,
                "prefixBytes": u.prefix_bytes,
                "namespaceBytes": u.namespace_bytes,
            })).collect::<Vec<_>>(),
            "deadTerms": {
                "terms": dead.terms,
                "dead": dead.dead,
                "keyBytes": dead.key_bytes,
                "geometryBytes": dead.geometry_bytes,
            },
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    let share = |b: u64, of: u64| {
        if of == 0 {
            0.0
        } else {
            100.0 * b as f64 / of as f64
        }
    };
    println!("{dataset}: {} on disk", size(total));
    let mut by_size: Vec<_> = files.iter().collect();
    by_size.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (name, bytes) in by_size {
        println!(
            "  {name:<14} {:>10} {:>5.1}%",
            size(*bytes),
            share(*bytes, total)
        );
    }
    let keys: u64 = usage.iter().map(|u| u.bytes).sum();
    println!("dictionary keys: {}", size(keys));
    if in_log {
        println!(
            "  (keys written since the last checkpoint are counted here but are still in wal.log, not dict.bin)"
        );
    }
    println!(
        "  {:<11} {:>13} {:>10} {:>6} {:>10} {:>10}",
        "kind", "keys", "bytes", "%", "datatype", "namespace"
    );
    for u in &usage {
        println!(
            "  {:<11} {:>13} {:>10} {:>5.1}% {:>10} {:>10}",
            u.kind,
            u.keys,
            size(u.bytes),
            share(u.bytes, keys),
            size(u.prefix_bytes),
            size(u.namespace_bytes)
        );
    }
    println!(
        "dead terms (no quad uses them; the dictionary only grows): {} of {} ({:.1}%), keys {}, geometries {}",
        dead.dead,
        dead.terms,
        share(dead.dead, dead.terms),
        size(dead.key_bytes),
        size(dead.geometry_bytes)
    );
    let describe = tripletrail::geo::describe_transform_stamp;
    println!("transformations: this build has {}", describe(build_stamp));
    if saved_stamps.is_empty() {
        println!("  no derived spatial data saved");
    }
    for &(s, current) in &saved_stamps {
        let what = match (
            geometry_stamps.contains(&(s, current)),
            index_stamp == Some((s, current)),
        ) {
            (true, true) => "lon/lat boxes and spatial index",
            (true, false) => "lon/lat boxes",
            _ => "spatial index",
        };
        let state = if current {
            "current"
        } else {
            "derived again at the next open, saved at the next checkpoint"
        };
        println!("  {what} built with {}: {state}", describe(s));
    }
    Ok(())
}

/// Bytes in kB, MB or GB (powers of 1,000).
fn size(b: u64) -> String {
    match b {
        0..1_000 => format!("{b} B"),
        1_000..1_000_000 => format!("{:.1} kB", b as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", b as f64 / 1e6),
        _ => format!("{:.2} GB", b as f64 / 1e9),
    }
}

/// A store file's kind: its name without the numbers of pieces and runs (`dict-2.bin` and
/// `spog.3a.seg` count as `dict.bin` and `spog.seg`), as tripletrail-bench groups them.
fn file_kind(name: &str) -> String {
    let b = name.as_bytes();
    let digits = |from: usize| from + b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        // `-12`: left out.
        if b[i] == b'-' && digits(i + 1) > i + 1 {
            i = digits(i + 1);
            continue;
        }
        // `.12.`, `.12a.` or `.12r.`: one dot.
        if b[i] == b'.' && digits(i + 1) > i + 1 {
            let mut j = digits(i + 1);
            if j < b.len() && (b[j] == b'a' || b[j] == b'r') {
                j += 1;
            }
            if j < b.len() && b[j] == b'.' {
                i = j;
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_kinds() {
        for (name, kind) in [
            ("dict.bin", "dict.bin"),
            ("dict-2.bin", "dict.bin"),
            ("spog.3.seg", "spog.seg"),
            ("spog.12a.seg", "spog.seg"),
            ("wal-1.log", "wal.log"),
            ("CURRENT", "CURRENT"),
        ] {
            assert_eq!(super::file_kind(name), kind, "{name}");
        }
    }
}
