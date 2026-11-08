//! Text of Office documents attached in the chat: Word, Excel and PowerPoint
//! (`.docx`, `.xlsx`, `.pptx`) and OpenDocument (`.odt`, `.ods`, `.odp`).
//!
//! These are zip files of XML parts. Only the parts that hold text are read,
//! each through a size cap, so a small file that inflates to gigabytes (a
//! "zip bomb") is refused instead of filling the memory. The text that
//! comes out is capped too, while it is built: a shared string or a
//! repeated cell copied into many cells cannot grow past the budget.
//! Nothing in the file is executed: macros, embedded objects and external
//! links are ignored.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::Path;

/// Most uncompressed bytes read from one part of the file.
pub const MAX_ENTRY_BYTES: u64 = 20 * 1024 * 1024;
/// Most uncompressed bytes read from the whole file.
pub const MAX_TOTAL_BYTES: u64 = 60 * 1024 * 1024;
/// Most parts (files inside the zip) a document may have.
pub const MAX_ENTRIES: usize = 10_000;
/// Most slides or sheets read from one document.
const MAX_PARTS: usize = 1_000;
/// Most rows read per sheet and cells per row.
const MAX_ROWS: usize = 10_000;
const MAX_COLS: usize = 200;
/// Most bytes of text produced for the whole document (the caller may ask
/// for less, see `extract`).
pub const MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
/// Most bytes of text kept from one table or spreadsheet cell.
const MAX_CELL_BYTES: usize = 16 * 1024;
/// Most bytes written anywhere while walking a part (cells, repeated
/// cells and nested tables included), so a document that keeps building
/// and throwing away text stops early.
const MAX_WORK_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum OfficeError {
    #[error("o arquivo está danificado ou não é um documento {0} válido")]
    Malformed(&'static str),
    #[error(
        "o arquivo está protegido por senha ou está no formato antigo do Office; abra-o no \
         programa de origem e salve sem senha como .docx, .xlsx ou .pptx"
    )]
    EncryptedOrLegacy,
    #[error("o documento é grande demais depois de descompactado (máximo {0} MB)")]
    TooLarge(u64),
    #[error("o documento tem partes internas demais (máximo {MAX_ENTRIES})")]
    TooManyEntries,
    #[error("não foi possível abrir o arquivo")]
    Io(#[from] std::io::Error),
}

/// The formats this module reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Docx,
    Xlsx,
    Pptx,
    Odt,
    Ods,
    Odp,
}

impl Format {
    pub fn from_ext(ext: &str) -> Option<Self> {
        Some(match ext {
            "docx" | "docm" | "dotx" => Format::Docx,
            "xlsx" | "xlsm" | "xltx" => Format::Xlsx,
            "pptx" | "pptm" | "potx" | "ppsx" => Format::Pptx,
            "odt" | "ott" => Format::Odt,
            "ods" | "ots" => Format::Ods,
            "odp" | "otp" => Format::Odp,
            _ => return None,
        })
    }

    pub fn from_path(p: &Path) -> Option<Self> {
        Self::from_ext(&p.extension()?.to_str()?.to_ascii_lowercase())
    }

    pub fn mime(self) -> &'static str {
        match self {
            Format::Docx => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            Format::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Format::Pptx => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            Format::Odt => "application/vnd.oasis.opendocument.text",
            Format::Ods => "application/vnd.oasis.opendocument.spreadsheet",
            Format::Odp => "application/vnd.oasis.opendocument.presentation",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Format::Docx => "do Word",
            Format::Xlsx => "do Excel",
            Format::Pptx => "do PowerPoint",
            Format::Odt | Format::Ods | Format::Odp => "OpenDocument",
        }
    }
}

/// First bytes of an OLE compound file: old binary Office (.doc, .xls,
/// .ppt) or an encrypted OOXML document.
pub const OLE_MAGIC: [u8; 4] = [0xD0, 0xCF, 0x11, 0xE0];

/// Old binary Office formats (before 2007), which are not read.
pub fn is_legacy_ext(ext: &str) -> bool {
    matches!(ext, "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps" | "pot")
}

/// Message shown when an old binary Office file is attached.
pub fn legacy_message(name: &str) -> String {
    format!(
        "{name} está no formato antigo do Office (.doc, .xls ou .ppt), que o BURO não lê. \
         Abra-o no Word, Excel ou PowerPoint e salve como .docx, .xlsx ou .pptx."
    )
}

/// Text taken from a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
    pub text: String,
    /// True when part of the text was left out to stay within the limits.
    pub truncated: bool,
}

/// Reads the text of the document at `path`, producing at most about
/// `max_chars` characters (never more than `MAX_OUTPUT_BYTES` bytes).
pub fn extract(path: &Path, format: Format, max_chars: usize) -> Result<Extracted, OfficeError> {
    let file = std::fs::File::open(path)?;
    let limits = Limits {
        output_bytes: max_chars
            .saturating_mul(4)
            .saturating_add(1024)
            .min(MAX_OUTPUT_BYTES),
        ..Limits::default()
    };
    extract_from(std::io::BufReader::new(file), format, limits)
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub entry_bytes: u64,
    pub total_bytes: u64,
    pub entries: usize,
    /// Most bytes of text produced.
    pub output_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entry_bytes: MAX_ENTRY_BYTES,
            total_bytes: MAX_TOTAL_BYTES,
            entries: MAX_ENTRIES,
            output_bytes: MAX_OUTPUT_BYTES,
        }
    }
}

/// Reads the text of a document from any seekable reader.
pub fn extract_from<R: Read + Seek>(
    mut reader: R,
    format: Format,
    limits: Limits,
) -> Result<Extracted, OfficeError> {
    // An encrypted OOXML file, or a .doc renamed to .docx, is an OLE
    // compound file, not a zip.
    let mut magic = [0u8; 4];
    let n = reader.read(&mut magic)?;
    reader.seek(std::io::SeekFrom::Start(0))?;
    if n == 4 && magic == OLE_MAGIC {
        return Err(OfficeError::EncryptedOrLegacy);
    }
    let zip = zip::ZipArchive::new(reader).map_err(|_| OfficeError::Malformed(format.label()))?;
    if zip.len() > limits.entries {
        return Err(OfficeError::TooManyEntries);
    }
    let mut a = Archive {
        zip,
        read: 0,
        limits,
        format,
        truncated: false,
    };
    let text = match format {
        Format::Docx => docx(&mut a)?,
        Format::Pptx => pptx(&mut a)?,
        Format::Xlsx => xlsx(&mut a)?,
        Format::Odt | Format::Ods | Format::Odp => odf(&mut a)?,
    };
    Ok(Extracted {
        text: tidy(&text),
        truncated: a.truncated,
    })
}

