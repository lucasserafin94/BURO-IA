//! PDF on A4 with the fonts every PDF reader has (Helvetica and Courier,
//! WinAnsi encoding, which covers Portuguese). Text wraps at word bounds,
//! tables get borders and a shaded header, and every page has its number.
//! Characters outside WinAnsi (emoji, Asian scripts) are written as `?`.

use crate::markdown::{Block, Run};

const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN: f32 = 56.0;
const BODY: f32 = 11.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Font {
    Regular,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

impl Font {
    fn name(self) -> &'static str {
        match self {
            Font::Regular => "F1",
            Font::Bold => "F2",
            Font::Italic => "F3",
            Font::BoldItalic => "F4",
            Font::Mono => "F5",
        }
    }
    fn of(r: &Run, bold: bool) -> Font {
        match (r.code, r.bold || bold, r.italic) {
            (true, _, _) => Font::Mono,
            (_, true, true) => Font::BoldItalic,
            (_, true, false) => Font::Bold,
            (_, false, true) => Font::Italic,
            _ => Font::Regular,
        }
    }
    fn bold(self) -> bool {
        matches!(self, Font::Bold | Font::BoldItalic)
    }
}

/// Helvetica widths (1/1000 em) for ASCII 32..=126.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
/// Helvetica-Bold widths for ASCII 32..=126.
const HELV_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// The letter an accented one is drawn like (for its width).
fn base(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'À'..='Å' => 'A',
        'ç' => 'c',
        'Ç' => 'C',
        'è'..='ë' => 'e',
        'È'..='Ë' => 'E',
        'ì'..='ï' => 'i',
        'Ì'..='Ï' => 'I',
        'ñ' => 'n',
        'Ñ' => 'N',
        'ò'..='ö' => 'o',
        'Ò'..='Ö' => 'O',
        'ù'..='ü' => 'u',
        'Ù'..='Ü' => 'U',
        'ý' | 'ÿ' => 'y',
        'Ý' => 'Y',
        _ => c,
    }
}

/// Width of one character in points.
fn char_width(c: char, font: Font, size: f32) -> f32 {
    if font == Font::Mono {
        return 0.6 * size;
    }
    let bold = font.bold();
    // Punctuation outside ASCII that Portuguese text uses.
    let special: Option<u16> = match c {
        '—' | '…' | '‰' | '™' => Some(1000),
        '–' | '€' | '«' | '»' | '§' => Some(556),
        '“' | '”' | '„' => Some(if bold { 500 } else { 333 }),
        '‘' | '’' | '‚' => Some(if bold { 278 } else { 222 }),
        '•' => Some(350),
        '°' => Some(400),
        'º' => Some(365),
        'ª' => Some(370),
        '©' | '®' => Some(737),
        '×' | '÷' | '±' => Some(584),
        '·' => Some(278),
        '¡' => Some(333),
        '¿' | 'ß' => Some(611),
        _ => None,
    };
    if let Some(w) = special {
        return f32::from(w) * size / 1000.0;
    }
    let table = if bold { &HELV_BOLD } else { &HELV };
    let c = base(c);
    let w = match c as u32 {
        32..=126 => table[(c as u32 - 32) as usize],
        _ => 556,
    };
    f32::from(w) * size / 1000.0
}

fn text_width(s: &str, font: Font, size: f32) -> f32 {
    s.chars().map(|c| char_width(c, font, size)).sum()
}

/// A character in WinAnsi (Windows-1252), or `?`.
fn win_ansi(c: char) -> u8 {
    let u = c as u32;
    match u {
        0x20..=0x7E | 0xA0..=0xFF => u as u8,
        _ => match c {
            '€' => 0x80,
            '‚' => 0x82,
            'ƒ' => 0x83,
            '„' => 0x84,
            '…' => 0x85,
            '†' => 0x86,
            '‡' => 0x87,
            'ˆ' => 0x88,
            '‰' => 0x89,
            'Š' => 0x8A,
            '‹' => 0x8B,
            'Œ' => 0x8C,
            'Ž' => 0x8E,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            '˜' => 0x98,
            '™' => 0x99,
            'š' => 0x9A,
            '›' => 0x9B,
            'œ' => 0x9C,
            'ž' => 0x9E,
            'Ÿ' => 0x9F,
            '\t' => b' ',
            _ => b'?',
        },
    }
}

