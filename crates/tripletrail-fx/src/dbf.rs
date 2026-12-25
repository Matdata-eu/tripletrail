//! The attribute table of a Shapefile (`.dbf`), read record by record. The `dbase` crate that
//! comes with `shapefile` reads numbers as doubles and replaces text it can't decode, so the
//! table is read here: whole numbers keep all their digits, and text is decoded with the
//! file's own encoding or reported.

use crate::FxError;
use encoding_rs::Encoding;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The files next to a `.shp` that are read with it.
pub(crate) const SIBLINGS: [&str; 8] = ["shx", "SHX", "dbf", "DBF", "cpg", "CPG", "prj", "PRJ"];

pub(crate) trait Input: Read + Seek {}
impl<T: Read + Seek> Input for T {}

/// A `.shp` file with the files next to it.
pub(crate) enum Files<'a> {
    Disk(&'a Path),
    /// Read from an archive.
    Memory {
        name: &'a str,
        shp: &'a [u8],
        /// The files of the same name with one of the extensions [`SIBLINGS`].
        beside: &'a [(String, Vec<u8>)],
    },
}

/// One of the files, by its name (for errors).
pub(crate) type Opened<'a> = (String, BufReader<Box<dyn Input + 'a>>);

fn on_disk<'a>(path: &Path) -> Result<Opened<'a>, FxError> {
    let name = path.display().to_string();
    match File::open(path) {
        Ok(f) => Ok((name, BufReader::new(Box::new(f)))),
        Err(source) => Err(FxError::Read { path: name, source }),
    }
}

impl<'a> Files<'a> {
    pub(crate) fn shp(&self) -> Result<Opened<'a>, FxError> {
        match *self {
            Self::Disk(path) => on_disk(path),
            Self::Memory { name, shp, .. } => Ok((
                name.to_owned(),
                BufReader::new(Box::new(std::io::Cursor::new(shp))),
            )),
        }
    }

    /// The file with this extension, in lower or upper case, if there is one.
    pub(crate) fn sibling(&self, ext: &str) -> Result<Option<Opened<'a>>, FxError> {
        match *self {
            Self::Disk(path) => [ext.to_owned(), ext.to_ascii_uppercase()]
                .iter()
                .map(|e| path.with_extension(e))
                .find(|p| p.is_file())
                .map(|p| on_disk(&p))
                .transpose(),
            Self::Memory { beside, .. } => Ok(beside
                .iter()
                .find(|(name, _)| has_extension(name, ext))
                .map(|(name, bytes)| {
                    let bytes: Box<dyn Input + 'a> = Box::new(std::io::Cursor::new(&bytes[..]));
                    (name.clone(), BufReader::new(bytes))
                })),
        }
    }

    fn dbf(&self) -> Result<Opened<'a>, FxError> {
        match (self.sibling("dbf")?, self) {
            (Some(file), _) => Ok(file),
            (None, Self::Disk(path)) => on_disk(&path.with_extension("dbf")),
            (None, Self::Memory { name, .. }) => Err(FxError::Option(format!(
                "the archive holds {name} without its .dbf file, which has the attributes"
            ))),
        }
    }
}

pub(crate) fn has_extension(name: &str, ext: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
}

// --- Encodings ---------------------------------------------------------------------------

/// The upper halves of the DOS code pages that `encoding_rs` doesn't have.
const CP437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
const CP850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";
const CP852: &str = "ÇüéâäůćçłëŐőîŹÄĆÉĹĺôöĽľŚśÖÜŤťŁ×čáíóúĄąŽžĘę¬źČş«»░▒▓│┤ÁÂĚŞ╣║╗╝Żż┐└┴┬├─┼Ăă╚╔╩╦╠═╬¤đĐĎËďŇÍÎě┘┌█▄ŢŮ▀ÓßÔŃńňŠšŔÚŕŰýÝţ´\u{ad}˝˛ˇ˘§÷¸°¨˙űŘř■\u{a0}";

