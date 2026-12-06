//! PowerPoint (`.pptx`), 16:9. A lone `#` heading at the top becomes the
//! cover; then each heading of the next level starts a slide with its
//! bullets. Long slides continue on the next one ("(cont.)") instead of
//! running off the bottom, and each table gets a slide of its own (long
//! tables repeat the header on every slide).

use crate::markdown::{plain_text, Block, Run};
use crate::{core_props, package, xml, DocError};

const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const SLIDE_W: i64 = 12_192_000;
const SLIDE_H: i64 = 6_858_000;
const MARGIN: i64 = 609_600;
const DARK: &str = "1F3864";
const ACCENT: &str = "2F5496";
/// Most rough "lines" of text on one slide before it continues.
const MAX_LINES: usize = 11;
/// Characters in one line of body text.
const LINE_CHARS: usize = 85;
/// Rows of a table (besides the header) on one slide.
const TABLE_ROWS: usize = 10;
const MAX_SLIDES: usize = 300;

#[derive(Debug, Clone, PartialEq)]
enum Line {
    Bullet {
        depth: u8,
        number: Option<u32>,
        runs: Vec<Run>,
    },
    Text(Vec<Run>),
    Code(String),
}

impl Line {
    fn height(&self) -> usize {
        let chars = match self {
            Line::Bullet { runs, .. } | Line::Text(runs) => plain_text(runs).chars().count(),
            Line::Code(c) => c.chars().count(),
        };
        chars.div_ceil(LINE_CHARS).max(1)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Slide {
    Cover {
        title: String,
        subtitle: Vec<Run>,
    },
    Content {
        title: String,
        lines: Vec<Line>,
    },
    Table {
        title: String,
        rows: Vec<Vec<Vec<Run>>>,
    },
}

/// Groups the blocks into slides.
fn slides(blocks: &[Block], doc_title: Option<&str>) -> Vec<Slide> {
    let levels: Vec<u8> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Heading(l, _) => Some(*l),
            _ => None,
        })
        .collect();
    let h1s = levels.iter().filter(|l| **l == 1).count();
    let cover_first =
        matches!(blocks.first(), Some(Block::Heading(1, _))) && h1s == 1 && levels.len() > 1;
    let slide_level = if cover_first {
        levels.iter().copied().filter(|l| *l > 1).min().unwrap_or(2)
    } else {
        levels.iter().copied().min().unwrap_or(1)
    };

    let mut out: Vec<Slide> = Vec::new();
    let mut title = String::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut cover: Option<(String, Vec<Run>)> = None;
    let mut rest = blocks;

    if cover_first {
        if let Some(Block::Heading(_, r)) = blocks.first() {
            let mut subtitle = Vec::new();
            let mut used = 1;
            for b in &blocks[1..] {
                match b {
                    Block::Paragraph(p) => {
                        if !subtitle.is_empty() {
                            subtitle.push(Run::plain(" "));
                        }
                        subtitle.extend(p.iter().cloned());
                        used += 1;
                    }
                    _ => break,
                }
            }
            cover = Some((plain_text(r), subtitle));
            rest = &blocks[used..];
        }
    }
    if let Some((t, s)) = cover {
        out.push(Slide::Cover {
            title: t,
            subtitle: s,
        });
    }

    let flush = |out: &mut Vec<Slide>, title: &str, lines: &mut Vec<Line>| {
        if lines.is_empty() {
            return;
        }
        // Split a long slide into continuations.
        let mut page: Vec<Line> = Vec::new();
        let mut used = 0;
        let mut first = true;
        for l in lines.drain(..) {
            let h = l.height();
            if used + h > MAX_LINES && !page.is_empty() {
                out.push(Slide::Content {
                    title: if first {
                        title.to_string()
                    } else {
                        cont(title)
                    },
                    lines: std::mem::take(&mut page),
                });
                first = false;
                used = 0;
            }
            used += h;
            page.push(l);
        }
        out.push(Slide::Content {
            title: if first {
                title.to_string()
            } else {
                cont(title)
            },
            lines: page,
        });
    };

