//! Reading `.rete` files (#505): one immutable RDF file of the [rete](https://github.com/caviri/rete)
//! project, read here as N-Quads text, so that every loader takes it as it takes N-Quads.
//!
//! The reader follows rete's `docs/SPEC.md` for formats `0x07` and `0x08`. It reads the
//! 128-byte header, the root block (the section table and the unit roots), the dictionary's
//! four front-coded sections, the default graph's SPO tiles and, when the file has named
//! graphs, the quad index's SPOG tiles. It needs nothing else: the other permutations, the
//! label and text indexes and the pyramid are for queries. The dictionary is read one chunk at
//! a time, kept in a cache of bounded size, so that memory does not grow with the file. Other
//! format versions and the optional derived IRIs of `0x08` are refused with a message that
//! suggests `rete export`.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The magic at the start of a `.rete` file.
pub const MAGIC: &[u8; 4] = b"RETE";

const HEADER_LEN: usize = 128;
/// Header flags this reader knows: named graphs, quoted triples, text over named graphs,
/// graph-major quads (never set from `0x07`) and class clusters.
const KNOWN_FLAGS: u8 = 0b1_1111;
const F_NAMED: u8 = 0b1;
const F_GRAPH_MAJOR: u8 = 0b1000;
/// Front sections are relative to the front base, data sections (kind 16 and up) to the data
/// offset.
const KIND_DICT_LEAVES: u8 = 2;
const KIND_INDEX_LEAVES: u8 = 3;
const KIND_QUAD_LEAVES: u8 = 4;
const KIND_DICT: u8 = 16;
const KIND_INDEX: u8 = 17;
const KIND_QUAD: u8 = 18;
const TAG_DICT: u8 = 1;
const TAG_INDEX: u8 = 2;
const TAG_QUAD: u8 = 3;
/// The quad index's SPOG order.
const ORDER_SPOG: u64 = 6;
/// Decompression bounds: a block whose size the writer did not record, and the unit roots.
const BLOCK_CEILING: u64 = 4 << 20;
const UNIT_MAX: u64 = 16 << 20;
/// The most this reader reads or decompresses for one block, whatever the file says: rete's
/// writer cuts tiles and chunks at about 64 KiB and leaves at 64 KiB at most.
const MAX_BLOCK: u64 = 16 << 20;
/// The most the terms of one dictionary chunk may take, decoded.
const MAX_DECODED: usize = 64 << 20;
/// The N-Quads text written at a time.
const OUT_BYTES: usize = 64 << 10;

type Result<T> = std::result::Result<T, String>;

fn bad(what: &str) -> String {
    format!("malformed .rete file: {what}")
}

/// Why an upload's `.rete` file was not read.
#[derive(Debug)]
pub enum Upload {
    /// Its N-Quads text is longer than this many bytes.
    TooLarge(usize),
    /// It is not a `.rete` file TripleTrail reads, or it is malformed.
    Bad(String),
}

/// A `.rete` file held in memory (an upload) as N-Quads text, of at most `limit` bytes: the
/// text of a few bytes of tiles can be much longer, so it is bounded on its own.
pub fn nquads_of(bytes: &[u8], limit: usize) -> std::result::Result<Vec<u8>, Upload> {
    let mut out = Vec::new();
    Rete::from_reader(std::io::Cursor::new(bytes))
        .map_err(Upload::Bad)?
        .into_nquads(UPLOAD_CACHE)
        .take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| Upload::Bad(e.to_string()))?;
    if out.len() > limit {
        return Err(Upload::TooLarge(limit));
    }
    Ok(out)
}

/// The dictionary chunks the reading of an upload keeps decoded.
const UPLOAD_CACHE: usize = 64 << 20;

