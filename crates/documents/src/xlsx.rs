//! Excel (`.xlsx`): one sheet per table, a bold header row that stays on
//! screen when scrolling, columns sized to their text, numbers stored as
//! numbers (also "1.234,56", "12%" and "R$ 10,00") and formulas that Excel
//! calculates when it opens the file. Portuguese function names (`SOMA`,
//! `MÉDIA`, `SE`…) and `;` separators are turned into what the file format
//! expects.

use crate::markdown::{plain_text, Block};
use crate::{core_props, package, xml, DocError, MAX_CELLS};

/// A sheet given as rows of cell texts; the first row is the header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}

/// One sheet per Markdown table, named after the heading above it. A text
/// with no table becomes one column of lines.
pub fn sheets_from_blocks(blocks: &[Block]) -> Vec<Sheet> {
    let mut sheets = Vec::new();
    let mut last_heading: Option<String> = None;
    let mut lines: Vec<Vec<String>> = Vec::new();
    for b in blocks {
        match b {
            Block::Heading(_, r) => {
                let h = plain_text(r);
                lines.push(vec![h.clone()]);
                last_heading = Some(h);
            }
            Block::Table(rows) => sheets.push(Sheet {
                name: last_heading
                    .take()
                    .unwrap_or_else(|| format!("Planilha{}", sheets.len() + 1)),
                rows: rows
                    .iter()
                    .map(|r| r.iter().map(|c| plain_text(c)).collect())
                    .collect(),
            }),
            Block::Paragraph(r) | Block::Quote(r) | Block::Item { runs: r, .. } => {
                lines.push(vec![plain_text(r)]);
            }
            Block::Code(c) => lines.extend(c.lines().map(|l| vec![l.to_string()])),
            Block::Rule | Block::PageBreak => {}
        }
    }
    if sheets.is_empty() && !lines.is_empty() {
        sheets.push(Sheet {
            name: "Planilha1".into(),
            rows: lines,
        });
    }
    sheets
}

/// Column letters: 0 → A, 25 → Z, 26 → AA.
fn column(mut i: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (i % 26) as u8);
        if i < 26 {
            break;
        }
        i = i / 26 - 1;
    }
    s.reverse();
    String::from_utf8_lossy(&s).into_owned()
}

/// Style indexes in `styles.xml`.
const HEADER: u8 = 1;
pub(crate) const PERCENT: u8 = 2;
pub(crate) const CURRENCY: u8 = 3;
const DECIMAL: u8 = 4;

#[derive(Debug, PartialEq)]
pub(crate) enum Cell {
    Empty,
    Text(String),
    Number(f64, u8),
    Formula(String),
}

/// "1.234,56" or "1,234.56" or "1200,50" → the number.
fn number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() || t.len() > 30 {
        return None;
    }
    let (neg, t) = match t.strip_prefix('-') {
        Some(r) => (true, r.trim_start()),
        None => (false, t),
    };
    if !t
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return None;
    }
    if !t.starts_with(|c: char| c.is_ascii_digit()) || !t.ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let digits = t.chars().filter(char::is_ascii_digit).count();
    // Codes with leading zeros and long identifiers stay text.
    let leading_zero =
        t.len() > 1 && t.starts_with('0') && !t.starts_with("0,") && !t.starts_with("0.");
    if leading_zero || digits > 15 {
        return None;
    }
    let dots = t.matches('.').count();
    let commas = t.matches(',').count();
    let normalized = match (dots, commas) {
        (0, 0) => t.to_string(),
        (_, 0) if dots == 1 => t.to_string(),
        (_, 0) => t.replace('.', ""),
        (0, 1) => t.replace(',', "."),
        (0, _) => t.replace(',', ""),
        _ => {
            let last_dot = t.rfind('.').unwrap_or(0);
            let last_comma = t.rfind(',').unwrap_or(0);
            if last_comma > last_dot {
                t.replace('.', "").replace(',', ".")
            } else {
                t.replace(',', "")
            }
        }
    };
    let v: f64 = normalized.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Portuguese spreadsheet functions and their names in the file format.