/// A PDF string literal: `(…)` with `\`, `(` and `)` escaped, WinAnsi bytes.
fn literal(s: &str) -> Vec<u8> {
    let mut out = vec![b'('];
    for c in s.chars() {
        let b = win_ansi(c);
        if matches!(b, b'\\' | b'(' | b')') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out.push(b')');
    out
}

/// A piece of text on a line.
#[derive(Debug, Clone)]
struct Piece {
    text: String,
    font: Font,
}

/// Breaks styled runs into lines no wider than `width`.
fn wrap(runs: &[Run], bold: bool, size: f32, width: f32) -> Vec<Vec<Piece>> {
    // Words keep their font; a word may hold pieces of several fonts.
    let mut words: Vec<Vec<Piece>> = Vec::new();
    let mut current: Vec<Piece> = Vec::new();
    for r in runs {
        let font = Font::of(r, bold);
        for (i, part) in r.text.split(' ').enumerate() {
            if i > 0 && !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            if !part.is_empty() {
                current.push(Piece {
                    text: part.to_string(),
                    font,
                });
            }
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    let space = char_width(' ', Font::Regular, size);
    let mut lines: Vec<Vec<Piece>> = Vec::new();
    let mut line: Vec<Piece> = Vec::new();
    let mut used = 0.0f32;
    for word in words {
        let w: f32 = word.iter().map(|p| text_width(&p.text, p.font, size)).sum();
        if !line.is_empty() && used + space + w > width {
            lines.push(std::mem::take(&mut line));
            used = 0.0;
        }
        // A word wider than the line is cut.
        if w > width {
            for p in word {
                let mut chunk = String::new();
                for c in p.text.chars() {
                    let cw = char_width(c, p.font, size);
                    if used + cw > width && !(chunk.is_empty() && line.is_empty()) {
                        if !chunk.is_empty() {
                            line.push(Piece {
                                text: std::mem::take(&mut chunk),
                                font: p.font,
                            });
                        }
                        lines.push(std::mem::take(&mut line));
                        used = 0.0;
                    }
                    chunk.push(c);
                    used += cw;
                }
                if !chunk.is_empty() {
                    line.push(Piece {
                        text: chunk,
                        font: p.font,
                    });
                }
            }
            continue;
        }
        if !line.is_empty() {
            line.push(Piece {
                text: " ".into(),
                font: word[0].font,
            });
            used += space;
        }
        used += w;
        line.extend(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}

/// Lays text out on pages.
struct Writer {
    pages: Vec<Vec<u8>>,
    page: Vec<u8>,
    y: f32,
}

impl Writer {
    fn new() -> Self {
        Self {
            pages: Vec::new(),
            page: Vec::new(),
            y: PAGE_H - MARGIN,
        }
    }

    fn new_page(&mut self) {
        self.pages.push(std::mem::take(&mut self.page));
        self.y = PAGE_H - MARGIN;
    }

    fn at_top(&self) -> bool {
        self.y >= PAGE_H - MARGIN - 0.1
    }

    /// Room for `h` more points, or a new page.
    fn need(&mut self, h: f32) {
        if self.y - h < MARGIN + 20.0 && !self.at_top() {
            self.new_page();
        }
    }

    fn raw(&mut self, s: &str) {
        self.page.extend_from_slice(s.as_bytes());
    }

    fn text_at(&mut self, x: f32, y: f32, pieces: &[Piece], size: f32, gray: f32) {
        let mut x = x;
        for p in pieces {
            self.raw(&format!(
                "BT {gray:.2} g /{} {size:.1} Tf 1 0 0 1 {x:.2} {y:.2} Tm ",
                p.font.name()
            ));
            self.page.extend(literal(&p.text));
            self.raw(" Tj ET\n");
            x += text_width(&p.text, p.font, size);
        }
    }

    /// A wrapped paragraph; `prefix` (a bullet or "1.") hangs on the left.
    #[allow(clippy::too_many_arguments)]
    fn paragraph(
        &mut self,
        runs: &[Run],
        bold: bool,
        size: f32,
        indent: f32,
        prefix: Option<&str>,
        after: f32,
        gray: f32,
    ) {
        let leading = size * 1.35;
        let hang = if prefix.is_some() { 16.0 } else { 0.0 };
        let x = MARGIN + indent + hang;
        let lines = wrap(runs, bold, size, PAGE_W - MARGIN - x);
        for (i, line) in lines.iter().enumerate() {
            self.need(leading);
            self.y -= leading;
            if i == 0 {
                if let Some(p) = prefix {
                    let piece = Piece {
                        text: p.to_string(),
                        font: Font::Regular,
                    };
                    self.text_at(MARGIN + indent, self.y, &[piece], size, gray);
                }
            }
            let y = self.y;
            self.text_at(x, y, line, size, gray);
        }
        self.y -= after;
    }

    fn rule(&mut self) {
        self.need(14.0);
        self.y -= 7.0;
        let y = self.y;
        self.raw(&format!(
            "0.75 G 0.8 w {MARGIN:.2} {y:.2} m {:.2} {y:.2} l S\n",
            PAGE_W - MARGIN
        ));
        self.y -= 7.0;
    }

    fn code(&mut self, code: &str) {
        let size = 9.0;
        let leading = size * 1.3;
        let width = PAGE_W - 2.0 * MARGIN - 12.0;
        for raw in code.split('\n') {
            let run = Run {
                text: raw.replace('\t', "    "),
                bold: false,
                italic: false,
                code: true,
            };
            for line in wrap(std::slice::from_ref(&run), false, size, width) {
                self.need(leading);
                self.y -= leading;
                self.raw(&format!(
                    "0.95 g {MARGIN:.2} {:.2} {:.2} {leading:.2} re f\n",
                    self.y - 3.0,
                    PAGE_W - 2.0 * MARGIN
                ));
                let y = self.y;
                self.text_at(MARGIN + 6.0, y, &line, size, 0.15);
            }
        }
        self.y -= 8.0;
    }

    fn table(&mut self, rows: &[Vec<Vec<Run>>]) {
        let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let size = if cols > 5 { 8.5 } else { 10.0 };
        let leading = size * 1.3;
        let pad = 4.0;
        let total = PAGE_W - 2.0 * MARGIN;
        let col_w = total / cols as f32;
        let header = rows.first().cloned();
        for (i, row) in rows.iter().enumerate() {
            let is_header = i == 0;
            let cells: Vec<Vec<Vec<Piece>>> = (0..cols)
                .map(|c| {
                    let runs = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
                    wrap(runs, is_header, size, col_w - 2.0 * pad)
                })
                .collect();
            let lines = cells.iter().map(Vec::len).max().unwrap_or(1);
            let h = lines as f32 * leading + 2.0 * pad;
            if self.y - h < MARGIN + 20.0 && !self.at_top() {
                self.new_page();
                // The header goes again at the top of the new page.
                if !is_header {
                    if let Some(hd) = &header {
                        self.table_row(hd, true, cols, size, col_w, pad, leading);
                    }
                }
            }
            self.table_row(row, is_header, cols, size, col_w, pad, leading);
        }
        self.y -= 10.0;
    }

    #[allow(clippy::too_many_arguments)]
    fn table_row(
        &mut self,
        row: &[Vec<Run>],
        header: bool,
        cols: usize,
        size: f32,
        col_w: f32,
        pad: f32,
        leading: f32,
    ) {
        let cells: Vec<Vec<Vec<Piece>>> = (0..cols)
            .map(|c| {
                let runs = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
                wrap(runs, header, size, col_w - 2.0 * pad)
            })
            .collect();
        let lines = cells.iter().map(Vec::len).max().unwrap_or(1);
        let h = lines as f32 * leading + 2.0 * pad;
        let top = self.y;
        let bottom = top - h;
        if header {
            self.raw(&format!(
                "0.85 0.89 0.95 rg {MARGIN:.2} {bottom:.2} {:.2} {h:.2} re f\n",
                col_w * cols as f32
            ));
        }
        for (c, cell) in cells.iter().enumerate() {
            let x = MARGIN + c as f32 * col_w;
            self.raw(&format!(
                "0.7 G 0.5 w {x:.2} {bottom:.2} {col_w:.2} {h:.2} re S\n"
            ));
            for (l, line) in cell.iter().enumerate() {
                let y = top - pad - (l as f32 + 1.0) * leading + size * 0.25;
                self.text_at(x + pad, y, line, size, 0.1);
            }
        }
        self.y = bottom;
    }

    fn finish(mut self) -> Vec<Vec<u8>> {
        if !self.page.is_empty() || self.pages.is_empty() {
            self.pages.push(self.page);
        }
        self.pages
    }
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 22.0,
        2 => 17.0,
        3 => 14.0,
        _ => 12.0,
    }
}

pub fn write(blocks: &[Block], title: Option<&str>) -> Vec<u8> {
    let mut w = Writer::new();
    for b in blocks {
        match b {
            Block::Heading(level, runs) => {
                let size = heading_size(*level);
                // Keep a heading with at least two lines of what follows.
                w.need(size * 1.35 + BODY * 3.0 + 10.0);
                if !w.at_top() {
                    w.y -= size * 0.6;
                }
                w.paragraph(runs, true, size, 0.0, None, size * 0.35, 0.12);
            }
            Block::Paragraph(runs) => w.paragraph(runs, false, BODY, 0.0, None, 7.0, 0.1),
            Block::Item {
                depth,
                number,
                runs,
                ..
            } => {
                let prefix = match number {
                    Some(n) => format!("{n}."),
                    None => ["•", "–", "·"][*depth as usize % 3].to_string(),
                };
                w.paragraph(
                    runs,
                    false,
                    BODY,
                    f32::from(*depth) * 16.0,
                    Some(&prefix),
                    3.0,
                    0.1,
                );
            }
            Block::Quote(runs) => {
                let mut rs = runs.clone();
                rs.iter_mut().for_each(|r| r.italic = true);
                w.paragraph(&rs, false, BODY, 14.0, None, 7.0, 0.3);
            }
            Block::Code(c) => w.code(c),
            Block::Table(rows) => w.table(rows),
            Block::Rule => w.rule(),
            Block::PageBreak => {
                if !w.at_top() {
                    w.new_page();
                }
            }
        }
    }
    assemble(w.finish(), title)
}

/// Writes the objects, the page tree and the cross-reference table.
fn assemble(pages: Vec<Vec<u8>>, title: Option<&str>) -> Vec<u8> {
    let n = pages.len();
    // 1 catalog, 2 pages, 3..=7 fonts, 8 info, then (page, content) pairs.
    let fonts = [
        "Helvetica",
        "Helvetica-Bold",
        "Helvetica-Oblique",
        "Helvetica-BoldOblique",
        "Courier",
    ];
    let first_page = 9;
    let mut objects: Vec<Vec<u8>> = Vec::new();
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..n)
        .map(|i| format!("{} 0 R", first_page + 2 * i))
        .collect();
    objects.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes());
    for f in fonts {
        objects.push(
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /{f} /Encoding /WinAnsiEncoding >>")
                .into_bytes(),
        );
    }
    let mut info = b"<< /Producer (BURO AI) /Creator (BURO AI)".to_vec();
    if let Some(t) = title {
        info.extend_from_slice(b" /Title ");
        info.extend(literal(t));
    }
    info.extend_from_slice(b" >>");
    objects.push(info);
    for (i, content) in pages.into_iter().enumerate() {
        let mut body = content;
        // Page number at the bottom.
        let label = format!("{} / {n}", i + 1);
        let x = PAGE_W / 2.0 - text_width(&label, Font::Regular, 9.0) / 2.0;
        body.extend_from_slice(format!("BT 0.5 g /F1 9 Tf 1 0 0 1 {x:.2} 30 Tm ").as_bytes());
        body.extend(literal(&label));
        body.extend_from_slice(b" Tj ET\n");
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {PAGE_W} {PAGE_H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R /F3 5 0 R /F4 6 0 R /F5 7 0 R >> >> /Contents {} 0 R >>",
                first_page + 2 * i + 1
            )
            .into_bytes(),
        );
        let mut stream = format!("<< /Length {} >>\nstream\n", body.len()).into_bytes();
        stream.extend(body);
        stream.extend_from_slice(b"\nendstream");
        objects.push(stream);
    }

    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::with_capacity(objects.len());
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 8 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    #[test]
    fn portuguese_text_is_win_ansi() {
        assert_eq!(literal("ação (ok)"), b"(a\xE7\xE3o \\(ok\\))".to_vec());
        assert_eq!(literal("•—€"), vec![b'(', 0x95, 0x97, 0x80, b')']);
        assert_eq!(literal("日"), b"(?)".to_vec());
    }

    #[test]
    fn lines_wrap_inside_the_margins() {
        let runs = vec![Run::plain("palavra ".repeat(60))];
        let width = PAGE_W - 2.0 * MARGIN;
        let lines = wrap(&runs, false, BODY, width);
        assert!(lines.len() > 3);
        for l in &lines {
            let w: f32 = l.iter().map(|p| text_width(&p.text, p.font, BODY)).sum();
            assert!(w <= width + 0.01, "{w}");
        }
        // A word longer than the line is cut instead of overflowing.
        let long = wrap(&[Run::plain("x".repeat(400))], false, BODY, 100.0);
        assert!(long.len() > 5);
    }

    #[test]
    fn long_documents_get_numbered_pages_and_a_valid_xref() {
        let mut md = String::from("# Relatório\n\n");
        for i in 0..200 {
            md.push_str(&format!(
                "Parágrafo {i} com algum texto para ocupar a linha.\n\n"
            ));
        }
        md.push_str("| a | b |\n|---|---|\n");
        for i in 0..80 {
            md.push_str(&format!("| {i} | valor |\n"));
        }
        let pdf = write(&parse(&md), Some("Relatório"));
        let s = String::from_utf8_lossy(&pdf);
        let pages = s.matches("/Type /Page ").count();
        assert!(pages >= 5, "{pages}");
        assert!(s.contains(&format!("(1 / {pages})")));
        // Every offset in the xref points at its object.
        let start: usize = s
            .rsplit("startxref\n")
            .next()
            .and_then(|t| t.lines().next())
            .and_then(|t| t.parse().ok())
            .expect("startxref");
        let tail = String::from_utf8_lossy(&pdf[start..]).into_owned();
        assert!(tail.starts_with("xref"));
        for (i, line) in tail
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
        {
            let off: usize = line[..10].parse().expect("offset");
            assert!(
                pdf[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()),
                "object {}",
                i + 1
            );
        }
    }
}