    for b in rest {
        match b {
            Block::Heading(l, r) if *l <= slide_level => {
                flush(&mut out, &title, &mut lines);
                title = plain_text(r);
            }
            Block::Heading(_, r) => {
                let mut runs = r.clone();
                runs.iter_mut().for_each(|r| r.bold = true);
                lines.push(Line::Text(runs));
            }
            Block::Paragraph(r) => lines.push(Line::Text(r.clone())),
            Block::Quote(r) => {
                let mut runs = r.clone();
                runs.iter_mut().for_each(|r| r.italic = true);
                lines.push(Line::Text(runs));
            }
            Block::Item {
                depth,
                number,
                runs,
                ..
            } => lines.push(Line::Bullet {
                depth: *depth,
                number: *number,
                runs: runs.clone(),
            }),
            Block::Code(c) => lines.extend(c.lines().map(|l| Line::Code(l.to_string()))),
            Block::Table(rows) => {
                flush(&mut out, &title, &mut lines);
                let (header, body) = rows
                    .split_first()
                    .map_or((None, &rows[..]), |(h, b)| (Some(h), b));
                let chunks: Vec<&[Vec<Vec<Run>>]> = if body.is_empty() {
                    vec![&[]]
                } else {
                    body.chunks(TABLE_ROWS).collect()
                };
                for (i, chunk) in chunks.iter().enumerate() {
                    let mut t = Vec::new();
                    if let Some(h) = header {
                        t.push(h.clone());
                    }
                    t.extend(chunk.iter().cloned());
                    out.push(Slide::Table {
                        title: if i == 0 { title.clone() } else { cont(&title) },
                        rows: t,
                    });
                }
            }
            Block::Rule | Block::PageBreak => {
                flush(&mut out, &title, &mut lines);
            }
        }
    }
    flush(&mut out, &title, &mut lines);
    if out.is_empty() {
        if let Some(t) = doc_title {
            out.push(Slide::Cover {
                title: t.to_string(),
                subtitle: vec![],
            });
        }
    }
    out.truncate(MAX_SLIDES);
    out
}

fn cont(title: &str) -> String {
    if title.is_empty() {
        String::new()
    } else {
        format!("{title} (cont.)")
    }
}

struct Ids(u32);
impl Ids {
    fn next(&mut self) -> u32 {
        self.0 += 1;
        self.0
    }
}

fn run(r: &Run, size: u32, color: &str, bold: bool) -> String {
    let font = if r.code {
        r#"<a:latin typeface="Consolas"/><a:cs typeface="Consolas"/>"#
    } else {
        ""
    };
    format!(
        r#"<a:r><a:rPr lang="pt-BR" sz="{size}" b="{}" i="{}" dirty="0"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill>{font}</a:rPr><a:t>{}</a:t></a:r>"#,
        u8::from(r.bold || bold),
        u8::from(r.italic),
        xml(&r.text)
    )
}

fn runs(rs: &[Run], size: u32, color: &str, bold: bool) -> String {
    rs.iter().map(|r| run(r, size, color, bold)).collect()
}

fn text_box(
    ids: &mut Ids,
    name: &str,
    at: (i64, i64, i64, i64),
    anchor: &str,
    paragraphs: &str,
) -> String {
    let (x, y, cx, cy) = at;
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="{name}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="{anchor}"><a:normAutofit/></a:bodyPr><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#,
        ids.next()
    )
}

fn rect(ids: &mut Ids, at: (i64, i64, i64, i64), color: &str) -> String {
    let (x, y, cx, cy) = at;
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="Faixa"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>"#,
        ids.next()
    )
}

fn title_shapes(ids: &mut Ids, title: &str) -> String {
    let mut s = rect(ids, (0, 0, SLIDE_W, 91_440), ACCENT);
    if !title.is_empty() {
        let p = format!("<a:p>{}</a:p>", run(&Run::plain(title), 3200, DARK, true));
        s.push_str(&text_box(
            ids,
            "Título",
            (MARGIN, 380_000, SLIDE_W - 2 * MARGIN, 900_000),
            "b",
            &p,
        ));
    }
    s
}