/// Whether `bytes` start like a `.rete` file.
pub fn is_rete(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// A bounds-checked cursor over untrusted bytes, with rete's unsigned LEB128 varints.
struct Cur<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cur<'a> {
    fn new(b: &'a [u8]) -> Self {
        Cur { b, pos: 0 }
    }
    fn done(&self) -> bool {
        self.pos >= self.b.len()
    }
    fn uv(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self
                .b
                .get(self.pos)
                .ok_or_else(|| bad("truncated varint"))?;
            self.pos += 1;
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(bad("varint too long"))
    }
    fn u32v(&mut self) -> Result<u32> {
        u32::try_from(self.uv()?).map_err(|_| bad("id out of range"))
    }
    fn count(&mut self) -> Result<usize> {
        // Nothing is allocated by a count: a loop over a bad one stops at the end of the bytes.
        usize::try_from(self.uv()?).map_err(|_| bad("count out of range"))
    }
    fn u8(&mut self) -> Result<u8> {
        let v = *self.b.get(self.pos).ok_or_else(|| bad("truncated"))?;
        self.pos += 1;
        Ok(v)
    }
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| bad("overflow"))?;
        let s = self.b.get(self.pos..end).ok_or_else(|| bad("truncated"))?;
        self.pos = end;
        Ok(s)
    }
    fn lp(&mut self) -> Result<&'a [u8]> {
        let n = usize::try_from(self.uv()?).map_err(|_| bad("length"))?;
        self.bytes(n)
    }
}

fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or_default())
}

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or_default())
}

/// `a + b`, or the malformed-file error when it overflows.
fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b)
        .ok_or_else(|| bad("offset or id out of range"))
}

fn unzigzag(u: u64) -> i64 {
    ((u >> 1) as i64) ^ -((u & 1) as i64)
}

/// A block of the file: its absolute offset and stored length.
#[derive(Clone, Copy)]
struct Span {
    off: u64,
    len: u64,
}

/// One dictionary chunk: the id of its first term and where it is stored.
struct Chunk {
    first_id: u64,
    at: Span,
}

/// The file, opened: the header facts it needs and the directories of what it reads.
pub struct Rete<R = File> {
    file: R,
    file_len: u64,
    version: u8,
    dict_codec: u8,
    block_codec: u8,
    /// Chunks of the shared, subject-only, object-only and predicate sections.
    sections: [Vec<Chunk>; 4],
    shared: u64,
    max_chunk: u64,
    spo: Vec<Span>,
    max_tile: u64,
    /// SPOG tiles, and whether each is stored raw.
    spog: Vec<(Span, bool)>,
    max_quad_tile: u64,
}

fn decompress(codec: u8, bytes: &[u8], cap: u64) -> Result<Vec<u8>> {
    let cap = usize::try_from(cap.min(MAX_BLOCK)).unwrap_or(usize::MAX);
    match codec {
        0 => Ok(bytes.to_vec()),
        1 => zstd::bulk::decompress(bytes, cap).map_err(|e| bad(&format!("zstd: {e}"))),
        c => Err(format!("unsupported .rete codec {c}")),
    }
}

impl Rete<File> {
    /// Open a `.rete` file and read its directories.
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Rete::from_reader(file)
    }
}

