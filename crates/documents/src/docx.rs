//! Word (`.docx`): WordprocessingML with real heading styles (so Word's
//! navigation pane and table of contents work), bullet and numbered lists,
//! tables with a header row, quotes and code.

use crate::markdown::{Block, Run};
use crate::{core_props, package, xml, DocError};

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#;

const DOC_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn styles() -> String {
    let heading = |n: u8, size: u32, color: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="Heading{n}"><w:name w:val="heading {n}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{}" w:after="80"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:color w:val="{color}"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:style>"#,
            if n == 1 { 360 } else { 240 },
            n - 1
        )
    };
    let mut s = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="pt-BR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="276" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="240"/></w:pPr><w:rPr><w:b/><w:color w:val="1F3864"/><w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr></w:style>"#
    );
    for (n, size, color) in [
        (1, 36, "1F3864"),
        (2, 30, "2F5496"),
        (3, 26, "2F5496"),
        (4, 24, "404040"),
        (5, 22, "404040"),
        (6, 22, "595959"),
    ] {
        s.push_str(&heading(n, size, color));
    }
    s.push_str(r#"<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="60"/><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Quote"><w:name w:val="Quote"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:pBdr><w:left w:val="single" w:sz="18" w:space="8" w:color="A6A6A6"/></w:pBdr><w:ind w:left="567"/></w:pPr><w:rPr><w:i/><w:color w:val="404040"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Code"><w:name w:val="Code"/><w:basedOn w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="19"/></w:rPr></w:style><w:style w:type="character" w:styleId="CodeChar"><w:name w:val="Code Char"/><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/></w:rPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:left w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:right w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="BFBFBF"/></w:tblBorders><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>"#);
    s
}

fn level(ilvl: u8, numbered: bool) -> String {
    let left = 720 * (ilvl as u32 + 1);
    if numbered {
        let fmt = ["decimal", "lowerLetter", "lowerRoman"][ilvl as usize % 3];
        format!(
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="%{}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#,
            ilvl + 1
        )
    } else {
        let bullet = ["•", "◦", "▪"][ilvl as usize % 3];
        format!(
            r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{bullet}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        )
    }
}