struct Archive<R: Read + Seek> {
    zip: zip::ZipArchive<R>,
    read: u64,
    limits: Limits,
    format: Format,
    /// Set when text was left out to stay within `limits.output_bytes`.
    truncated: bool,
}

impl<R: Read + Seek> Archive<R> {
    fn malformed(&self) -> OfficeError {
        OfficeError::Malformed(self.format.label())
    }

    /// One part as text, `None` when the document has no such part. Reads
    /// at most the per-part and total caps, whatever the zip header claims.
    fn part(&mut self, name: &str) -> Result<Option<String>, OfficeError> {
        let label = self.format.label();
        let entry = match self.zip.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(OfficeError::Malformed(label)),
        };
        let cap = self
            .limits
            .entry_bytes
            .min(self.limits.total_bytes.saturating_sub(self.read));
        let mut bytes = Vec::new();
        let n = entry
            .take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| OfficeError::Malformed(label))? as u64;
        if n > cap {
            let mb = if cap < self.limits.entry_bytes {
                self.limits.total_bytes
            } else {
                self.limits.entry_bytes
            };
            return Err(OfficeError::TooLarge(mb / (1024 * 1024)));
        }
        self.read += n;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    fn required(&mut self, name: &str) -> Result<String, OfficeError> {
        self.part(name)?.ok_or_else(|| self.malformed())
    }

    fn names(&self) -> Vec<String> {
        self.zip
            .file_names()
            .filter_map(Result::ok)
            .map(std::borrow::Cow::into_owned)
            .collect()
    }
}

/// Collapses runs of blank lines and trailing spaces.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

/// The longest prefix of `s` with at most `max` bytes, cut on a character
/// boundary.
fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Appends as much of `s` as fits in `cap` bytes; false when some was cut.
fn push_capped(dst: &mut String, s: &str, cap: usize) -> bool {
    let room = cap.saturating_sub(dst.len());
    let part = clip(s, room);
    dst.push_str(part);
    part.len() == s.len()
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr(e: &BytesStart<'_>, local_name: &str) -> Option<String> {
    e.attributes().with_checks(false).flatten().find_map(|a| {
        (local(a.key.as_ref()) == local_name)
            .then(|| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

/// Text of a predefined or numeric XML entity reference (`&amp;`, `&#233;`).
fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let num = name.strip_prefix('#')?;
            let code = match num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => num.parse().ok()?,
            };
            char::from_u32(code)?
        }
    })
}

/// Tag names (local, without the namespace prefix) that shape the text of a
/// word-processing or presentation XML part.
struct Dialect {
    para: &'static [&'static str],
    /// `Some`: text counts only inside these elements (OOXML `w:t`/`a:t`).
    /// `None`: all text inside a paragraph counts (ODF).
    text: Option<&'static [&'static str]>,
    tab: &'static [&'static str],
    brk: &'static [&'static str],
    /// ODF `text:s`, a run of `text:c` spaces.
    space: Option<&'static str>,
    table: &'static str,
    row: &'static str,
    cell: &'static [&'static str],
    /// Subtrees without document text (properties, deleted text, notes,
    /// fallback copies of shapes).
    skip: &'static [&'static str],
    collapse_ws: bool,
}

const OOXML: Dialect = Dialect {
    para: &["p"],
    text: Some(&["t"]),
    tab: &["tab"],
    brk: &["br", "cr"],
    space: None,
    table: "tbl",
    row: "tr",
    cell: &["tc"],
    skip: &[
        "pPr",
        "rPr",
        "tblPr",
        "tblGrid",
        "tcPr",
        "trPr",
        "sectPr",
        "Fallback",
        "del",
        "instrText",
    ],
    collapse_ws: false,
};

const ODF: Dialect = Dialect {
    para: &["p", "h"],
    text: None,
    tab: &["tab"],
    brk: &["line-break"],
    space: Some("s"),
    table: "table",
    row: "table-row",
    cell: &["table-cell", "covered-table-cell"],
    skip: &["tracked-changes", "notes", "annotation", "forms"],
    collapse_ws: true,
};

#[derive(Default)]
struct TableCtx {
    row: Vec<String>,
    cell: String,
    in_cell: bool,
    /// Repeats of the current ODF row/cell (`number-*-repeated`).
    cell_repeat: usize,
    /// Rows with text written so far.
    rows: usize,
}

/// Where a piece of text goes.
#[derive(Clone, Copy)]
enum Dst {
    /// The open cell, or the document outside tables.
    Current,
    /// The cell that holds the innermost table, or the document.
    Outside,
    /// The document itself.
    Out,
}

/// Walks one XML part and returns its text: paragraphs on their own lines,
/// table rows as cells joined by " | ". `on_start` sees every element first
/// and may write a header (used for "Slide N:" and sheet names).
struct Walker<'d> {
    d: &'d Dialect,
    out: String,
    tables: Vec<TableCtx>,
    in_para: usize,
    in_text: usize,
    skip: usize,
    /// Most bytes `out` may hold.
    budget: usize,
    /// Bytes written anywhere so far (see `MAX_WORK_BYTES`).
    work: usize,
    /// Some text was left out.
    truncated: bool,
    /// The budget is spent: stop reading.
    stop: bool,
}

impl<'d> Walker<'d> {
    fn new(d: &'d Dialect, budget: usize) -> Self {
        Self {
            d,
            out: String::new(),
            tables: Vec::new(),
            in_para: 0,
            in_text: 0,
            skip: 0,
            budget,
            work: 0,
            truncated: false,
            stop: false,
        }
    }

    fn target(&self) -> &str {
        match self.tables.last() {
            Some(t) if t.in_cell => &t.cell,
            _ => &self.out,
        }
    }

    /// Counts `n` more bytes of work; false (and stops) past the limit.
    fn spend(&mut self, n: usize) -> bool {
        self.work = self.work.saturating_add(n);
        if self.work > MAX_WORK_BYTES {
            self.truncated = true;
            self.stop = true;
        }
        !self.stop
    }