impl<R: Read + Seek> Rete<R> {
    /// Read the directories of a `.rete` file from `file`.
    pub fn from_reader(mut file: R) -> Result<Self> {
        let file_len = file
            .seek(SeekFrom::End(0))
            .and_then(|n| file.seek(SeekFrom::Start(0)).map(|_| n))
            .map_err(|e| format!("reading the .rete file: {e}"))?;
        let mut h = [0u8; HEADER_LEN];
        file.read_exact(&mut h)
            .map_err(|_| bad("shorter than its header"))?;
        if &h[0..4] != MAGIC {
            return Err("not a .rete file (no RETE magic)".into());
        }
        let version = h[4];
        let flags = h[5];
        if !(0x07..=0x08).contains(&version) || flags & !KNOWN_FLAGS != 0 {
            let what = if (0x07..=0x08).contains(&version) {
                format!(
                    "format 0x{version:02x} with features this reader does not know (flags 0x{flags:02x}, such as derived IRIs)"
                )
            } else {
                format!("format 0x{version:02x}")
            };
            return Err(format!(
                "unsupported .rete {what}; TripleTrail reads formats 0x07 and 0x08. \
                 Convert it with `rete export <file> --format nq` and load the N-Quads"
            ));
        }
        if usize::from(u16::from_le_bytes([h[6], h[7]])) != HEADER_LEN
            || le64(&h, 24) != file_len
            || h[77] != 0
            || flags & F_GRAPH_MAJOR != 0
        {
            return Err(bad("header (length, file length or id widths)"));
        }
        let root_len = u64::from(le32(&h, 32));
        let card_len = u64::from(le32(&h, 36));
        let data_offset = le64(&h, 40);
        let front_base = add(HEADER_LEN as u64, add(root_len, card_len)?)?;
        if front_base > data_offset || data_offset > file_len {
            return Err(bad("region bounds"));
        }
        let (dict_codec, block_codec, internal) = (h[73], h[74], h[75]);

        let mut rete = Rete {
            file,
            file_len,
            version,
            dict_codec,
            block_codec,
            sections: Default::default(),
            shared: 0,
            max_chunk: BLOCK_CEILING,
            spo: Vec::new(),
            max_tile: BLOCK_CEILING,
            spog: Vec::new(),
            max_quad_tile: BLOCK_CEILING,
        };
        let root = rete.read(Span {
            off: HEADER_LEN as u64,
            len: root_len,
        })?;
        let mut c = Cur::new(&root);
        if c.u8()? != 1 {
            return Err(bad("root block version"));
        }
        let n = usize::from(c.u8()?);
        // kind → (absolute offset, length, largest block)
        let mut kinds: HashMap<u8, (u64, u64, u64)> = HashMap::new();
        for _ in 0..n {
            let e = c.bytes(38)?;
            let base = if e[0] < 16 { front_base } else { data_offset };
            let off = base
                .checked_add(le64(e, 6))
                .ok_or_else(|| bad("section offset"))?;
            let len = le64(e, 14);
            if off.checked_add(len).is_none_or(|end| end > file_len) {
                return Err(bad("section outside the file"));
            }
            let max = match le32(e, 2) {
                0 => BLOCK_CEILING,
                m => u64::from(m),
            };
            kinds.insert(e[0], (off, len, max));
        }
        let ulen = c.bytes(4).map(|b| le32(b, 0))?;
        let units_raw = decompress(internal, c.bytes(ulen as usize)?, UNIT_MAX)?;
        let mut units: HashMap<u8, &[u8]> = HashMap::new();
        let mut c = Cur::new(&units_raw);
        while !c.done() {
            let tag = c.u8()?;
            units.insert(tag, c.lp()?);
        }
        let section = |k: u8| kinds.get(&k).copied().ok_or_else(|| bad("missing section"));
        let unit = |t: u8| {
            units
                .get(&t)
                .copied()
                .ok_or_else(|| bad("missing unit root"))
        };

        // The dictionary: shared, subject-only, object-only, predicates.
        let (dleaves, ..) = section(KIND_DICT_LEAVES)?;
        let (dict, _, dict_max) = section(KIND_DICT)?;
        let (.., dleaves_max) = section(KIND_DICT_LEAVES)?;
        rete.max_chunk = dict_max;
        let mut c = Cur::new(unit(TAG_DICT)?);
        for si in 0..4 {
            let term_count = c.uv()?;
            if version >= 0x08 {
                for _ in 0..5 {
                    c.uv()?;
                }
            }
            let restart = c.uv()?;
            let _n_chunks = c.count()?;
            let data_off = c.uv()?;
            let _data_len = c.uv()?;
            if si == 0 {
                rete.shared = term_count;
            }
            for _ in 0..c.count()? {
                let n = c.count()?;
                let (off, len) = (c.uv()?, c.uv()?);
                let _run = c.uv()?;
                let mut at = add(dict, add(data_off, c.uv()?)?)?;
                c.lp()?;
                let leaf = rete.leaf(internal, add(dleaves, off)?, len, dleaves_max)?;
                let mut l = Cur::new(&leaf);
                let mut run = 0u64;
                for i in 0..n {
                    let d = l.uv()?;
                    run = if i == 0 { d } else { add(run, d)? };
                    l.lp()?;
                    let len = l.uv()?;
                    if len == 0 {
                        return Err("this .rete file has derived IRIs, which TripleTrail does not read; \
                                    convert it with `rete export <file> --format nq` and load the N-Quads"
                            .into());
                    }
                    let first_id = run
                        .checked_mul(restart)
                        .ok_or_else(|| bad("run out of range"))?;
                    rete.sections[si].push(Chunk {
                        first_id: add(first_id, 1)?,
                        at: Span { off: at, len },
                    });
                    at = add(at, len)?;
                }
            }
        }

        // The default graph's SPO tiles.
        let (ileaves, _, ileaves_max) = section(KIND_INDEX_LEAVES)?;
        let (index, _, index_max) = section(KIND_INDEX)?;
        rete.max_tile = index_max;
        let mut c = Cur::new(unit(TAG_INDEX)?);
        for _ in 0..c.count()? {
            let si = c.uv()?;
            let _n_tiles = c.count()?;
            let data_off = c.uv()?;
            let _data_len = c.uv()?;
            for _ in 0..c.count()? {
                let n = c.count()?;
                let (off, len) = (c.uv()?, c.uv()?);
                let (_min, _max) = (c.uv()?, c.uv()?);
                let mut at = add(index, add(data_off, c.uv()?)?)?;
                if si != 0 {
                    continue;
                }
                let leaf = rete.leaf(internal, add(ileaves, off)?, len, ileaves_max)?;
                let mut l = Cur::new(&leaf);
                for _ in 0..n {
                    let (_d, _span, len) = (l.uv()?, l.uv()?, l.uv()?);
                    rete.spo.push(Span { off: at, len });
                    at = add(at, len)?;
                }
            }
        }

        // The named graphs' SPOG tiles.
        if flags & F_NAMED != 0 {
            let (qleaves, _, qleaves_max) = section(KIND_QUAD_LEAVES)?;
            let (quad, _, quad_max) = section(KIND_QUAD)?;
            rete.max_quad_tile = quad_max;
            let mut c = Cur::new(unit(TAG_QUAD)?);
            let (_graphs, _quads, _block) = (c.uv()?, c.uv()?, c.uv()?);
            c.lp()?;
            let _gdir_len = c.uv()?;
            let mut spog = false;
            for _ in 0..c.count()? {
                let si = c.uv()?;
                let _n_tiles = c.count()?;
                for _ in 0..c.count()? {
                    let n = c.count()?;
                    let (off, len) = (c.uv()?, c.uv()?);
                    for _ in 0..4 {
                        c.uv()?;
                    }
                    let mut at = add(quad, c.uv()?)?;
                    if si != ORDER_SPOG {
                        continue;
                    }
                    spog = true;
                    let leaf = rete.leaf(internal, add(qleaves, off)?, len, qleaves_max)?;
                    let mut l = Cur::new(&leaf);
                    for _ in 0..n {
                        for _ in 0..4 {
                            l.uv()?;
                        }
                        let stored = l.uv()?;
                        for _ in 0..4 {
                            l.uv()?;
                        }
                        let len = stored >> 1;
                        rete.spog.push((Span { off: at, len }, stored & 1 == 1));
                        at = add(at, len)?;
                    }
                }
            }
            if !spog {
                return Err(bad("named graphs without an SPOG order"));
            }
        }
        Ok(rete)
    }