/// Bullets use list 1; each numbered list gets its own `w:num` so it starts
/// again at 1.
fn numbering(numbered_lists: &[u32]) -> String {
    let mut s = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>"#
    );
    for l in 0..3 {
        s.push_str(&level(l, false));
    }
    s.push_str(r#"</w:abstractNum><w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#);
    for l in 0..3 {
        s.push_str(&level(l, true));
    }
    s.push_str(r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>"#);
    for (i, _) in numbered_lists.iter().enumerate() {
        s.push_str(&format!(
            r#"<w:num w:numId="{}"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="1"/></w:lvlOverride></w:num>"#,
            i + 2
        ));
    }
    s.push_str("</w:numbering>");
    s
}

fn runs(rs: &[Run], force_bold: bool) -> String {
    let mut s = String::new();
    for r in rs {
        let mut props = String::new();
        if r.code {
            props.push_str(r#"<w:rStyle w:val="CodeChar"/>"#);
        }
        if r.bold || force_bold {
            props.push_str("<w:b/>");
        }
        if r.italic {
            props.push_str("<w:i/>");
        }
        let rpr = if props.is_empty() {
            String::new()
        } else {
            format!("<w:rPr>{props}</w:rPr>")
        };
        s.push_str(&format!(
            r#"<w:r>{rpr}<w:t xml:space="preserve">{}</w:t></w:r>"#,
            xml(&r.text)
        ));
    }
    s
}

fn paragraph(style: Option<&str>, extra_ppr: &str, body: &str) -> String {
    let style = style
        .map(|s| format!(r#"<w:pStyle w:val="{s}"/>"#))
        .unwrap_or_default();
    let ppr = format!("{style}{extra_ppr}");
    if ppr.is_empty() {
        format!("<w:p>{body}</w:p>")
    } else {
        format!("<w:p><w:pPr>{ppr}</w:pPr>{body}</w:p>")
    }
}

/// Usable page width in twentieths of a point (A4 with 2.5 cm margins).
const TEXT_WIDTH: u32 = 9638;

fn table(rows: &[Vec<Vec<Run>>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let w = TEXT_WIDTH / cols as u32;
    let mut s = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="{TEXT_WIDTH}" w:type="dxa"/><w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="0" w:noVBand="1"/></w:tblPr><w:tblGrid>"#
    );
    for _ in 0..cols {
        s.push_str(&format!(r#"<w:gridCol w:w="{w}"/>"#));
    }
    s.push_str("</w:tblGrid>");
    for (i, row) in rows.iter().enumerate() {
        let header = i == 0;
        s.push_str("<w:tr>");
        if header {
            s.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for c in 0..cols {
            let cell = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
            let shade = if header {
                r#"<w:shd w:val="clear" w:color="auto" w:fill="D9E2F3"/>"#
            } else {
                ""
            };
            s.push_str(&format!(
                r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>{shade}</w:tcPr>{}</w:tc>"#,
                paragraph(None, r#"<w:spacing w:after="0"/>"#, &runs(cell, header))
            ));
        }
        s.push_str("</w:tr>");
    }
    s.push_str("</w:tbl>");
    // Word needs a paragraph between two tables (and after the last one).
    s.push_str(&paragraph(None, r#"<w:spacing w:after="0"/>"#, ""));
    s
}

pub fn write(blocks: &[Block], title: Option<&str>) -> Result<Vec<u8>, DocError> {
    let mut numbered: Vec<u32> = Vec::new();
    let mut body = String::new();
    for b in blocks {
        match b {
            Block::Heading(n, r) => {
                body.push_str(&paragraph(Some(&format!("Heading{n}")), "", &runs(r, false)));
            }
            Block::Paragraph(r) => body.push_str(&paragraph(None, "", &runs(r, false))),
            Block::Item {
                depth,
                number,
                list,
                runs: r,
            } => {
                let num_id = if number.is_some() {
                    let pos = match numbered.iter().position(|l| l == list) {
                        Some(p) => p,
                        None => {
                            numbered.push(*list);
                            numbered.len() - 1
                        }
                    };
                    pos + 2
                } else {
                    1
                };
                body.push_str(&paragraph(
                    Some("ListParagraph"),
                    &format!(
                        r#"<w:numPr><w:ilvl w:val="{depth}"/><w:numId w:val="{num_id}"/></w:numPr>"#
                    ),
                    &runs(r, false),
                ));
            }
            Block::Table(rows) => body.push_str(&table(rows)),
            Block::Quote(r) => body.push_str(&paragraph(Some("Quote"), "", &runs(r, false))),
            Block::Code(code) => {
                for line in code.split('\n') {
                    body.push_str(&paragraph(
                        Some("Code"),
                        "",
                        &runs(&[Run::plain(line)], false),
                    ));
                }
                body.push_str(&paragraph(None, r#"<w:spacing w:after="0"/>"#, ""));
            }
            Block::Rule => body.push_str(&paragraph(
                None,
                r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="BFBFBF"/></w:pBdr>"#,
                "",
            )),
            Block::PageBreak => body.push_str(r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#),
        }
    }
    if body.is_empty() {
        return Err(DocError::Empty("escreva o texto do documento"));
    }
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1417" w:right="1134" w:bottom="1417" w:left="1134" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let parts = vec![
        ("[Content_Types].xml".to_string(), CONTENT_TYPES.to_string()),
        ("_rels/.rels".to_string(), ROOT_RELS.to_string()),
        ("docProps/core.xml".to_string(), core_props(title)),
        (
            "word/_rels/document.xml.rels".to_string(),
            DOC_RELS.to_string(),
        ),
        ("word/document.xml".to_string(), document),
        ("word/styles.xml".to_string(), styles()),
        ("word/numbering.xml".to_string(), numbering(&numbered)),
    ];
    package(&parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn document_xml(md: &str) -> String {
        let bytes = write(&parse(md), Some("T")).unwrap_or_default();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("zip");
        let mut s = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").expect("doc"), &mut s)
            .expect("read");
        s
    }

    #[test]
    fn headings_lists_and_tables_use_word_structures() {
        let d = document_xml("# Título\n\n1. um\n2. dois\n\ntexto\n\n1. de novo\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(d.contains(r#"<w:pStyle w:val="Heading1"/>"#));
        // The second numbered list restarts with its own numbering.
        assert!(d.contains(r#"<w:numId w:val="2"/>"#));
        assert!(d.contains(r#"<w:numId w:val="3"/>"#));
        assert!(d.contains("<w:tblHeader/>"));
        assert!(d.contains("Título"));
    }

    #[test]
    fn special_characters_are_escaped() {
        let d = document_xml("A & B <c>");
        assert!(d.contains("A &amp; B &lt;c&gt;"));
    }
}