fn line(l: &Line) -> String {
    match l {
        Line::Bullet {
            depth,
            number,
            runs: r,
        } => {
            let mar = 342_900 + i64::from(*depth) * 457_200;
            let bullet = match number {
                Some(n) => format!(
                    r#"<a:buFont typeface="+mj-lt"/><a:buAutoNum type="arabicPeriod" startAt="{n}"/>"#
                ),
                None => r#"<a:buFont typeface="Arial"/><a:buChar char="•"/>"#.to_string(),
            };
            let size = if *depth == 0 { 2000 } else { 1800 };
            format!(
                r#"<a:p><a:pPr marL="{mar}" indent="-342900"><a:spcBef><a:spcPts val="600"/></a:spcBef>{bullet}</a:pPr>{}</a:p>"#,
                runs(r, size, "262626", false)
            )
        }
        Line::Text(r) => format!(
            r#"<a:p><a:pPr marL="0" indent="0"><a:spcBef><a:spcPts val="600"/></a:spcBef><a:buNone/></a:pPr>{}</a:p>"#,
            runs(r, 2000, "262626", false)
        ),
        Line::Code(c) => {
            let r = Run {
                text: c.clone(),
                bold: false,
                italic: false,
                code: true,
            };
            format!(
                r#"<a:p><a:pPr marL="0" indent="0"><a:buNone/></a:pPr>{}</a:p>"#,
                run(&r, 1400, "262626", false)
            )
        }
    }
}