    /// The stored bytes of a block, which must lie in the file and be at most [`MAX_BLOCK`].
    fn read(&mut self, at: Span) -> Result<Vec<u8>> {
        if at.len > MAX_BLOCK || add(at.off, at.len)? > self.file_len {
            return Err(bad("a block outside the file or too large"));
        }
        let len = usize::try_from(at.len).map_err(|_| bad("block too large"))?;
        let mut buf = vec![0u8; len];
        self.file
            .seek(SeekFrom::Start(at.off))
            .and_then(|_| self.file.read_exact(&mut buf))
            .map_err(|e| format!("reading the .rete file: {e}"))?;
        Ok(buf)
    }

    fn leaf(&mut self, codec: u8, off: u64, len: u64, cap: u64) -> Result<Vec<u8>> {
        let stored = self.read(Span { off, len })?;
        decompress(codec, &stored, cap)
    }

    /// The format version, `0x07` or `0x08`.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The stored bytes of the tiles [`NQuads`] reads: what its progress counts up to.
    pub fn tile_bytes(&self) -> u64 {
        let spo = self.spo.iter().map(|t| t.len);
        spo.chain(self.spog.iter().map(|(t, _)| t.len)).sum()
    }

    /// The file as N-Quads text, with a dictionary cache of at most `cache_bytes`.
    pub fn into_nquads(self, cache_bytes: usize) -> NQuads<R> {
        NQuads {
            rete: self,
            progress: Arc::default(),
            cache: HashMap::new(),
            order: VecDeque::new(),
            cached: 0,
            cache_bytes,
            next_tile: 0,
            next_quad_tile: 0,
            rows: Vec::new(),
            row: 0,
            out: Vec::new(),
            pos: 0,
            only: None,
            other_graphs: Default::default(),
        }
    }
}