#[derive(Clone, Copy)]
enum Decoder {
    /// `named` when the file or the query says so, rather than nothing saying anything.
    Utf8 {
        named: bool,
    },
    Rs(&'static Encoding),
    /// The characters of the bytes from 0x80.
    Table(&'static str),
    /// An encoding that isn't known here: only ASCII text can be read.
    Unknown,
}

impl Decoder {
    /// The encoding of this name, as the `charset` option and `.cpg` files write it:
    /// `UTF-8`, `ISO-8859-1`, `88591`, `1252`, `ANSI 1252`, `CP850`, `OEM 850`, ...
    fn from_name(name: &str) -> Option<Self> {
        let rs = |label: &str| Encoding::for_label(label.as_bytes());
        let encoding = rs(name).or_else(|| {
            let digits: String = name.chars().filter(char::is_ascii_digit).collect();
            match digits.as_str() {
                "65001" => rs("utf-8"),
                "874" => rs("windows-874"),
                "932" => rs("shift_jis"),
                "936" => rs("gbk"),
                "949" => rs("euc-kr"),
                "950" => rs("big5"),
                n => match n.strip_prefix("8859") {
                    Some(part) => rs(&format!("iso-8859-{part}")),
                    None => rs(&format!("windows-{n}")).or_else(|| rs(n)),
                },
            }
        });
        if let Some(e) = encoding {
            return if e == encoding_rs::UTF_8 {
                Some(Self::Utf8 { named: true })
            } else {
                // UTF-16 and its like can't be in a table of bytes padded with spaces.
                (e.is_ascii_compatible() && e != encoding_rs::REPLACEMENT).then_some(Self::Rs(e))
            };
        }
        match name
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .trim()
        {
            "437" => Some(Self::Table(CP437)),
            "850" => Some(Self::Table(CP850)),
            "852" => Some(Self::Table(CP852)),
            _ => None,
        }
    }

    /// The code page of the language byte in the table's header. `None` when it says nothing.
    fn code_page(language: u8) -> Option<&'static str> {
        Some(match language {
            0x01 | 0x09 | 0x0B | 0x0D | 0x0F | 0x11 | 0x15 | 0x18 | 0x19 | 0x1B => "437",
            0x02 | 0x0A | 0x0E | 0x10 | 0x12 | 0x14 | 0x16 | 0x1A | 0x1D | 0x25 | 0x37 => "850",
            // 0x57 is "the ANSI code page", which ArcGIS and GDAL write for Latin text.
            0x03 | 0x57 | 0x58 | 0x59 => "1252",
            0x1F | 0x22 | 0x23 | 0x40 | 0x64 => "852",
            0x26 | 0x65 => "866",
            0x08 | 0x17 | 0x66 => "865",
            0x67 => "861",
            0x6A => "737",
            0x6B => "857",
            0x13 | 0x7B => "932",
            0x4D | 0x7A => "936",
            0x4E | 0x79 => "949",
            0x4F | 0x78 => "950",
            0x50 | 0x7C => "874",
            0x7D => "1255",
            0x7E => "1256",
            0xC8 => "1250",
            0xC9 => "1251",
            0xCA => "1254",
            0xCB => "1253",
            0xCC => "1257",
            _ => return None,
        })
    }
}

/// How the table's text is decoded, and what says so (for errors).
struct Charset {
    decoder: Decoder,
    source: String,
}

impl Charset {
    /// The `charset` option, else the `.cpg` file, else the language byte, else UTF-8.
    fn of(files: &Files<'_>, option: Option<&str>, language: u8) -> Result<Self, FxError> {
        if let Some(name) = option {
            let decoder = Decoder::from_name(name.trim())
                .ok_or_else(|| FxError::Option(format!("charset {name}: not a known encoding")))?;
            return Ok(Self {
                decoder,
                source: format!("{name}, as the charset option says"),
            });
        }
        if let Some((path, cpg)) = files.sibling("cpg")? {
            let mut bytes = Vec::new();
            cpg.take(1024)
                .read_to_end(&mut bytes)
                .map_err(|source| FxError::Read { path, source })?;
            let text = String::from_utf8_lossy(&bytes);
            let name = text.trim_start_matches('\u{feff}').trim();
            if !name.is_empty() {
                return Ok(Self {
                    decoder: Decoder::from_name(name).unwrap_or(Decoder::Unknown),
                    source: format!("{name:?}, as its .cpg file says"),
                });
            }
        }
        if let Some(page) = Decoder::code_page(language) {
            return Ok(Self {
                decoder: Decoder::from_name(page).unwrap_or(Decoder::Unknown),
                source: format!("code page {page}, as its .dbf file says"),
            });
        }
        Ok(Self {
            decoder: Decoder::Utf8 { named: false },
            source: "UTF-8, as no .cpg file says otherwise".to_owned(),
        })
    }