    /// Writes `s` to `dst`, within the cell cap or the document budget.
    fn write_to(&mut self, dst: Dst, s: &str) {
        if self.stop || s.is_empty() || !self.spend(s.len()) {
            return;
        }
        let n = self.tables.len();
        let cell = match dst {
            Dst::Current if n >= 1 && self.tables[n - 1].in_cell => Some(n - 1),
            Dst::Outside if n >= 2 && self.tables[n - 2].in_cell => Some(n - 2),
            _ => None,
        };
        match cell {
            Some(i) => {
                if !push_capped(&mut self.tables[i].cell, s, MAX_CELL_BYTES) {
                    self.truncated = true;
                }
            }
            None => {
                if !push_capped(&mut self.out, s, self.budget) {
                    self.truncated = true;
                    self.stop = true;
                }
            }
        }
    }

    fn write(&mut self, s: &str) {
        self.write_to(Dst::Current, s);
    }

    /// Writes a header such as "Slide 2:" on its own line in the document.
    fn header(&mut self, h: &str) {
        let text = header_text(&self.out, h);
        self.write_to(Dst::Out, &text);
    }

    fn in_cell(&self) -> bool {
        self.tables.last().is_some_and(|t| t.in_cell)
    }

    fn push_text(&mut self, s: &str) {
        let capture = self.skip == 0
            && match self.d.text {
                Some(_) => self.in_text > 0,
                None => self.in_para > 0,
            };
        if !capture || s.is_empty() {
            return;
        }
        if self.d.collapse_ws {
            let mut prev = self.target().chars().last();
            let mut buf = String::with_capacity(s.len());
            for c in s.chars() {
                if c.is_whitespace() {
                    if prev.is_some_and(|p| !matches!(p, ' ' | '\n' | '\t')) {
                        buf.push(' ');
                        prev = Some(' ');
                    }
                } else {
                    buf.push(c);
                    prev = Some(c);
                }
            }
            self.write(&buf);
        } else {
            self.write(s);
        }
    }

    fn start(&mut self, e: &BytesStart<'_>, empty: bool) {
        let name = e.name();
        let name = local(name.as_ref());
        if self.skip > 0 || self.d.skip.contains(&name) {
            if !empty {
                self.skip += 1;
            }
            return;
        }
        if self.d.tab.contains(&name) && (self.in_para > 0 || self.in_text > 0) {
            self.write("\t");
        } else if self.d.brk.contains(&name) && (self.in_para > 0 || self.in_text > 0) {
            let sep = if self.in_cell() { " " } else { "\n" };
            self.write(sep);
        } else if self.d.space == Some(name) && self.in_para > 0 {
            let n = attr(e, "c")
                .and_then(|c| c.parse::<usize>().ok())
                .unwrap_or(1)
                .min(100);
            self.write(&" ".repeat(n));
        } else if self.d.para.contains(&name) {
            if !empty {
                self.in_para += 1;
            } else {
                self.end_para();
            }
        } else if self.d.text.is_some_and(|t| t.contains(&name)) {
            if !empty {
                self.in_text += 1;
            }
        } else if name == self.d.table {
            if !empty {
                self.tables.push(TableCtx::default());
            }
        } else if name == self.d.row {
            if let Some(t) = self.tables.last_mut() {
                t.row.clear();
            }
        } else if self.d.cell.contains(&name) {
            let repeat = attr(e, "number-columns-repeated")
                .and_then(|r| r.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, MAX_COLS);
            if let Some(t) = self.tables.last_mut() {
                t.cell.clear();
                t.cell_repeat = repeat;
                t.in_cell = !empty;
                if empty {
                    let n = repeat.min(MAX_COLS.saturating_sub(t.row.len()));
                    t.row.extend(std::iter::repeat_n(String::new(), n));
                }
            }
        }
    }

    fn end_para(&mut self) {
        let in_cell = self.in_cell();
        let target = self.target();
        if !target.is_empty() && !target.ends_with(['\n', ' ']) {
            self.write(if in_cell { " " } else { "\n" });
        } else if !in_cell && !target.ends_with('\n') {
            self.write("\n");
        }
    }

    fn end(&mut self, name: &str) {
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if self.d.para.contains(&name) {
            self.in_para = self.in_para.saturating_sub(1);
            self.end_para();
        } else if self.d.text.is_some_and(|t| t.contains(&name)) {
            self.in_text = self.in_text.saturating_sub(1);
        } else if self.d.cell.contains(&name) {
            let Some(t) = self.tables.last_mut() else {
                return;
            };
            let cell = t.cell.trim().to_string();
            let n = t
                .cell_repeat
                .max(1)
                .min(MAX_COLS.saturating_sub(t.row.len()));
            let cost = cell.len().saturating_mul(n);
            t.row.extend(std::iter::repeat_n(cell, n));
            t.cell.clear();
            t.in_cell = false;
            self.spend(cost);
        } else if name == self.d.row {
            let Some(t) = self.tables.last_mut() else {
                return;
            };
            while t.row.last().is_some_and(String::is_empty) {
                t.row.pop();
            }
            let line = t.row.join(" | ");
            t.row.clear();
            if line.is_empty() {
                return;
            }
            if t.rows >= MAX_ROWS {
                self.truncated = true;
                return;
            }
            t.rows += 1;
            let n = self.tables.len();
            let outer = (n >= 2 && self.tables[n - 2].in_cell).then(|| &self.tables[n - 2].cell);
            let text = match outer {
                Some(c) if !c.is_empty() && !c.ends_with(' ') => format!("; {line}"),
                Some(_) => line,
                None if !self.out.is_empty() && !self.out.ends_with('\n') => {
                    format!("\n{line}\n")
                }
                None => format!("{line}\n"),
            };
            self.write_to(Dst::Outside, &text);
        } else if name == self.d.table {
            self.tables.pop();
            if self.tables.is_empty() && !self.out.ends_with('\n') {
                self.write_to(Dst::Out, "\n");
            }
        }
    }
}