/// The terms of one decoded dictionary chunk.
type Terms = Rc<Vec<Box<str>>>;

/// The terms of a dictionary chunk's front-coded body, and the bytes they take. Front coding
/// lets each entry repeat the previous term, so a small body could decode to a huge one: the
/// decoded terms may take at most [`MAX_DECODED`].
fn decode_chunk(body: &[u8]) -> Result<(Vec<Box<str>>, usize)> {
    let mut terms = Vec::new();
    let mut c = Cur::new(body);
    let mut prev: Vec<u8> = Vec::new();
    let mut size = 0usize;
    while !c.done() {
        let shared = usize::try_from(c.uv()?).map_err(|_| bad("prefix"))?;
        let suffix = c.lp()?;
        if shared > prev.len() {
            return Err(bad("front coding"));
        }
        prev.truncate(shared);
        prev.extend_from_slice(suffix);
        // A term is at most its chunk's body long, which is at most MAX_BLOCK.
        size = size.saturating_add(prev.len() + 24);
        if size > MAX_DECODED {
            return Err(bad("a dictionary chunk decodes to too many bytes"));
        }
        let t = std::str::from_utf8(&prev).map_err(|_| bad("term is not UTF-8"))?;
        terms.push(Box::from(t));
    }
    Ok((terms, size))
}

/// A [`Read`] of a `.rete` file's statements as N-Quads, one tile at a time.
pub struct NQuads<R = File> {
    rete: Rete<R>,
    progress: Arc<AtomicU64>,
    cache: HashMap<(usize, usize), Terms>,
    order: VecDeque<((usize, usize), usize)>,
    cached: usize,
    cache_bytes: usize,
    next_tile: usize,
    next_quad_tile: usize,
    /// The rows of the tile being written: subject, predicate, object and graph ids (graph 0
    /// for the default graph).
    rows: Vec<[u64; 4]>,
    row: usize,
    out: Vec<u8>,
    pos: usize,
    /// With [`NQuads::only_graph`]: the graph's token, and its id once a row named it.
    only: Option<(String, Option<u64>)>,
    /// With [`NQuads::only_graph`]: the ids of other graphs, so each is looked up once.
    other_graphs: std::collections::HashSet<u64>,
}

impl<R: Read + Seek> NQuads<R> {
    /// Only the quads of the named graph `iri`, which keep its name; the default graph is
    /// left out (#505).
    pub fn only_graph(mut self, iri: &str) -> Self {
        self.only = Some((format!("<{iri}>"), None));
        self.next_tile = self.rete.spo.len();
        self
    }

    /// The stored bytes of the tiles read so far, of [`Rete::tile_bytes`].
    pub fn progress(&self) -> Arc<AtomicU64> {
        self.progress.clone()
    }

    /// The chunk of section `si` that holds `id`, and the id of its first term.
    fn term(&mut self, si: usize, id: u64) -> Result<(Terms, u64)> {
        let chunks = &self.rete.sections[si];
        let ci = chunks.partition_point(|c| c.first_id <= id);
        if ci == 0 {
            return Err(bad("term id 0"));
        }
        let ci = ci - 1;
        let (first, at) = (chunks[ci].first_id, chunks[ci].at);
        if let Some(t) = self.cache.get(&(si, ci)) {
            return Ok((t.clone(), first));
        }
        let stored = self.rete.read(at)?;
        let body = decompress(self.rete.dict_codec, &stored, self.rete.max_chunk)?;
        let (terms, size) = decode_chunk(&body)?;
        let terms = Rc::new(terms);
        while self.cached + size > self.cache_bytes
            && let Some((key, n)) = self.order.pop_front()
        {
            self.cache.remove(&key);
            self.cached -= n;
        }
        self.cache.insert((si, ci), terms.clone());
        self.order.push_back(((si, ci), size));
        self.cached += size;
        Ok((terms, first))
    }