fn table(ids: &mut Ids, rows: &[Vec<Vec<Run>>]) -> String {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let width = SLIDE_W - 2 * MARGIN;
    let col_w = width / cols as i64;
    let row_h: i64 = 370_840;
    let size = if cols > 6 { 1200 } else { 1400 };
    let mut grid = String::new();
    for _ in 0..cols {
        grid.push_str(&format!(r#"<a:gridCol w="{col_w}"/>"#));
    }
    let border = r#"<a:lnB w="12700"><a:solidFill><a:srgbClr val="BFBFBF"/></a:solidFill></a:lnB>"#;
    let mut trs = String::new();
    for (i, row) in rows.iter().enumerate() {
        let header = i == 0;
        trs.push_str(&format!(r#"<a:tr h="{row_h}">"#));
        for c in 0..cols {
            let cell = row.get(c).map(Vec::as_slice).unwrap_or(&[]);
            let (color, fill) = if header {
                (
                    "FFFFFF",
                    format!(r#"<a:solidFill><a:srgbClr val="{ACCENT}"/></a:solidFill>"#),
                )
            } else if i % 2 == 0 {
                (
                    "262626",
                    r#"<a:solidFill><a:srgbClr val="EEF2F8"/></a:solidFill>"#.to_string(),
                )
            } else {
                (
                    "262626",
                    r#"<a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill>"#.to_string(),
                )
            };
            let body = if cell.is_empty() {
                format!(r#"<a:p><a:endParaRPr lang="pt-BR" sz="{size}" dirty="0"/></a:p>"#)
            } else {
                format!("<a:p>{}</a:p>", runs(cell, size, color, header))
            };
            trs.push_str(&format!(
                r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{body}</a:txBody><a:tcPr marL="91440" marR="91440" marT="45720" marB="45720" anchor="ctr">{border}{fill}</a:tcPr></a:tc>"#
            ));
        }
        trs.push_str("</a:tr>");
    }
    let height = row_h * rows.len() as i64;
    format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{}" name="Tabela"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{MARGIN}" y="1500000"/><a:ext cx="{width}" cy="{height}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1" bandRow="1"/><a:tblGrid>{grid}</a:tblGrid>{trs}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
        ids.next()
    )
}

const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;

fn slide_xml(slide: &Slide, number: usize) -> String {
    let mut ids = Ids(1);
    let mut shapes = String::new();
    match slide {
        Slide::Cover { title, subtitle } => {
            shapes.push_str(&rect(&mut ids, (0, 0, SLIDE_W, SLIDE_H), DARK));
            shapes.push_str(&rect(
                &mut ids,
                (MARGIN, 3_700_000, 1_828_800, 54_864),
                "8EA9DB",
            ));
            let t = format!(
                "<a:p>{}</a:p>",
                run(&Run::plain(title), 4400, "FFFFFF", true)
            );
            shapes.push_str(&text_box(
                &mut ids,
                "Título",
                (MARGIN, 1_600_000, SLIDE_W - 2 * MARGIN, 2_000_000),
                "b",
                &t,
            ));
            if !subtitle.is_empty() {
                let s = format!("<a:p>{}</a:p>", runs(subtitle, 2200, "D9E2F3", false));
                shapes.push_str(&text_box(
                    &mut ids,
                    "Subtítulo",
                    (MARGIN, 3_900_000, SLIDE_W - 2 * MARGIN, 1_400_000),
                    "t",
                    &s,
                ));
            }
        }
        Slide::Content { title, lines } => {
            shapes.push_str(&title_shapes(&mut ids, title));
            let body: String = lines.iter().map(line).collect();
            shapes.push_str(&text_box(
                &mut ids,
                "Conteúdo",
                (
                    MARGIN,
                    1_500_000,
                    SLIDE_W - 2 * MARGIN,
                    SLIDE_H - 1_500_000 - 700_000,
                ),
                "t",
                &body,
            ));
        }
        Slide::Table { title, rows } => {
            shapes.push_str(&title_shapes(&mut ids, title));
            shapes.push_str(&table(&mut ids, rows));
        }
    }
    if !matches!(slide, Slide::Cover { .. }) {
        let n = format!(
            r#"<a:p><a:pPr algn="r"/>{}</a:p>"#,
            run(&Run::plain(number.to_string()), 1200, "8C8C8C", false)
        );
        shapes.push_str(&text_box(
            &mut ids,
            "Número",
            (
                SLIDE_W - MARGIN - 914_400,
                SLIDE_H - 500_000,
                914_400,
                300_000,
            ),
            "ctr",
            &n,
        ));
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld {NS}><p:cSld><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
    )
}

fn theme() -> String {
    let solid = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = |w: u32| {
        format!(r#"<a:ln w="{w}"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#)
    };
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="BURO"><a:themeElements><a:clrScheme name="BURO"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="{DARK}"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="{ACCENT}"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme><a:fontScheme name="BURO"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="BURO"><a:fillStyleLst>{solid}{solid}{solid}</a:fillStyleLst><a:lnStyleLst>{}{}{}</a:lnStyleLst><a:effectStyleLst>{effect}{effect}{effect}</a:effectStyleLst><a:bgFillStyleLst>{solid}{solid}{solid}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        line(6350),
        line(12700),
        line(19050)
    )
}

fn master() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldMaster {NS}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
    )
}

fn layout() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="Em branco"><p:spTree>{GROUP}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
    )
}

fn rels(items: &[(&str, &str)]) -> String {
    let mut s = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    for (i, (kind, target)) in items.iter().enumerate() {
        let ns = if *kind == "core-properties" {
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata"
        } else {
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
        };
        s.push_str(&format!(
            r#"<Relationship Id="rId{}" Type="{ns}/{kind}" Target="{target}"/>"#,
            i + 1
        ));
    }
    s.push_str("</Relationships>");
    s
}

pub fn write(blocks: &[Block], title: Option<&str>) -> Result<Vec<u8>, DocError> {
    let slides = slides(blocks, title);
    if slides.is_empty() {
        return Err(DocError::Empty(
            "escreva os slides (um título com ## e os tópicos)",
        ));
    }
    let ct = |part: &str, kind: &str| {
        format!(
            r#"<Override PartName="/ppt/{part}" ContentType="application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml"/>"#
        )
    };
    let mut types = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/><Override PartName="/ppt/tableStyles.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml"/>"#,
    );
    types.push_str(&ct("presentation.xml", "presentation.main"));
    types.push_str(&ct("presProps.xml", "presProps"));
    types.push_str(&ct("viewProps.xml", "viewProps"));
    types.push_str(&ct("slideMasters/slideMaster1.xml", "slideMaster"));
    types.push_str(&ct("slideLayouts/slideLayout1.xml", "slideLayout"));

    let mut parts = Vec::new();
    let mut pres_rels: Vec<(&str, String)> = vec![
        ("slideMaster", "slideMasters/slideMaster1.xml".into()),
        ("theme", "theme/theme1.xml".into()),
        ("presProps", "presProps.xml".into()),
        ("viewProps", "viewProps.xml".into()),
        ("tableStyles", "tableStyles.xml".into()),
    ];
    let mut ids = String::new();
    for (i, s) in slides.iter().enumerate() {
        let n = i + 1;
        types.push_str(&ct(&format!("slides/slide{n}.xml"), "slide"));
        parts.push((format!("ppt/slides/slide{n}.xml"), slide_xml(s, n)));
        parts.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            rels(&[("slideLayout", "../slideLayouts/slideLayout1.xml")]),
        ));
        pres_rels.push(("slide", format!("slides/slide{n}.xml")));
        ids.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            255 + n,
            5 + n
        ));
    }
    types.push_str("</Types>");
    let presentation = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation {NS} saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{SLIDE_W}" cy="{SLIDE_H}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
    );
    let pres_rels: Vec<(&str, &str)> = pres_rels.iter().map(|(k, t)| (*k, t.as_str())).collect();
    let mut all = vec![
        ("[Content_Types].xml".to_string(), types),
        (
            "_rels/.rels".to_string(),
            rels(&[
                ("officeDocument", "ppt/presentation.xml"),
                ("core-properties", "docProps/core.xml"),
            ]),
        ),
        ("docProps/core.xml".to_string(), core_props(title)),
        ("ppt/presentation.xml".to_string(), presentation),
        ("ppt/_rels/presentation.xml.rels".to_string(), rels(&pres_rels)),
        (
            "ppt/presProps.xml".to_string(),
            format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentationPr {NS}/>"#),
        ),
        (
            "ppt/viewProps.xml".to_string(),
            format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:viewPr {NS}><p:gridSpacing cx="76200" cy="76200"/></p:viewPr>"#),
        ),
        (
            "ppt/tableStyles.xml".to_string(),
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<a:tblStyleLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" def="{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"/>"#
                .to_string(),
        ),
        ("ppt/theme/theme1.xml".to_string(), theme()),
        ("ppt/slideMasters/slideMaster1.xml".to_string(), master()),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels".to_string(),
            rels(&[
                ("slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("theme", "../theme/theme1.xml"),
            ]),
        ),
        ("ppt/slideLayouts/slideLayout1.xml".to_string(), layout()),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".to_string(),
            rels(&[("slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
    ];
    all.extend(parts);
    package(&all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    #[test]
    fn a_lone_title_is_the_cover_and_sections_are_slides() {
        let s = slides(
            &parse("# Plano 2027\n\nEquipe de vendas\n\n## Metas\n\n- crescer\n- contratar\n\n## Riscos\n\n- prazo\n"),
            None,
        );
        assert_eq!(s.len(), 3);
        assert!(matches!(&s[0], Slide::Cover { title, .. } if title == "Plano 2027"));
        assert!(
            matches!(&s[1], Slide::Content { title, lines } if title == "Metas" && lines.len() == 2)
        );
    }

    #[test]
    fn long_slides_and_tables_continue() {
        let mut md = String::from("## Lista\n\n");
        for i in 0..30 {
            md.push_str(&format!("- item {i}\n"));
        }
        md.push_str("\n## Dados\n\n| a | b |\n|---|---|\n");
        for i in 0..25 {
            md.push_str(&format!("| {i} | x |\n"));
        }
        let s = slides(&parse(&md), None);
        let titles: Vec<String> = s
            .iter()
            .map(|s| match s {
                Slide::Content { title, .. } | Slide::Table { title, .. } => title.clone(),
                Slide::Cover { title, .. } => title.clone(),
            })
            .collect();
        assert_eq!(titles.iter().filter(|t| t.starts_with("Lista")).count(), 3);
        assert_eq!(titles.iter().filter(|t| t.starts_with("Dados")).count(), 3);
        let Slide::Table { rows, .. } = &s[4] else {
            panic!("table slide");
        };
        // The header repeats on the continuation.
        assert_eq!(plain_text(&rows[0][0]), "a");
    }
}
