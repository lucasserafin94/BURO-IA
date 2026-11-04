//! Text of Office documents attached in the chat: Word, Excel and PowerPoint
//! (`.docx`, `.xlsx`, `.pptx`) and OpenDocument (`.odt`, `.ods`, `.odp`).
//!
//! These are zip files of XML parts. Only the parts that hold text are read,
//! each through a size cap, so a small file that inflates to gigabytes (a
//! "zip bomb") is refused instead of filling the memory. Nothing in the
//! file is executed: macros, embedded objects and external links are
//! ignored.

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

/// Reads the text of the document at `path`.
pub fn extract(path: &Path, format: Format) -> Result<String, OfficeError> {
    let file = std::fs::File::open(path)?;
    extract_from(std::io::BufReader::new(file), format, Limits::default())
}

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub entry_bytes: u64,
    pub total_bytes: u64,
    pub entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entry_bytes: MAX_ENTRY_BYTES,
            total_bytes: MAX_TOTAL_BYTES,
            entries: MAX_ENTRIES,
        }
    }
}

/// Reads the text of a document from any seekable reader.
pub fn extract_from<R: Read + Seek>(
    mut reader: R,
    format: Format,
    limits: Limits,
) -> Result<String, OfficeError> {
    // An encrypted OOXML file, or a .doc renamed to .docx, is an OLE
    // compound file, not a zip.
    let mut magic = [0u8; 4];
    let n = reader.read(&mut magic)?;
    reader.seek(std::io::SeekFrom::Start(0))?;
    if n == 4 && magic == [0xD0, 0xCF, 0x11, 0xE0] {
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
    };
    let text = match format {
        Format::Docx => docx(&mut a)?,
        Format::Pptx => pptx(&mut a)?,
        Format::Xlsx => xlsx(&mut a)?,
        Format::Odt | Format::Ods | Format::Odp => odf(&mut a)?,
    };
    Ok(tidy(&text))
}

struct Archive<R: Read + Seek> {
    zip: zip::ZipArchive<R>,
    read: u64,
    limits: Limits,
    format: Format,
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
}

impl<'d> Walker<'d> {
    fn new(d: &'d Dialect) -> Self {
        Self {
            d,
            out: String::new(),
            tables: Vec::new(),
            in_para: 0,
            in_text: 0,
            skip: 0,
        }
    }

    fn target(&mut self) -> &mut String {
        match self.tables.last_mut() {
            Some(t) if t.in_cell => &mut t.cell,
            _ => &mut self.out,
        }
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
            let target = self.target();
            for c in s.chars() {
                if c.is_whitespace() {
                    if !target.ends_with([' ', '\n', '\t']) && !target.is_empty() {
                        target.push(' ');
                    }
                } else {
                    target.push(c);
                }
            }
        } else {
            self.target().push_str(s);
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
            self.target().push('\t');
        } else if self.d.brk.contains(&name) && (self.in_para > 0 || self.in_text > 0) {
            let sep = if self.in_cell() { ' ' } else { '\n' };
            self.target().push(sep);
        } else if self.d.space == Some(name) && self.in_para > 0 {
            let n = attr(e, "c")
                .and_then(|c| c.parse::<usize>().ok())
                .unwrap_or(1)
                .min(100);
            self.target().push_str(&" ".repeat(n));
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
                    for _ in 0..repeat {
                        if t.row.len() < MAX_COLS {
                            t.row.push(String::new());
                        }
                    }
                }
            }
        }
    }

    fn end_para(&mut self) {
        let sep = if self.in_cell() { ' ' } else { '\n' };
        let target = self.target();
        if !target.is_empty() && !target.ends_with(['\n', ' ']) {
            target.push(sep);
        } else if sep == '\n' && !target.ends_with('\n') {
            target.push('\n');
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
            if let Some(t) = self.tables.last_mut() {
                let cell = t.cell.trim().to_string();
                for _ in 0..t.cell_repeat.max(1) {
                    if t.row.len() < MAX_COLS {
                        t.row.push(cell.clone());
                    }
                }
                t.cell.clear();
                t.in_cell = false;
            }
        } else if name == self.d.row {
            let line = match self.tables.last_mut() {
                Some(t) => {
                    while t.row.last().is_some_and(String::is_empty) {
                        t.row.pop();
                    }
                    let line = t.row.join(" | ");
                    t.row.clear();
                    line
                }
                None => return,
            };
            if !line.is_empty() {
                let nested = self.tables.len() > 1;
                let target = self.target_outside_table();
                if nested {
                    if !target.is_empty() && !target.ends_with(' ') {
                        target.push_str("; ");
                    }
                    target.push_str(&line);
                } else {
                    if !target.is_empty() && !target.ends_with('\n') {
                        target.push('\n');
                    }
                    target.push_str(&line);
                    target.push('\n');
                }
            }
        } else if name == self.d.table {
            self.tables.pop();
            if self.tables.is_empty() && !self.out.ends_with('\n') {
                self.out.push('\n');
            }
        }
    }

    /// Where a finished row goes: the cell that holds this table, or the
    /// document when the table is not nested.
    fn target_outside_table(&mut self) -> &mut String {
        let n = self.tables.len();
        if n >= 2 && self.tables[n - 2].in_cell {
            &mut self.tables[n - 2].cell
        } else {
            &mut self.out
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
        match reader.read_event().map_err(|_| malformed())? {
            Event::Start(e) => {
                if walker.skip == 0 {
                    if let Some(h) = hook(&e) {
                        header(&mut walker.out, &h);
                    }
                }
                walker.start(&e, false);
            }
            Event::Empty(e) => {
                if walker.skip == 0 {
                    if let Some(h) = hook(&e) {
                        header(&mut walker.out, &h);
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

fn header(out: &mut String, h: &str) {
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(h);
    out.push('\n');
}

fn docx<R: Read + Seek>(a: &mut Archive<R>) -> Result<String, OfficeError> {
    let xml = a.required("word/document.xml")?;
    let mut w = Walker::new(&OOXML);
    let label = a.format.label();
    walk(&xml, &mut w, |_| None, || OfficeError::Malformed(label))?;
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
        let mut w = Walker::new(&OOXML);
        walk(&xml, &mut w, |_| None, || OfficeError::Malformed(label))?;
        header(&mut out, &format!("Slide {}:", i + 1));
        out.push_str(w.out.trim());
        out.push('\n');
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
    let mut w = Walker::new(&ODF);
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
        header(&mut out, &format!("Planilha: {name}"));
        sheet(&xml, &strings, &mut out).map_err(|_| a.malformed())?;
    }
    Ok(out)
}

/// Rows of one worksheet: cells joined by " | ", empty rows skipped.
fn sheet(xml: &str, strings: &[String], out: &mut String) -> Result<(), quick_xml::Error> {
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
                    let text = match kind.as_str() {
                        "s" => value
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| strings.get(i).cloned())
                            .unwrap_or_default(),
                        "b" => match value.trim() {
                            "1" => "VERDADEIRO".into(),
                            "0" => "FALSO".into(),
                            v => v.to_string(),
                        },
                        _ => value.clone(),
                    };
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
                        } else {
                            out.push_str(&row.join(" | "));
                            out.push('\n');
                            rows += 1;
                        }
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
        out.push_str(&format!(
            "[… planilha cortada nas primeiras {MAX_ROWS} linhas com dados]\n"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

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
        extract_from(build(parts), f, Limits::default()).unwrap()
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