    fn write_term(&mut self, si: usize, id: u64) -> Result<()> {
        let t = self.token(si, id)?;
        self.out.extend_from_slice(triple_terms(&t).as_bytes());
        self.out.push(b' ');
        Ok(())
    }

    /// The token of `id` in the role `si` (1 subject or graph, 2 object, 3 predicate).
    fn token(&mut self, si: usize, id: u64) -> Result<Box<str>> {
        let (si, local) = match si {
            // A subject or graph: shared, then subject-only; an object: shared, then object-only.
            1 | 2 if id <= self.rete.shared => (0, id),
            1 | 2 => (si, id - self.rete.shared),
            _ => (si, id),
        };
        let (terms, first) = self.term(si, local)?;
        terms
            .get(usize::try_from(local - first).unwrap_or(usize::MAX))
            .cloned()
            .ok_or_else(|| bad("term id past its chunk"))
    }

    /// Whether a row of graph `g` is written.
    fn wanted(&mut self, g: u64) -> Result<bool> {
        let Some((iri, id)) = &self.only else {
            return Ok(true);
        };
        if let Some(id) = id {
            return Ok(*id == g);
        }
        if g == 0 || self.other_graphs.contains(&g) {
            return Ok(false);
        }
        let iri = iri.clone();
        let yes = *self.token(1, g)? == *iri;
        if yes && let Some((_, id)) = &mut self.only {
            *id = Some(g);
        } else if !yes {
            self.other_graphs.insert(g);
        }
        Ok(yes)
    }