/// Runs `walker` over `xml`. `hook` sees every start tag before the walker
/// and returns a header to write first (e.g. "Slide 2:").
fn walk(
    xml: &str,
    walker: &mut Walker<'_>,
    mut hook: impl FnMut(&BytesStart<'_>) -> Option<String>,
    malformed: impl Fn() -> OfficeError,
) -> Result<(), OfficeError> {
    let mut reader = Reader::from_str(xml);
    loop {
        if walker.stop {
            return Ok(());
        }
        match reader.read_event().map_err(|_| malformed())? {
            Event::Start(e) => {
                if walker.skip == 0 {
                    if let Some(h) = hook(&e) {
                        walker.header(&h);
                    }
                }
                walker.start(&e, false);
            }
            Event::Empty(e) => {
                if walker.skip == 0 {
                    if let Some(h) = hook(&e) {
                        walker.header(&h);
                    }
                }
                walker.start(&e, true);
            }
            Event::End(e) => {
                let name = e.name();
                walker.end(local(name.as_ref()));
            }
            Event::Text(t) => walker.push_text(&t.xml10_content()),
            Event::CData(t) => walker.push_text(&t.xml10_content()),
            Event::GeneralRef(r) => {
                if let Some(c) = entity(&r) {
                    walker.push_text(c.encode_utf8(&mut [0u8; 4]));
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

/// `h` on its own line after a blank line, given the text so far.
fn header_text(out: &str, h: &str) -> String {
    let mut s = String::new();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            s.push('\n');
        }
        s.push('\n');
    }
    s.push_str(h);
    s.push('\n');
    s
}

/// Appends to the document text within the output budget; false (and the
/// archive marked truncated) when it is spent.
fn append<R: Read + Seek>(a: &mut Archive<R>, out: &mut String, s: &str) -> bool {
    if push_capped(out, s, a.limits.output_bytes) {
        true
    } else {
        a.truncated = true;
        false
    }
}

/// Bytes left in the output budget after `head` (a header that is written
/// whole or not at all); `None`, with the archive marked truncated, when
/// nothing would fit after it.
fn room_after<R: Read + Seek>(a: &mut Archive<R>, out: &str, head: &str) -> Option<usize> {
    let used = out.len().saturating_add(head.len());
    match a.limits.output_bytes.checked_sub(used) {
        Some(room) if room > 0 => Some(room),
        _ => {
            a.truncated = true;
            None
        }
    }
}

fn docx<R: Read + Seek>(a: &mut Archive<R>) -> Result<String, OfficeError> {
    let xml = a.required("word/document.xml")?;
    let mut w = Walker::new(&OOXML, a.limits.output_bytes);
    let label = a.format.label();
    walk(&xml, &mut w, |_| None, || OfficeError::Malformed(label))?;
    a.truncated |= w.truncated;
    Ok(w.out)
}

/// Id → target of a `.rels` part, targets resolved against `base` (the
/// folder of the part that owns the relationships).
fn relationships<R: Read + Seek>(
    a: &mut Archive<R>,
    rels: &str,
    base: &str,
) -> Result<HashMap<String, String>, OfficeError> {
    let mut map = HashMap::new();
    let Some(xml) = a.part(rels)? else {
        return Ok(map);
    };
    let mut reader = Reader::from_str(&xml);
    loop {
        match reader.read_event().map_err(|_| a.malformed())? {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "Relationship" => {
                if attr(&e, "TargetMode").as_deref() == Some("External") {
                    continue;
                }
                if let (Some(id), Some(target)) = (attr(&e, "Id"), attr(&e, "Target")) {
                    map.insert(id, resolve(base, &target));
                }
            }
            Event::Eof => return Ok(map),
            _ => {}
        }
    }
}

/// Resolves a relationship target ("slides/slide1.xml", "../x.xml" or
/// "/ppt/x.xml") against a folder inside the zip.
fn resolve(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// Parts named `<prefix><N>.xml`, by N.
fn numbered(names: &[String], prefix: &str) -> Vec<String> {
    let mut found: Vec<(u32, String)> = names
        .iter()
        .filter_map(|n| {
            let num = n.strip_prefix(prefix)?.strip_suffix(".xml")?;
            Some((num.parse().ok()?, n.clone()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, n)| n).collect()
}

fn pptx<R: Read + Seek>(a: &mut Archive<R>) -> Result<String, OfficeError> {
    // The deck's order is the presentation's slide list, not file names.
    let mut slides = Vec::new();
    if let Some(xml) = a.part("ppt/presentation.xml")? {
        let rels = relationships(a, "ppt/_rels/presentation.xml.rels", "ppt")?;
        let mut reader = Reader::from_str(&xml);
        loop {
            match reader.read_event().map_err(|_| a.malformed())? {
                Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "sldId" => {
                    if let Some(t) = rel_id(&e).and_then(|id| rels.get(&id).cloned()) {
                        slides.push(t);
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
    }
    if slides.is_empty() {
        slides = numbered(&a.names(), "ppt/slides/slide");
    }
    if slides.is_empty() {
        return Err(a.malformed());
    }
    let mut out = String::new();
    let label = a.format.label();
    for (i, name) in slides.iter().take(MAX_PARTS).enumerate() {
        let Some(xml) = a.part(name)? else {
            continue;
        };
        let head = header_text(&out, &format!("Slide {}:", i + 1));
        let Some(room) = room_after(a, &out, &head) else {
            break;
        };
        // One byte for the line end after the slide text.
        let mut w = Walker::new(&OOXML, room - 1);
        walk(&xml, &mut w, |_| None, || OfficeError::Malformed(label))?;
        a.truncated |= w.truncated;
        let text = format!("{head}{}\n", w.out.trim());
        if !append(a, &mut out, &text) {
            break;
        }
    }
    Ok(out)
}

/// The `r:id` attribute (the relationship namespace prefix varies).
fn rel_id(e: &BytesStart<'_>) -> Option<String> {
    e.attributes().with_checks(false).flatten().find_map(|a| {
        let key = a.key.as_ref();
        (key.contains(':') && local(key) == "id")
            .then(|| {
                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

fn odf<R: Read + Seek>(a: &mut Archive<R>) -> Result<String, OfficeError> {
    let xml = a.required("content.xml")?;
    let format = a.format;
    let mut w = Walker::new(&ODF, a.limits.output_bytes);
    let mut slide = 0;
    walk(
        &xml,
        &mut w,
        |e| {
            let name = e.name();
            match (format, local(name.as_ref())) {
                (Format::Odp, "page") => {
                    slide += 1;
                    Some(format!("Slide {slide}:"))
                }
                (Format::Ods, "table") => {
                    Some(format!("Planilha: {}", attr(e, "name").unwrap_or_default()))
                }
                _ => None,
            }
        },
        || OfficeError::Malformed(format.label()),
    )?;
    a.truncated |= w.truncated;
    Ok(w.out)
}

/// Column index (0-based) of a cell reference such as "C7".
fn column(r: &str) -> Option<usize> {
    let letters: String = r.chars().take_while(char::is_ascii_alphabetic).collect();
    if letters.is_empty() {
        return None;
    }
    letters
        .chars()
        .try_fold(0usize, |acc, c| {
            acc.checked_mul(26)?
                .checked_add((c.to_ascii_uppercase() as u8 - b'A') as usize + 1)
        })
        .map(|n| n - 1)
}

fn shared_strings<R: Read + Seek>(a: &mut Archive<R>) -> Result<Vec<String>, OfficeError> {
    let mut strings = Vec::new();
    let Some(xml) = a.part("xl/sharedStrings.xml")? else {
        return Ok(strings);
    };
    let mut reader = Reader::from_str(&xml);
    let (mut cur, mut in_t, mut skip) = (String::new(), false, 0usize);
    loop {
        match reader.read_event().map_err(|_| a.malformed())? {
            Event::Start(e) => match local(e.name().as_ref()) {
                // Phonetic guides repeat the text in another script.
                "rPh" | "phoneticPr" => skip += 1,
                "si" => cur.clear(),
                "t" => in_t = true,
                _ => {}
            },
            Event::Empty(e) if local(e.name().as_ref()) == "si" => strings.push(String::new()),
            Event::End(e) => match local(e.name().as_ref()) {
                "rPh" | "phoneticPr" => skip = skip.saturating_sub(1),
                "si" => strings.push(std::mem::take(&mut cur)),
                "t" => in_t = false,
                _ => {}
            },
            Event::Text(t) if in_t && skip == 0 => cur.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if in_t && skip == 0 => {
                if let Some(c) = entity(&r) {
                    cur.push(c);
                }
            }
            Event::Eof => return Ok(strings),
            _ => {}
        }
    }
}

fn xlsx<R: Read + Seek>(a: &mut Archive<R>) -> Result<String, OfficeError> {
    let workbook = a.required("xl/workbook.xml")?;
    let rels = relationships(a, "xl/_rels/workbook.xml.rels", "xl")?;
    let mut sheets: Vec<(String, String)> = Vec::new();
    let mut reader = Reader::from_str(&workbook);
    loop {
        match reader.read_event().map_err(|_| a.malformed())? {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "sheet" => {
                let name = attr(&e, "name").unwrap_or_default();
                if let Some(target) = rel_id(&e).and_then(|id| rels.get(&id).cloned()) {
                    sheets.push((name, target));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if sheets.is_empty() {
        sheets = numbered(&a.names(), "xl/worksheets/sheet")
            .into_iter()
            .enumerate()
            .map(|(i, n)| (format!("Planilha {}", i + 1), n))
            .collect();
    }
    let strings = shared_strings(a)?;
    let mut out = String::new();
    for (name, part) in sheets.into_iter().take(MAX_PARTS) {
        let Some(xml) = a.part(&part)? else {
            continue;
        };
        let head = header_text(&out, &format!("Planilha: {name}"));
        if room_after(a, &out, &head).is_none() {
            break;
        }
        out.push_str(&head);
        let cap = a.limits.output_bytes;
        let full = sheet(&xml, &strings, &mut out, cap).map_err(|_| a.malformed())?;
        if full {
            a.truncated = true;
            break;
        }
    }
    Ok(out)
}

/// Rows of one worksheet: cells joined by " | ", empty rows skipped.
/// Returns true when `out` reached `cap` bytes and the rest was left out.
fn sheet(
    xml: &str,
    strings: &[String],
    out: &mut String,
    cap: usize,
) -> Result<bool, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut row: Vec<String> = Vec::new();
    let mut rows = 0usize;
    let (mut col, mut kind) = (0usize, String::new());
    let (mut value, mut in_value) = (String::new(), false);
    let mut next_col = 0usize;
    let mut truncated = false;
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == "row" => {
                row.clear();
                next_col = 0;
            }
            Event::Start(e) if local(e.name().as_ref()) == "c" => {
                col = attr(&e, "r").and_then(|r| column(&r)).unwrap_or(next_col);
                kind = attr(&e, "t").unwrap_or_default();
                value.clear();
            }
            Event::Empty(e) if local(e.name().as_ref()) == "c" => {
                next_col = attr(&e, "r").and_then(|r| column(&r)).unwrap_or(next_col) + 1;
            }
            Event::Start(e) if matches!(local(e.name().as_ref()), "v" | "t") => in_value = true,
            Event::End(e) => match local(e.name().as_ref()) {
                "v" | "t" => in_value = false,
                "c" => {
                    next_col = col + 1;
                    let text: &str = match kind.as_str() {
                        "s" => value
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| strings.get(i))
                            .map_or("", String::as_str),
                        "b" => match value.trim() {
                            "1" => "VERDADEIRO",
                            "0" => "FALSO",
                            v => v,
                        },
                        _ => &value,
                    };
                    // Only the first bytes of a long cell are kept, so a
                    // long shared string used in many cells stays small.
                    let text = clip(text, MAX_CELL_BYTES);
                    if col < MAX_COLS && !text.trim().is_empty() {
                        if row.len() <= col {
                            row.resize(col + 1, String::new());
                        }
                        row[col] = text.replace(['\n', '\r'], " ").trim().to_string();
                    }
                }
                "row" => {
                    if row.iter().any(|c| !c.is_empty()) {
                        if rows >= MAX_ROWS {
                            truncated = true;
                            break;
                        }
                        let mut line = row.join(" | ");
                        line.push('\n');
                        if !push_capped(out, &line, cap) {
                            return Ok(true);
                        }
                        rows += 1;
                    }
                    row.clear();
                }
                _ => {}
            },
            Event::Text(t) if in_value => value.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if in_value => {
                if let Some(c) = entity(&r) {
                    value.push(c);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if truncated {
        let note = format!("[… planilha cortada nas primeiras {MAX_ROWS} linhas com dados]\n");
        if !push_capped(out, &note, cap) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The agent's `fs_read` for documents on disk: the same extractors and
/// caps as the attachments (Office/OpenDocument here, PDF by
/// `pdf_extract`). Registered in `buro_agent::documents`.
pub struct DocumentFiles;

impl buro_agent::documents::DocumentReader for DocumentFiles {
    fn read(
        &self,
        path: &Path,
        max_chars: usize,
    ) -> Result<buro_agent::documents::DocumentText, String> {
        use buro_agent::documents::DocumentText;
        let (text, cut) = if let Some(format) = Format::from_path(path) {
            let d = extract(path, format, max_chars).map_err(|e| e.to_string())?;
            (d.text, d.truncated)
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            let t = pdf_extract::extract_text(path)
                .map_err(|e| format!("não foi possível ler o PDF ({e})"))?;
            (t, false)
        } else {
            return Err("tipo de documento que o BURO não lê".into());
        };
        Ok(DocumentText {
            truncated: cut || text.chars().count() > max_chars,
            text: text.chars().take(max_chars).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    /// A one-page PDF with `text` in Helvetica (offsets computed).
    fn tiny_pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 18 Tf 72 720 Td ({text}) Tj ET");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
             /Resources << /Font << /F1 5 0 R >> >> >>"
                .to_string(),
            format!(
                "<< /Length {} >>\nstream\n{stream}\nendstream",
                stream.len()
            ),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for off in offsets {
            out.extend(format!("{off:010} 00000 n \n").bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        out
    }

    /// `fs_read` reads a Word file and a PDF written to disk.
    #[test]
    fn agent_reads_documents_on_disk() {
        use buro_agent::documents::DocumentReader;
        let dir = tempfile::tempdir().unwrap();
        let docx = dir.path().join("contrato.docx");
        let body = format!(
            r#"<w:document {W}><w:body><w:p><w:r><w:t>Cláusula primeira</w:t></w:r></w:p></w:body></w:document>"#
        );
        std::fs::write(
            &docx,
            build(&[("word/document.xml", body.as_str())]).into_inner(),
        )
        .unwrap();
        let d = DocumentFiles.read(&docx, 1_000).unwrap();
        assert_eq!(d.text, "Cláusula primeira");
        assert!(!d.truncated);
        let d = DocumentFiles.read(&docx, 5).unwrap();
        assert!(d.truncated);

        let pdf = dir.path().join("Recibo.PDF");
        std::fs::write(&pdf, tiny_pdf("Recibo de aluguel")).unwrap();
        let d = DocumentFiles.read(&pdf, 1_000).unwrap();
        assert!(d.text.contains("Recibo de aluguel"), "{:?}", d.text);
        let d = DocumentFiles.read(&pdf, 6).unwrap();
        assert!(d.text.chars().count() <= 6, "{:?}", d.text);
        assert!(d.truncated);

        // Damaged files are an error, not a crash.
        let bad = dir.path().join("ruim.xlsx");
        std::fs::write(&bad, b"isto nao e um zip").unwrap();
        assert!(DocumentFiles.read(&bad, 100).is_err());
        assert!(DocumentFiles.read(&dir.path().join("a.txt"), 100).is_err());
    }

    fn build(parts: &[(&str, &str)]) -> Cursor<Vec<u8>> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, body) in parts {
            w.start_file(*name, opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        let mut c = w.finish().unwrap();
        c.set_position(0);
        c
    }

    fn read(parts: &[(&str, &str)], f: Format) -> String {
        extract_from(build(parts), f, Limits::default())
            .unwrap()
            .text
    }

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    #[test]
    fn docx_paragraphs_tabs_breaks_and_tables() {
        let doc = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document {W}><w:body>
<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr>
  <w:r><w:t>Relatório</w:t></w:r><w:r><w:t xml:space="preserve"> de vendas &amp; metas</w:t></w:r></w:p>
<w:p><w:r><w:t>Nome</w:t><w:tab/><w:t>Valor</w:t><w:br/><w:t>linha 2</w:t></w:r></w:p>
<w:p><w:r><w:delText>apagado</w:delText></w:r></w:p>
<w:tbl><w:tblPr/>
  <w:tr><w:tc><w:p><w:r><w:t>Produto</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Preço</w:t></w:r></w:p></w:tc></w:tr>
  <w:tr><w:tc><w:p><w:r><w:t>Café</w:t></w:r></w:p><w:p><w:r><w:t>moído</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R$ 20</w:t></w:r></w:p></w:tc></w:tr>
</w:tbl>
<w:p><w:r><w:t>Fim</w:t></w:r></w:p>
</w:body></w:document>"#
        );
        let t = read(&[("word/document.xml", &doc)], Format::Docx);
        assert_eq!(
            t,
            "Relatório de vendas & metas\nNome\tValor\nlinha 2\nProduto | Preço\nCafé moído | R$ 20\nFim",
            "{t:?}"
        );
        assert!(!t.contains("apagado"));
    }

    #[test]
    fn xlsx_sheets_shared_strings_and_cells() {
        let workbook = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
<sheets><sheet name="Vendas" sheetId="1" r:id="rId1"/><sheet name="Resumo" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="x" Target="worksheets/sheet1.xml"/>
<Relationship Id="rId2" Type="x" Target="/xl/worksheets/sheet2.xml"/></Relationships>"#;
        let strings = r#"<sst><si><t>Mês</t></si><si><r><t>Total</t></r><r><t> R$</t></r></si><si><t>Jan</t><rPh><t>ジャン</t></rPh></si></sst>"#;
        let s1 = r#"<worksheet><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2" t="s"><v>2</v></c><c r="B2"><v>3.5</v></c><c r="C2" t="b"><v>1</v></c></row>
<row r="3"><c r="A3"/></row>
<row r="4"><c r="A4" t="inlineStr"><is><t>a &lt; b</t></is></c><c r="B4" t="str"><f>A1</f><v>Mês</v></c></row>
</sheetData></worksheet>"#;
        let s2 = r#"<worksheet><sheetData><row r="1"><c r="B1"><v>42</v></c></row></sheetData></worksheet>"#;
        let t = read(
            &[
                ("xl/workbook.xml", workbook),
                ("xl/_rels/workbook.xml.rels", rels),
                ("xl/sharedStrings.xml", strings),
                ("xl/worksheets/sheet1.xml", s1),
                ("xl/worksheets/sheet2.xml", s2),
            ],
            Format::Xlsx,
        );
        assert_eq!(
            t,
            "Planilha: Vendas\nMês |  | Total R$\nJan | 3.5 | VERDADEIRO\na < b | Mês\n\nPlanilha: Resumo\n | 42",
            "{t:?}"
        );
    }

    #[test]
    fn pptx_slides_in_presentation_order() {
        let pres = r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst>
<p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>"#;
        let rels = r#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/>
<Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#;
        let slide = |title: &str, body: &str| {
            format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:txBody><a:p><a:r><a:rPr lang="pt-BR"/><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r><a:br/><a:r><a:t>mais</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#
            )
        };
        let s1 = slide("Segundo", "b");
        let s2 = slide("Primeiro", "a");
        let t = read(
            &[
                ("ppt/presentation.xml", pres),
                ("ppt/_rels/presentation.xml.rels", rels),
                ("ppt/slides/slide1.xml", &s1),
                ("ppt/slides/slide2.xml", &s2),
            ],
            Format::Pptx,
        );
        assert_eq!(
            t, "Slide 1:\nPrimeiro\na\nmais\n\nSlide 2:\nSegundo\nb\nmais",
            "{t:?}"
        );
    }

    #[test]
    fn pptx_without_presentation_uses_file_numbers() {
        let s = |x: &str| {
            format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{x}</a:t></a:r></a:p></p:sld>"#
            )
        };
        let (a, b) = (s("dez"), s("dois"));
        let t = read(
            &[
                ("ppt/slides/slide10.xml", &a),
                ("ppt/slides/slide2.xml", &b),
            ],
            Format::Pptx,
        );
        assert_eq!(t, "Slide 1:\ndois\n\nSlide 2:\ndez");
    }

    const ODF_NS: &str =
        r#"xmlns:office="o" xmlns:text="t" xmlns:table="tb" xmlns:draw="d" xmlns:presentation="p""#;

    #[test]
    fn odt_headings_paragraphs_spaces_and_tables() {
        let content = format!(
            r#"<office:document-content {ODF_NS}><office:body><office:text>
<text:tracked-changes><text:changed-region><text:deletion><text:p>removido</text:p></text:deletion></text:changed-region></text:tracked-changes>
<text:h text:outline-level="1">Título</text:h>
<text:p>Olá<text:s text:c="3"/>mundo<text:tab/>fim<text:line-break/>nova <text:span>linha</text:span></text:p>
<table:table table:name="T"><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell><table:covered-table-cell/><table:table-cell><text:p>B</text:p></table:table-cell></table:table-row></table:table>
</office:text></office:body></office:document-content>"#
        );
        let t = read(&[("content.xml", &content)], Format::Odt);
        assert_eq!(t, "Título\nOlá   mundo\tfim\nnova linha\nA |  | B", "{t:?}");
    }

    #[test]
    fn ods_sheet_names_and_repeated_cells() {
        let content = format!(
            r#"<office:document-content {ODF_NS}><office:body><office:spreadsheet>
<table:table table:name="Custos">
<table:table-row><table:table-cell><text:p>Item</text:p></table:table-cell><table:table-cell table:number-columns-repeated="2"><text:p>x</text:p></table:table-cell></table:table-row>
<table:table-row table:number-rows-repeated="1048570"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
</table:table></office:spreadsheet></office:body></office:document-content>"#
        );
        let t = read(&[("content.xml", &content)], Format::Ods);
        assert_eq!(t, "Planilha: Custos\nItem | x | x", "{t:?}");
    }

    #[test]
    fn odp_slides() {
        let content = format!(
            r#"<office:document-content {ODF_NS}><office:body><office:presentation>
<draw:page draw:name="p1"><draw:frame><draw:text-box><text:p>Capa</text:p></draw:text-box></draw:frame>
<presentation:notes><draw:frame><draw:text-box><text:p>nota do orador</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>
<draw:page draw:name="p2"><draw:frame><draw:text-box><text:p>Conteúdo</text:p></draw:text-box></draw:frame></draw:page>
</office:presentation></office:body></office:document-content>"#
        );
        let t = read(&[("content.xml", &content)], Format::Odp);
        assert_eq!(t, "Slide 1:\nCapa\n\nSlide 2:\nConteúdo", "{t:?}");
    }

    #[test]
    fn zip_bomb_is_refused() {
        // 30 MB of zeros compress to a few dozen KB.
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(false);
        w.start_file("word/document.xml", opts).unwrap();
        let chunk = vec![b' '; 1024 * 1024];
        for _ in 0..30 {
            w.write_all(&chunk).unwrap();
        }
        let mut c = w.finish().unwrap();
        assert!(c.get_ref().len() < 1024 * 1024);
        c.set_position(0);
        let err = extract_from(c, Format::Docx, Limits::default()).unwrap_err();
        assert!(matches!(err, OfficeError::TooLarge(20)), "{err:?}");

        // The total cap counts every part read.
        let body = format!(
            "<w:document {W}><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
            "a".repeat(600)
        );
        let limits = Limits {
            entry_bytes: 1024,
            total_bytes: 1500,
            entries: 10,
            output_bytes: MAX_OUTPUT_BYTES,
        };
        let pres = r#"<p:presentation xmlns:p="p"/>"#;
        let parts = [
            ("ppt/presentation.xml", pres),
            ("ppt/slides/slide1.xml", body.as_str()),
            ("ppt/slides/slide2.xml", body.as_str()),
            ("ppt/slides/slide3.xml", body.as_str()),
        ];
        let err = extract_from(build(&parts), Format::Pptx, limits).unwrap_err();
        assert!(matches!(err, OfficeError::TooLarge(_)), "{err:?}");

        // And the number of parts.
        let many: Vec<(String, &str)> = (0..12).map(|i| (format!("f{i}.xml"), "x")).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let err = extract_from(build(&many), Format::Docx, limits).unwrap_err();
        assert!(matches!(err, OfficeError::TooManyEntries), "{err:?}");
    }

    fn xlsx_with(strings: &str, sheet: &str) -> Cursor<Vec<u8>> {
        build(&[
            ("xl/workbook.xml", "<workbook/>"),
            ("xl/sharedStrings.xml", strings),
            ("xl/worksheets/sheet1.xml", sheet),
        ])
    }

    #[test]
    fn shared_string_bomb_stays_within_the_output_budget() {
        // One long shared string referenced by every cell of a big sheet:
        // without caps this would build gigabytes of text.
        let strings = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(1024 * 1024));
        let row: String = (0..MAX_COLS).map(|_| r#"<c t="s"><v>0</v></c>"#).collect();
        let rows: String = (0..2_000).map(|_| format!("<row>{row}</row>")).collect();
        let sheet = format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
        let limits = Limits {
            output_bytes: 2 * 1024 * 1024,
            ..Limits::default()
        };
        let doc = extract_from(xlsx_with(&strings, &sheet), Format::Xlsx, limits).unwrap();
        assert!(doc.truncated);
        assert!(doc.text.len() <= limits.output_bytes, "{}", doc.text.len());
        assert!(doc.text.starts_with("Planilha: Planilha 1\nxxx"));

        // With the default budget a single cell keeps at most MAX_CELL_BYTES.
        let small =
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c></row></sheetData></worksheet>";
        let doc =
            extract_from(xlsx_with(&strings, small), Format::Xlsx, Limits::default()).unwrap();
        assert!(doc.text.len() < MAX_CELL_BYTES + 100, "{}", doc.text.len());
    }

    #[test]
    fn nested_repeated_odf_cells_stay_bounded() {
        // Three nested tables, each cell repeated 200 times around 1 KB of
        // text: 200^3 KB without caps.
        let text = "y".repeat(1024);
        let mut inner = format!("<text:p>{text}</text:p>");
        for _ in 0..3 {
            inner = format!(
                r#"<table:table><table:table-row><table:table-cell table:number-columns-repeated="200">{inner}</table:table-cell></table:table-row></table:table>"#
            );
        }
        let rows: String = (0..50)
            .map(|_| {
                format!(
                    r#"<table:table-row><table:table-cell table:number-columns-repeated="200">{inner}</table:table-cell></table:table-row>"#
                )
            })
            .collect();
        let content = format!(
            r#"<office:document-content {ODF_NS}><office:body><office:text><table:table>{rows}</table:table></office:text></office:body></office:document-content>"#
        );
        let limits = Limits {
            output_bytes: 4 * 1024 * 1024,
            ..Limits::default()
        };
        let doc = extract_from(build(&[("content.xml", &content)]), Format::Odt, limits).unwrap();
        assert!(doc.truncated);
        assert!(doc.text.len() <= limits.output_bytes, "{}", doc.text.len());
        assert!(doc.text.contains("yyy"));
    }

    #[test]
    fn odf_tables_stop_at_the_row_cap() {
        let rows: String = (0..MAX_ROWS + 5)
            .map(|i| format!("<table:table-row><table:table-cell><text:p>l{i}</text:p></table:table-cell></table:table-row>"))
            .collect();
        let content = format!(
            r#"<office:document-content {ODF_NS}><office:body><office:spreadsheet><table:table table:name="A">{rows}</table:table></office:spreadsheet></office:body></office:document-content>"#
        );
        let doc = extract_from(
            build(&[("content.xml", &content)]),
            Format::Ods,
            Limits::default(),
        )
        .unwrap();
        assert!(doc.truncated);
        assert_eq!(doc.text.lines().count(), MAX_ROWS + 1, "header + rows");
        assert!(doc.text.ends_with(&format!("l{}", MAX_ROWS - 1)));
    }

    #[test]
    fn small_budget_truncates_documents_and_slides() {
        let body = format!(
            "<w:document {W}><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p><w:p><w:r><w:t>fim</w:t></w:r></w:p></w:body></w:document>",
            "é".repeat(100)
        );
        let limits = Limits {
            output_bytes: 51,
            ..Limits::default()
        };
        let doc =
            extract_from(build(&[("word/document.xml", &body)]), Format::Docx, limits).unwrap();
        assert!(doc.truncated);
        assert_eq!(doc.text, "é".repeat(25));
        let doc = extract_from(
            build(&[("word/document.xml", &body)]),
            Format::Docx,
            Limits::default(),
        )
        .unwrap();
        assert!(!doc.truncated);

        let s = |x: &str| {
            format!(
                r#"<p:sld xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>{x}</a:t></a:r></a:p></p:sld>"#
            )
        };
        let (a, b) = (s("um"), s("dois"));
        let limits = Limits {
            output_bytes: 14,
            ..Limits::default()
        };
        let doc = extract_from(
            build(&[("ppt/slides/slide1.xml", &a), ("ppt/slides/slide2.xml", &b)]),
            Format::Pptx,
            limits,
        )
        .unwrap();
        assert!(doc.truncated);
        assert_eq!(doc.text, "Slide 1:\num");
    }

    #[test]
    fn malformed_files_give_a_typed_error_in_portuguese() {
        let err = extract_from(
            Cursor::new(b"isto nao e zip".to_vec()),
            Format::Docx,
            Limits::default(),
        )
        .unwrap_err();
        assert!(matches!(err, OfficeError::Malformed(_)));
        assert!(err.to_string().contains("danificado"));
        // A zip without the document part.
        let err =
            extract_from(build(&[("x.txt", "x")]), Format::Docx, Limits::default()).unwrap_err();
        assert!(matches!(err, OfficeError::Malformed(_)));
        // Broken XML.
        let err = extract_from(
            build(&[("word/document.xml", "<w:p><w:t>a</w:p></w:t>")]),
            Format::Docx,
            Limits::default(),
        )
        .unwrap_err();
        assert!(matches!(err, OfficeError::Malformed(_)), "{err:?}");
        // Encrypted OOXML / old binary Office.
        let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        ole.extend([0u8; 64]);
        let err = extract_from(Cursor::new(ole), Format::Xlsx, Limits::default()).unwrap_err();
        assert!(matches!(err, OfficeError::EncryptedOrLegacy));
    }

    #[test]
    fn formats_by_extension() {
        assert_eq!(Format::from_path(Path::new("a.DOCX")), Some(Format::Docx));
        assert_eq!(Format::from_path(Path::new("a.ods")), Some(Format::Ods));
        assert_eq!(Format::from_path(Path::new("a.doc")), None);
        assert!(is_legacy_ext("xls"));
        assert!(!is_legacy_ext("xlsx"));
        assert_eq!(column("A1"), Some(0));
        assert_eq!(column("AB12"), Some(27));
        assert_eq!(resolve("ppt", "../x/y.xml"), "x/y.xml");
        assert_eq!(resolve("xl", "/xl/worksheets/s.xml"), "xl/worksheets/s.xml");
    }
}