    /// The text of `bytes`, or `None` when they aren't text in this encoding. `full` when they
    /// fill their field: a program that cut the text there may have cut a character in two,
    /// and what is left of it is dropped.
    fn decode(&self, bytes: &[u8], full: bool) -> Option<String> {
        if bytes.is_ascii() {
            return std::str::from_utf8(bytes).ok().map(str::to_owned);
        }
        match self.decoder {
            Decoder::Utf8 { named } => match std::str::from_utf8(bytes) {
                Ok(s) => Some(s.to_owned()),
                Err(e) if named && full && e.error_len().is_none() => {
                    std::str::from_utf8(&bytes[..e.valid_up_to()])
                        .ok()
                        .map(str::to_owned)
                }
                Err(_) => None,
            },
            Decoder::Rs(e) => {
                let decode = |b| {
                    e.decode_without_bom_handling_and_without_replacement(b)
                        .map(|s| s.into_owned())
                };
                decode(bytes).or_else(|| {
                    (full && !e.is_single_byte())
                        .then(|| decode(&bytes[..bytes.len() - 1]))
                        .flatten()
                })
            }
            Decoder::Table(table) => {
                let upper: Vec<char> = table.chars().collect();
                bytes
                    .iter()
                    .map(|&b| match b.checked_sub(0x80) {
                        None => Some(char::from(b)),
                        Some(i) => upper.get(usize::from(i)).copied(),
                    })
                    .collect()
            }
            Decoder::Unknown => None,
        }
    }
}

// --- The table ---------------------------------------------------------------------------

/// A value of a record. Empty ones are left out.
#[derive(Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    /// A whole number of a numeric field without decimals, in its canonical form.
    Whole(String),
    Double(f64),
    Int(i32),
    Logical(bool),
    Date(String),
    DateTime(String),
}

struct Field {
    name: String,
    kind: u8,
    length: usize,
    decimals: u8,
}

pub(crate) struct Table<'a> {
    source: BufReader<Box<dyn Input + 'a>>,
    path: String,
    charset: Charset,
    fields: Vec<Field>,
    records: u32,
    /// The records read so far.
    read: u32,
    buffer: Vec<u8>,
}

impl<'a> Table<'a> {
    /// The table next to the `.shp` file.
    pub(crate) fn open(files: &Files<'a>, charset: Option<&str>) -> Result<Self, FxError> {
        let (name, mut source) = files.dbf()?;
        let io = |source| FxError::Read {
            path: name.clone(),
            source,
        };
        let mut header = [0; 32];
        source.read_exact(&mut header).map_err(io)?;
        let records = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        let first = u16::from_le_bytes([header[8], header[9]]);
        let charset = Charset::of(files, charset, header[29])?;
        let mut fields = Vec::new();
        for _ in 0..(first.saturating_sub(33) / 32) {
            let mut field = [0; 32];
            source.read_exact(&mut field).map_err(io)?;
            // The end of the fields; Visual FoxPro has more in the header after it.
            if field[0] == 0x0D {
                break;
            }
            let raw = field[..11].split(|&b| b == 0).next().unwrap_or_default();
            let Some(field_name) = charset.decode(raw, raw.len() >= 10) else {
                return Err(FxError::Parse(format!(
                    "{name}: the name of field {} is not text in {}; set the charset option",
                    fields.len() + 1,
                    charset.source
                )));
            };
            fields.push(Field {
                name: field_name,
                kind: field[11],
                length: usize::from(field[16]),
                decimals: field[17],
            });
        }
        source.seek(SeekFrom::Start(first.into())).map_err(io)?;
        // One byte says whether the record is deleted.
        let size = 1 + fields.iter().map(|f| f.length).sum::<usize>();
        Ok(Self {
            source,
            path: name,
            charset,
            fields,
            records,
            read: 0,
            buffer: vec![0; size],
        })
    }