    /// Decode the next tile's rows into `rows`; false at the end.
    fn next_tile(&mut self) -> Result<bool> {
        self.rows.clear();
        self.row = 0;
        if let Some(&at) = self.rete.spo.get(self.next_tile) {
            self.next_tile += 1;
            self.progress.fetch_add(at.len, Ordering::Relaxed);
            let stored = self.rete.read(at)?;
            let tile = decompress(self.rete.block_codec, &stored, self.rete.max_tile)?;
            let mut c = Cur::new(&tile);
            for _ in 0..7 {
                c.uv()?; // the zone map
            }
            let mut a = 0u64;
            for _ in 0..c.count()? {
                a = add(a, c.uv()?)?;
                let mut b = 0u64;
                for _ in 0..c.count()? {
                    b = add(b, c.uv()?)?;
                    let mut o = 0u64;
                    for _ in 0..c.count()? {
                        o = add(o, c.uv()?)?;
                        self.rows.push([a, b, o, 0]);
                    }
                }
            }
            return Ok(true);
        }
        if let Some(&(at, raw)) = self.rete.spog.get(self.next_quad_tile) {
            self.next_quad_tile += 1;
            self.progress.fetch_add(at.len, Ordering::Relaxed);
            let stored = self.rete.read(at)?;
            let tile = if raw {
                stored
            } else {
                decompress(self.rete.block_codec, &stored, self.rete.max_quad_tile)?
            };
            let mut c = Cur::new(&tile);
            let mut a = 0u64;
            let mut prev = 0i64;
            for _ in 0..c.u32v()? {
                a = add(a, c.uv()?)?;
                let mut b = 0u64;
                for _ in 0..c.u32v()? {
                    b = add(b, c.uv()?)?;
                    let mut o = 0u64;
                    for _ in 0..c.u32v()? {
                        o = add(o, c.uv()?)?;
                        prev = prev
                            .checked_add(unzigzag(c.uv()?))
                            .ok_or_else(|| bad("graph id"))?;
                        let g = i64::try_from(a)
                            .ok()
                            .and_then(|a| a.checked_add(prev))
                            .and_then(|g| u64::try_from(g).ok())
                            .filter(|&g| g > 0)
                            .ok_or_else(|| bad("graph id"))?;
                        self.rows.push([a, b, o, g]);
                    }
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Write rows as N-Quads into `out`, about [`OUT_BYTES`] at a time (a row of large terms
    /// can pass it); false at the end.
    fn fill(&mut self) -> Result<bool> {
        self.out.clear();
        self.pos = 0;
        while self.out.len() < OUT_BYTES {
            if self.row >= self.rows.len() && !self.next_tile()? {
                break;
            }
            let Some(&[s, p, o, g]) = self.rows.get(self.row) else {
                continue;
            };
            self.row += 1;
            if !self.wanted(g)? {
                continue;
            }
            self.write_term(1, s)?;
            self.write_term(3, p)?;
            self.write_term(2, o)?;
            if g != 0 {
                self.write_term(1, g)?;
            }
            self.out.extend_from_slice(b".\n");
        }
        // A graph the file does not hold is a mistake, not an empty load.
        if self.out.is_empty()
            && let Some((iri, None)) = &self.only
        {
            return Err(format!("the .rete file has no named graph {iri}"));
        }
        Ok(!self.out.is_empty())
    }
}

impl<R: Read + Seek> Read for NQuads<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.out.len() && !self.fill().map_err(std::io::Error::other)? {
            return Ok(0);
        }
        let n = buf.len().min(self.out.len() - self.pos);
        buf[..n].copy_from_slice(&self.out[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// A term as N-Quads writes it: rete stores a quoted triple as `<< s p o >>`, which RDF 1.2
/// N-Quads writes `<<( s p o )>>`.
fn triple_terms(t: &str) -> std::borrow::Cow<'_, str> {
    if !t.starts_with("<<") {
        return t.into();
    }
    let mut out = String::with_capacity(t.len() + 8);
    let mut chars = t.chars().peekable();
    let (mut in_literal, mut in_iri) = (false, false);
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if in_literal => {
                out.push(ch);
                out.extend(chars.next());
                continue;
            }
            '"' if !in_iri => in_literal = !in_literal,
            '<' if !in_literal && !in_iri => {
                if chars.peek() == Some(&'<') {
                    chars.next();
                    out.push_str("<<(");
                    continue;
                }
                in_iri = true;
            }
            '>' if in_iri => in_iri = false,
            '>' if !in_literal && chars.peek() == Some(&'>') => {
                chars.next();
                out.push_str(")>>");
                continue;
            }
            _ => {}
        }
        out.push(ch);
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tripletrail::oxigraph::io::{RdfFormat, RdfParser};
    use tripletrail::oxigraph::model::Dataset;

    fn dataset(format: RdfFormat, read: impl Read) -> Dataset {
        RdfParser::from_format(format)
            .for_reader(read)
            .collect::<std::result::Result<Dataset, _>>()
            .unwrap()
    }

    #[test]
    fn reads_the_statements_of_its_source() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        for (name, source, format) in [
            ("dataset", "dataset.nq", RdfFormat::NQuads),
            ("social", "social.nt", RdfFormat::NTriples),
            ("causal", "causal.nt", RdfFormat::NTriples),
        ] {
            let rete = Rete::open(&dir.join(format!("{name}.rete"))).unwrap();
            assert_eq!(rete.version(), 0x08);
            // A cache of one chunk at most, so that chunks are read again.
            let read = dataset(RdfFormat::NQuads, rete.into_nquads(1));
            let expected = dataset(format, File::open(dir.join(source)).unwrap());
            assert!(!expected.is_empty());
            assert_eq!(read, expected, "{name}");
        }
    }

    #[test]
    fn reads_one_named_graph() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        let rete = Rete::open(&dir.join("dataset.rete")).unwrap();
        let read = dataset(
            RdfFormat::NQuads,
            rete.into_nquads(1 << 20).only_graph("http://ex/social"),
        );
        let expected = dataset(
            RdfFormat::NQuads,
            File::open(dir.join("dataset.nq")).unwrap(),
        );
        let social: Vec<_> = expected
            .iter()
            .filter(|q| q.graph_name.to_string() == "<http://ex/social>")
            .collect();
        assert_eq!(read.len(), 2);
        assert!(social.iter().all(|q| read.contains(*q)));
    }

    #[test]
    fn a_graph_the_file_lacks_is_an_error() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        let mut text = String::new();
        let e = Rete::open(&dir.join("dataset.rete"))
            .unwrap()
            .into_nquads(1 << 20)
            .only_graph("http://ex/nothing")
            .read_to_string(&mut text)
            .unwrap_err();
        assert!(
            e.to_string().contains("no named graph <http://ex/nothing>"),
            "{e}"
        );
    }

    #[test]
    fn an_upload_s_text_is_bounded() {
        // dataset.rete (20 KB) decodes to a few hundred bytes of N-Quads: a limit below
        // that stops it, one at its length does not.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        let bytes = std::fs::read(dir.join("dataset.rete")).unwrap();
        let text = nquads_of(&bytes, usize::MAX).unwrap();
        assert!(text.len() > 100);
        assert!(matches!(nquads_of(&bytes, 100), Err(Upload::TooLarge(100))));
        assert_eq!(nquads_of(&bytes, text.len()).unwrap(), text);
    }

    #[test]
    fn refuses_other_formats() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        let mut bytes = std::fs::read(dir.join("social.rete")).unwrap();
        bytes[4] = 0x06;
        let tmp = tripletrail_testdir::tempdir("rete");
        let path = tmp.join("old.rete");
        std::fs::write(&path, &bytes).unwrap();
        let e = Rete::open(&path).err().unwrap();
        assert!(e.contains("unsupported .rete format 0x06"), "{e}");
        assert!(e.contains("rete export"), "{e}");
        assert!(Rete::open(&dir.join("social.nt")).is_err());
    }

    /// Reads `bytes` to the end: an error is fine, a panic is not.
    fn try_read(bytes: Vec<u8>) {
        if let Ok(rete) = Rete::from_reader(std::io::Cursor::new(bytes)) {
            let mut out = Vec::new();
            let _ = rete.into_nquads(1 << 20).read_to_end(&mut out);
        }
    }

    #[test]
    fn malformed_files_fail_without_a_panic() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rete-fixtures");
        for name in ["dataset.rete", "social.rete"] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            for len in 0..bytes.len() {
                // Cut short, with the header's file length as it was and as it now is.
                let mut cut = bytes[..len].to_vec();
                try_read(cut.clone());
                if len >= HEADER_LEN {
                    cut[24..32].copy_from_slice(&(len as u64).to_le_bytes());
                    try_read(cut);
                }
            }
            // Every byte of the header, the root and the leaves, and some of the rest, changed.
            for at in (0..bytes.len()).filter(|&i| i < 8192 || i % 61 == 0) {
                for flip in [0x01, 0xff] {
                    let mut changed = bytes.clone();
                    changed[at] ^= flip;
                    try_read(changed);
                }
            }
        }
    }

    #[test]
    fn a_chunk_cannot_decode_to_gigabytes() {
        // One term of 1 MiB, then entries that each repeat all of it and add a byte: 5 bytes
        // each, 1 MiB each decoded.
        let mut body = vec![0x00, 0x80, 0x80, 0x40];
        body.extend(std::iter::repeat_n(b'a', 1 << 20));
        for _ in 0..200_000 {
            body.extend_from_slice(&[0x80, 0x80, 0x40, 0x01, b'b']);
            body.extend_from_slice(&[0x80, 0x80, 0x40, 0x01, b'c']);
        }
        let e = decode_chunk(&body).err().unwrap();
        assert!(e.contains("too many bytes"), "{e}");
        let (terms, _) = decode_chunk(&[0x00, 0x02, b'a', b'b', 0x01, 0x01, b'c']).unwrap();
        assert_eq!(terms, [Box::from("ab"), Box::from("ac")]);
    }

    #[test]
    fn quoted_triples_become_triple_terms() {
        assert_eq!(triple_terms("<http://ex/a>"), "<http://ex/a>");
        assert_eq!(
            triple_terms("<< <http://ex/a> <http://ex/p> \"x >> y\\\" <<\"@en >>"),
            "<<( <http://ex/a> <http://ex/p> \"x >> y\\\" <<\"@en )>>"
        );
        assert_eq!(
            triple_terms(
                "<< << _:b <http://ex/p> <http://ex/o> >> <http://ex/q> \"1\"^^<http://www.w3.org/2001/XMLSchema#integer> >>"
            ),
            "<<( <<( _:b <http://ex/p> <http://ex/o> )>> <http://ex/q> \"1\"^^<http://www.w3.org/2001/XMLSchema#integer> )>>"
        );
    }
}
