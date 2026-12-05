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

type Result<T> = std::result::Result<T, String>;

fn bad(what: &str) -> String {
    format!("malformed .rete file: {what}")
}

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
pub struct Rete {
    file: File,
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
    match codec {
        0 => Ok(bytes.to_vec()),
        1 => zstd::bulk::decompress(bytes, usize::try_from(cap).unwrap_or(usize::MAX))
            .map_err(|e| bad(&format!("zstd: {e}"))),
        c => Err(format!("unsupported .rete codec {c}")),
    }
}

impl Rete {
    /// Open a `.rete` file and read its directories.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file_len = file.metadata().map_err(|e| e.to_string())?.len();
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
        let front_base = HEADER_LEN as u64 + root_len + card_len;
        if front_base > data_offset || data_offset > file_len {
            return Err(bad("region bounds"));
        }
        let (dict_codec, block_codec, internal) = (h[73], h[74], h[75]);

        let mut rete = Rete {
            file,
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
                let mut at = dict + data_off + c.uv()?;
                c.lp()?;
                let leaf = rete.leaf(internal, dleaves + off, len, dleaves_max)?;
                let mut l = Cur::new(&leaf);
                let mut run = 0u64;
                for i in 0..n {
                    let d = l.uv()?;
                    run = if i == 0 { d } else { run + d };
                    l.lp()?;
                    let len = l.uv()?;
                    if len == 0 {
                        return Err("this .rete file has derived IRIs, which TripleTrail does not read; \
                                    convert it with `rete export <file> --format nq` and load the N-Quads"
                            .into());
                    }
                    rete.sections[si].push(Chunk {
                        first_id: run * restart + 1,
                        at: Span { off: at, len },
                    });
                    at += len;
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
                let mut at = index + data_off + c.uv()?;
                if si != 0 {
                    continue;
                }
                let leaf = rete.leaf(internal, ileaves + off, len, ileaves_max)?;
                let mut l = Cur::new(&leaf);
                for _ in 0..n {
                    let (_d, _span, len) = (l.uv()?, l.uv()?, l.uv()?);
                    rete.spo.push(Span { off: at, len });
                    at += len;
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
                    let mut at = quad + c.uv()?;
                    if si != ORDER_SPOG {
                        continue;
                    }
                    spog = true;
                    let leaf = rete.leaf(internal, qleaves + off, len, qleaves_max)?;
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
                        at += len;
                    }
                }
            }
            if !spog {
                return Err(bad("named graphs without an SPOG order"));
            }
        }
        Ok(rete)
    }

    fn read(&mut self, at: Span) -> Result<Vec<u8>> {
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

    /// The file as N-Quads text, with a dictionary cache of at most `cache_bytes`.
    pub fn into_nquads(self, cache_bytes: usize) -> NQuads {
        NQuads {
            rete: self,
            cache: HashMap::new(),
            order: VecDeque::new(),
            cached: 0,
            cache_bytes,
            next_tile: 0,
            next_quad_tile: 0,
            out: Vec::new(),
            pos: 0,
        }
    }
}

/// The terms of one decoded dictionary chunk.
type Terms = Rc<Vec<Box<str>>>;

/// A [`Read`] of a `.rete` file's statements as N-Quads, one tile at a time.
pub struct NQuads {
    rete: Rete,
    cache: HashMap<(usize, usize), Terms>,
    order: VecDeque<((usize, usize), usize)>,
    cached: usize,
    cache_bytes: usize,
    next_tile: usize,
    next_quad_tile: usize,
    out: Vec<u8>,
    pos: usize,
}

impl NQuads {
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
        let mut terms = Vec::new();
        let mut c = Cur::new(&body);
        let mut prev: Vec<u8> = Vec::new();
        let mut size = 0;
        while !c.done() {
            let shared = usize::try_from(c.uv()?).map_err(|_| bad("prefix"))?;
            let suffix = c.lp()?;
            if shared > prev.len() {
                return Err(bad("front coding"));
            }
            prev.truncate(shared);
            prev.extend_from_slice(suffix);
            let t = std::str::from_utf8(&prev).map_err(|_| bad("term is not UTF-8"))?;
            size += t.len() + 24;
            terms.push(Box::from(t));
        }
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
        let (si, local) = match si {
            // A subject or graph: shared, then subject-only; an object: shared, then object-only.
            1 | 2 if id <= self.rete.shared => (0, id),
            1 | 2 => (si, id - self.rete.shared),
            _ => (si, id),
        };
        let (terms, first) = self.term(si, local)?;
        let t = terms
            .get(usize::try_from(local - first).unwrap_or(usize::MAX))
            .ok_or_else(|| bad("term id past its chunk"))?;
        self.out.extend_from_slice(triple_terms(t).as_bytes());
        self.out.push(b' ');
        Ok(())
    }

    /// Decode the next tile into `out`; false at the end.
    fn fill(&mut self) -> Result<bool> {
        self.out.clear();
        self.pos = 0;
        if let Some(&at) = self.rete.spo.get(self.next_tile) {
            self.next_tile += 1;
            let stored = self.rete.read(at)?;
            let tile = decompress(self.rete.block_codec, &stored, self.rete.max_tile)?;
            let mut c = Cur::new(&tile);
            for _ in 0..7 {
                c.uv()?; // the zone map
            }
            let mut a = 0u64;
            for _ in 0..c.count()? {
                a += c.uv()?;
                let mut b = 0u64;
                for _ in 0..c.count()? {
                    b += c.uv()?;
                    let mut o = 0u64;
                    for _ in 0..c.count()? {
                        o += c.uv()?;
                        self.write_term(1, a)?;
                        self.write_term(3, b)?;
                        self.write_term(2, o)?;
                        self.out.extend_from_slice(b".\n");
                    }
                }
            }
            return Ok(true);
        }
        if let Some(&(at, raw)) = self.rete.spog.get(self.next_quad_tile) {
            self.next_quad_tile += 1;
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
                a += c.uv()?;
                let mut b = 0u64;
                for _ in 0..c.u32v()? {
                    b += c.uv()?;
                    let mut o = 0u64;
                    for _ in 0..c.u32v()? {
                        o += c.uv()?;
                        prev += unzigzag(c.uv()?);
                        let g = u64::try_from(a as i64 + prev).map_err(|_| bad("graph id"))?;
                        self.write_term(1, a)?;
                        self.write_term(3, b)?;
                        self.write_term(2, o)?;
                        self.write_term(1, g)?;
                        self.out.extend_from_slice(b".\n");
                    }
                }
            }
            return Ok(true);
        }
        Ok(false)
    }
}

impl Read for NQuads {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.out.len() {
            if !self.fill().map_err(std::io::Error::other)? {
                return Ok(0);
            }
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