    /// The values of the next record by their fields' names, in the fields' order. `None` in
    /// place of them for a deleted record, and `None` after the last one.
    #[expect(clippy::type_complexity)]
    pub(crate) fn next(&mut self) -> Result<Option<Option<Vec<(&str, Value)>>>, FxError> {
        if self.read >= self.records {
            return Ok(None);
        }
        self.read += 1;
        self.source
            .read_exact(&mut self.buffer)
            .map_err(|e| FxError::Parse(format!("{}: record {}: {e}", self.path, self.read)))?;
        if self.buffer[0] == b'*' {
            return Ok(Some(None));
        }
        let mut values = Vec::with_capacity(self.fields.len());
        let mut at = 1;
        for field in &self.fields {
            let bytes = &self.buffer[at..at + field.length];
            at += field.length;
            let value = field.value(bytes, &self.charset).map_err(|e| {
                FxError::Parse(format!(
                    "{}: record {}, field {}: {e}",
                    self.path, self.read, field.name
                ))
            })?;
            if let Some(value) = value {
                values.push((field.name.as_str(), value));
            }
        }
        Ok(Some(Some(values)))
    }
}

impl Field {
    fn value(&self, bytes: &[u8], charset: &Charset) -> Result<Option<Value>, String> {
        // Text ends at a zero byte, if it has one.
        let text = bytes.split(|&b| b == 0).next().unwrap_or_default();
        Ok(match self.kind {
            b'C' => {
                let end = text.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
                let text = &text[..end];
                if text.is_empty() {
                    return Ok(None);
                }
                let decoded = charset
                    .decode(text, text.len() == self.length)
                    .ok_or_else(|| {
                        format!(
                            "not text in {}; name the encoding with the charset option \
                             (charset=ISO-8859-1)",
                            charset.source
                        )
                    })?;
                Some(Value::Text(decoded))
            }
            b'N' | b'F' => {
                let text = text.trim_ascii();
                // Stars fill a field its number was too long for.
                if text.iter().all(|&b| b == b'*') {
                    return Ok(None);
                }
                let text = std::str::from_utf8(text).map_err(|_| "not a number".to_owned())?;
                if self.kind == b'N'
                    && self.decimals == 0
                    && let Some(whole) = whole(text)
                {
                    return Ok(Some(Value::Whole(whole)));
                }
                let number = text
                    .parse()
                    .map_err(|_| format!("{text:?} is not a number"))?;
                Some(Value::Double(number))
            }
            b'L' => match bytes.first() {
                Some(b'1' | b'T' | b't' | b'Y' | b'y') => Some(Value::Logical(true)),
                Some(b'0' | b'F' | b'f' | b'N' | b'n') => Some(Value::Logical(false)),
                _ => None,
            },
            b'D' => {
                let text = text.trim_ascii();
                if text.len() < 8 || text.iter().all(|&b| b == b'0') {
                    return Ok(None);
                }
                if !text[..8].iter().all(u8::is_ascii_digit) {
                    return Err("not a date".to_owned());
                }
                let d = String::from_utf8_lossy(&text[..8]);
                Some(Value::Date(format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])))
            }
            b'I' => Some(Value::Int(i32::from_le_bytes(first(bytes)?))),
            b'B' | b'Y' => Some(Value::Double(f64::from_le_bytes(first(bytes)?))),
            b'T' => {
                let days = i32::from_le_bytes(first(bytes)?);
                let millis = i32::from_le_bytes(first(&bytes[4..])?);
                (days != 0).then(|| Value::DateTime(date_time(days, millis)))
            }
            b'M' if bytes.iter().all(|&b| b == b' ' || b == 0) => None,
            b'M' => return Err("memo fields are not read".to_owned()),
            kind => {
                return Err(format!(
                    "fields of type {:?} are not read",
                    char::from(kind)
                ));
            }
        })
    }
}