const FUNCTIONS: &[(&str, &str)] = &[
    ("SOMASE", "SUMIF"),
    ("SOMASES", "SUMIFS"),
    ("SOMA", "SUM"),
    ("MÉDIASE", "AVERAGEIF"),
    ("MÉDIA", "AVERAGE"),
    ("MEDIA", "AVERAGE"),
    ("MÁXIMO", "MAX"),
    ("MAXIMO", "MAX"),
    ("MÍNIMO", "MIN"),
    ("MINIMO", "MIN"),
    ("CONT.SES", "COUNTIFS"),
    ("CONT.SE", "COUNTIF"),
    ("CONT.VALORES", "COUNTA"),
    ("CONT.NÚM", "COUNT"),
    ("CONT.NUM", "COUNT"),
    ("PROCV", "VLOOKUP"),
    ("PROCH", "HLOOKUP"),
    ("PROCX", "XLOOKUP"),
    ("ÍNDICE", "INDEX"),
    ("INDICE", "INDEX"),
    ("CORRESP", "MATCH"),
    ("ARRED", "ROUND"),
    ("ARREDONDAR.PARA.CIMA", "ROUNDUP"),
    ("ARREDONDAR.PARA.BAIXO", "ROUNDDOWN"),
    ("SEERRO", "IFERROR"),
    ("SE", "IF"),
    ("HOJE", "TODAY"),
    ("AGORA", "NOW"),
    ("CONCATENAR", "CONCATENATE"),
    ("ABS", "ABS"),
    ("E", "AND"),
    ("OU", "OR"),
    ("NÃO", "NOT"),
];

/// The English name of a spreadsheet function written in Portuguese.
pub(crate) fn english_function(upper: &str) -> Option<&'static str> {
    FUNCTIONS
        .iter()
        .find(|(pt, _)| *pt == upper)
        .map(|(_, en)| *en)
}

/// A formula as the file stores it: English names, `,` between arguments,
/// no leading `=`. Text in quotes is left alone.
fn formula(f: &str) -> String {
    let f = f.trim().trim_start_matches('=');
    let mut out = String::with_capacity(f.len());
    let chars: Vec<char> = f.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            let end = (i + 1..chars.len())
                .find(|j| chars[*j] == '"')
                .unwrap_or(chars.len() - 1);
            out.extend(&chars[i..=end]);
            i = end + 1;
            continue;
        }
        if c == ';' {
            out.push(',');
            i += 1;
            continue;
        }
        if c.is_alphabetic() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let upper = word.to_uppercase();
            let is_call = chars.get(i) == Some(&'(');
            match FUNCTIONS.iter().find(|(pt, _)| *pt == upper) {
                Some((_, en)) if is_call => out.push_str(en),
                _ => out.push_str(&word),
            }
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

pub(crate) fn cell(text: &str) -> Cell {
    let t = text.trim();
    if t.is_empty() {
        return Cell::Empty;
    }
    if t.starts_with('=') && t.len() > 1 {
        return Cell::Formula(formula(t));
    }
    if let Some(p) = t.strip_suffix('%') {
        if let Some(v) = number(p) {
            return Cell::Number(v / 100.0, PERCENT);
        }
    }
    for cur in ["R$", "US$", "$", "€"] {
        if let Some(v) = t.strip_prefix(cur).and_then(number) {
            return Cell::Number(v, CURRENCY);
        }
    }
    match number(t) {
        Some(v) if v.fract() != 0.0 => Cell::Number(v, DECIMAL),
        Some(v) => Cell::Number(v, 0),
        None => Cell::Text(t.to_string()),
    }
}

/// Excel's rules for sheet names: 31 characters, none of `[]:*?/\`,
/// unique (ignoring case).
fn sheet_names(sheets: &[Sheet]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (i, s) in sheets.iter().enumerate() {
        let clean: String = s
            .name
            .chars()
            .filter(|c| !"[]:*?/\\".contains(*c) && !c.is_control())
            .collect();
        let clean = clean.trim().trim_matches('\'').to_string();
        let mut base: String = clean.chars().take(31).collect();
        if base.is_empty() {
            base = format!("Planilha{}", i + 1);
        }
        let mut name = base.clone();
        let mut n = 2;
        while names
            .iter()
            .any(|x| x.to_lowercase() == name.to_lowercase())
        {
            let suffix = format!(" ({n})");
            name = format!(
                "{}{suffix}",
                base.chars()
                    .take(31 - suffix.chars().count())
                    .collect::<String>()
            );
            n += 1;
        }
        names.push(name);
    }
    names
}