fn first<const N: usize>(bytes: &[u8]) -> Result<[u8; N], String> {
    bytes
        .first_chunk()
        .copied()
        .ok_or_else(|| "the field is too short for its type".to_owned())
}

/// `text` as an `xsd:integer` in its canonical form, if it is one: with all its digits, which
/// a double or a 64-bit integer may not hold.
fn whole(text: &str) -> Option<String> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", text.strip_prefix('+').unwrap_or(text)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(match digits.trim_start_matches('0') {
        "" => "0".to_owned(),
        digits => format!("{sign}{digits}"),
    })
}

/// A Julian day number and the milliseconds since midnight as an `xsd:dateTime`.
fn date_time(days: i32, millis: i32) -> String {
    // Days since 0000-03-01, in eras of 400 years.
    let days = i64::from(days) - 1_721_120;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + next;
    let seconds = millis / 1000;
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::{CP437, CP850, CP852, Charset, Decoder, date_time, whole};

    #[test]
    fn whole_numbers_keep_their_digits() {
        assert_eq!(
            whole("123456789012345678").as_deref(),
            Some("123456789012345678")
        );
        assert_eq!(whole("-007").as_deref(), Some("-7"));
        assert_eq!(whole("+0").as_deref(), Some("0"));
        assert_eq!(whole("-0").as_deref(), Some("0"));
        assert_eq!(whole("1.0"), None);
        assert_eq!(whole("-"), None);
    }

    #[test]
    fn julian_days() {
        assert_eq!(date_time(2_440_588, 0), "1970-01-01T00:00:00");
        assert_eq!(date_time(2_451_604, 45_296_789), "2000-02-29T12:34:56");
        assert_eq!(date_time(2_461_042, 0), "2026-01-01T00:00:00");
    }

    #[test]
    fn encodings_by_name() {
        for table in [CP437, CP850, CP852] {
            assert_eq!(table.chars().count(), 128);
        }
        let decode = |name: &str, bytes: &[u8]| {
            let charset = Charset {
                decoder: Decoder::from_name(name)?,
                source: String::new(),
            };
            charset.decode(bytes, false)
        };
        for name in [
            "ISO-8859-1",
            "88591",
            "8859-1",
            "latin1",
            "1252",
            "ANSI 1252",
            "cp1252",
        ] {
            assert_eq!(
                decode(name, b"Li\xE8ge").as_deref(),
                Some("Liège"),
                "{name}"
            );
        }
        for name in ["UTF-8", "utf8", "65001"] {
            assert_eq!(
                decode(name, b"Li\xC3\xA8ge").as_deref(),
                Some("Liège"),
                "{name}"
            );
            assert_eq!(decode(name, b"Li\xE8ge"), None, "{name}");
        }
        for name in ["437", "CP850", "OEM 850", "IBM852"] {
            assert_eq!(decode(name, b"\x82t\x82").as_deref(), Some("été"), "{name}");
        }
        assert_eq!(
            decode("1251", b"\xCC\xEE\xF1\xEA\xE2\xE0").as_deref(),
            Some("Москва")
        );
        assert_eq!(decode("ISO-8859-2", b"\xA3").as_deref(), Some("Ł"));
        assert_eq!(decode("866", b"\x80").as_deref(), Some("А"));
        assert_eq!(decode("UTF-16", b"a"), None);
        assert_eq!(decode("klingon", b"a"), None);
    }
}