fn worksheet(sheet: &Sheet) -> String {
    let cols = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![8usize; cols];
    for row in &sheet.rows {
        for (c, v) in row.iter().enumerate() {
            widths[c] = widths[c].max(v.chars().count().min(60) + 2);
        }
    }
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
    );
    if sheet.rows.len() > 1 {
        s.push_str(r#"<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>"#);
    }
    if cols > 0 {
        s.push_str("<cols>");
        for (i, w) in widths.iter().enumerate() {
            s.push_str(&format!(
                r#"<col min="{n}" max="{n}" width="{w}" customWidth="1"/>"#,
                n = i + 1
            ));
        }
        s.push_str("</cols>");
    }
    s.push_str("<sheetData>");
    for (r, row) in sheet.rows.iter().enumerate() {
        let rn = r + 1;
        s.push_str(&format!(r#"<row r="{rn}">"#));
        for (c, v) in row.iter().enumerate() {
            let at = format!("{}{rn}", column(c));
            // The header row is text, even "2026".
            let parsed = if r == 0 && sheet.rows.len() > 1 {
                match v.trim() {
                    "" => Cell::Empty,
                    t => Cell::Text(t.to_string()),
                }
            } else {
                cell(v)
            };
            let style = |st: u8| {
                if r == 0 && sheet.rows.len() > 1 {
                    format!(r#" s="{HEADER}""#)
                } else if st > 0 {
                    format!(r#" s="{st}""#)
                } else {
                    String::new()
                }
            };
            match parsed {
                Cell::Empty => {}
                Cell::Text(t) => s.push_str(&format!(
                    r#"<c r="{at}" t="inlineStr"{}><is><t xml:space="preserve">{}</t></is></c>"#,
                    style(0),
                    xml(&t)
                )),
                Cell::Number(n, st) => {
                    s.push_str(&format!(r#"<c r="{at}"{}><v>{n}</v></c>"#, style(st)))
                }
                Cell::Formula(f) => {
                    // A total of money shows as money, of rates as a rate.
                    // The value goes along, so viewers that do not calculate
                    // (and BURO's preview) show it; Excel calculates again.
                    let (cached, st) = match crate::formula::evaluate(&sheet.rows, v) {
                        Some((n, st)) => (format!("<v>{n}</v>"), st),
                        None => (String::new(), 0),
                    };
                    s.push_str(&format!(
                        r#"<c r="{at}"{}><f>{}</f>{cached}</c>"#,
                        style(st),
                        xml(&f)
                    ))
                }
            }
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData>");
    s.push_str(r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#);
    s
}

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><numFmts count="2"><numFmt numFmtId="164" formatCode="&quot;R$&quot; #,##0.00"/><numFmt numFmtId="165" formatCode="0.0%"/></numFmts><fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font><font><b/><sz val="11"/><color rgb="FFFFFFFF"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill><fill><patternFill patternType="solid"><fgColor rgb="FF2F5496"/><bgColor indexed="64"/></patternFill></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="5"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/><xf numFmtId="165" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="164" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/><xf numFmtId="4" fontId="0" fillId="0" borderId="0" xfId="0" applyNumberFormat="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#;

pub fn write(sheets: &[Sheet], title: Option<&str>) -> Result<Vec<u8>, DocError> {
    let sheets: Vec<&Sheet> = sheets.iter().filter(|s| !s.rows.is_empty()).collect();
    if sheets.is_empty() {
        return Err(DocError::Empty(
            "a planilha precisa de linhas (uma tabela em Markdown ou `sheets`)",
        ));
    }
    let cells: usize = sheets.iter().flat_map(|s| &s.rows).map(Vec::len).sum();
    if cells > MAX_CELLS {
        return Err(DocError::TooLarge);
    }
    let owned: Vec<Sheet> = sheets.iter().map(|s| (*s).clone()).collect();
    let names = sheet_names(&owned);

    let mut types = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#,
    );
    let mut book_sheets = String::new();
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    let mut parts = Vec::new();
    for (i, (sheet, name)) in owned.iter().zip(&names).enumerate() {
        let n = i + 1;
        types.push_str(&format!(
            r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        ));
        book_sheets.push_str(&format!(
            r#"<sheet name="{}" sheetId="{n}" r:id="rId{n}"/>"#,
            xml(name)
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{n}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
        parts.push((format!("xl/worksheets/sheet{n}.xml"), worksheet(sheet)));
    }
    types.push_str("</Types>");
    let styles_id = owned.len() + 1;
    rels.push_str(&format!(
        r#"<Relationship Id="rId{styles_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#
    ));
    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{book_sheets}</sheets><calcPr calcId="0" fullCalcOnLoad="1"/></workbook>"#
    );
    let mut all = vec![
        ("[Content_Types].xml".to_string(), types),
        (
            "_rels/.rels".to_string(),
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#
                .to_string(),
        ),
        ("docProps/core.xml".to_string(), core_props(title)),
        ("xl/workbook.xml".to_string(), workbook),
        ("xl/_rels/workbook.xml.rels".to_string(), rels),
        ("xl/styles.xml".to_string(), STYLES.to_string()),
    ];
    all.extend(parts);
    package(&all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_in_brazilian_and_english_forms() {
        assert_eq!(number("1.234,56"), Some(1234.56));
        assert_eq!(number("1,234.56"), Some(1234.56));
        assert_eq!(number("1200,50"), Some(1200.5));
        assert_eq!(number("2.5"), Some(2.5));
        assert_eq!(number("1.234.567"), Some(1234567.0));
        assert_eq!(number("-7"), Some(-7.0));
        assert_eq!(number("0,5"), Some(0.5));
        // Codes and phone-like values stay text.
        assert_eq!(number("007"), None);
        assert_eq!(number("12345678901234567"), None);
        assert_eq!(number("abc"), None);
        assert_eq!(number("1."), None);
    }

    #[test]
    fn cells_get_types_and_formats() {
        assert_eq!(cell("12%"), Cell::Number(0.12, PERCENT));
        assert_eq!(cell("R$ 1.200,00"), Cell::Number(1200.0, CURRENCY));
        assert_eq!(cell("42"), Cell::Number(42.0, 0));
        assert_eq!(cell("Norte"), Cell::Text("Norte".into()));
        assert_eq!(cell("=SOMA(B2:B5)"), Cell::Formula("SUM(B2:B5)".into()));
    }

    #[test]
    fn portuguese_formulas_become_file_formulas() {
        assert_eq!(
            formula("=SE(A1>10;\"alto; SE\";\"baixo\")"),
            "IF(A1>10,\"alto; SE\",\"baixo\")"
        );
        assert_eq!(
            formula("=MÉDIA(A1:A3)+máximo(B1;B2)"),
            "AVERAGE(A1:A3)+MAX(B1,B2)"
        );
        // A cell reference named like a function is not a call.
        assert_eq!(formula("=SE1+E2"), "SE1+E2");
    }

    #[test]
    fn columns_and_sheet_names_follow_excel_rules() {
        assert_eq!(column(0), "A");
        assert_eq!(column(25), "Z");
        assert_eq!(column(26), "AA");
        assert_eq!(column(701), "ZZ");
        assert_eq!(column(702), "AAA");
        let s = |n: &str| Sheet {
            name: n.into(),
            rows: vec![vec!["x".into()]],
        };
        let names = sheet_names(&[s("Vendas/2026"), s("vendas2026"), s(""), s(&"x".repeat(40))]);
        assert_eq!(names[0], "Vendas2026");
        assert_eq!(names[1], "vendas2026 (2)");
        assert_eq!(names[2], "Planilha3");
        assert_eq!(names[3].chars().count(), 31);
    }

    #[test]
    fn each_table_becomes_a_sheet_named_by_its_heading() {
        let blocks = crate::markdown::parse(
            "## Janeiro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n## Fevereiro\n\n| a |\n|---|\n| 3 |\n",
        );
        let sheets = sheets_from_blocks(&blocks);
        assert_eq!(sheets.len(), 2);
        assert_eq!(sheets[0].name, "Janeiro");
        assert_eq!(
            sheets[1].rows,
            vec![vec!["a".to_string()], vec!["3".to_string()]]
        );
    }
}
