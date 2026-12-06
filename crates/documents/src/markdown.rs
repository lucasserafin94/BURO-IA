//! The small part of Markdown that documents need: headings, paragraphs,
//! bullet and numbered lists, tables, quotes, code blocks, rules and page
//! breaks, with **bold**, *italic* and `code` inside a line. Models write
//! this reliably, and every format renders the same blocks.

/// A piece of a line with one style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

impl Run {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
            code: false,
        }
    }
}

/// One block of the document, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// `#` is 1, `######` is 6.
    Heading(u8, Vec<Run>),
    Paragraph(Vec<Run>),
    /// An item of a list. `depth` 0 is the outer list; `number` is set for
    /// numbered lists. `list` tells consecutive lists apart (a numbered list
    /// after a paragraph starts again at 1).
    Item {
        depth: u8,
        number: Option<u32>,
        list: u32,
        runs: Vec<Run>,
    },
    /// Rows of cells; the first row is the header.
    Table(Vec<Vec<Vec<Run>>>),
    Quote(Vec<Run>),
    Code(String),
    Rule,
    /// `\pagebreak`, `<!-- pagebreak -->` or `---pagebreak---`.
    PageBreak,
}

/// Text of the runs without styles.
pub fn plain_text(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

fn heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &line[hashes..];
    if rest.is_empty() {
        return Some((hashes as u8, ""));
    }
    rest.strip_prefix(' ')
        .map(|t| (hashes as u8, t.trim().trim_end_matches('#').trim_end()))
}

/// `- x`, `* x`, `+ x` → the text; `1. x`, `1) x` → number and text.
fn list_item(line: &str) -> Option<(Option<u32>, &str)> {
    for m in ["- ", "* ", "+ ", "• "] {
        if let Some(t) = line.strip_prefix(m) {
            return Some((None, t));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let t = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))?;
    line[..digits].parse().ok().map(|n| (Some(n), t))
}

fn is_rule(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3
        && (t.chars().all(|c| c == '-')
            || t.chars().all(|c| c == '*')
            || t.chars().all(|c| c == '_'))
}

fn is_page_break(line: &str) -> bool {
    let t = line.trim().to_ascii_lowercase();
    matches!(
        t.as_str(),
        "\\pagebreak" | "\\newpage" | "<!-- pagebreak -->" | "---pagebreak---"
    )
}

fn table_cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cur.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

fn is_table_separator(line: &str) -> bool {
    let t = line.trim();
    t.contains('-')
        && t.contains('|')
        && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Parses `text` into blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut list_id = 0u32;
    let mut in_list = false;
    let mut i = 0;

    let flush = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            let joined = para.join(" ");
            blocks.push(Block::Paragraph(inline(joined.trim())));
            para.clear();
        }
    };

    while i < lines.len() {
        let raw = lines[i].trim_end();
        let line = raw.trim_start();
        let indent = raw.len() - line.len();

        if line.is_empty() {
            flush(&mut para, &mut blocks);
            // A blank line between items keeps the same list.
            let next_is_item = lines
                .get(i + 1)
                .is_some_and(|n| list_item(n.trim_start()).is_some());
            if !next_is_item {
                in_list = false;
            }
            i += 1;
            continue;
        }
        if let Some(fence) = ["```", "~~~"].iter().find(|f| line.starts_with(**f)) {
            flush(&mut para, &mut blocks);
            in_list = false;
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i].trim_end());
                i += 1;
            }
            blocks.push(Block::Code(code.join("\n")));
            i += 1;
            continue;
        }
        if is_page_break(line) {
            flush(&mut para, &mut blocks);
            in_list = false;
            blocks.push(Block::PageBreak);
            i += 1;
            continue;
        }
        if let Some((level, t)) = heading(line) {
            flush(&mut para, &mut blocks);
            in_list = false;
            blocks.push(Block::Heading(level, inline(t)));
            i += 1;
            continue;
        }
        if is_rule(line) {
            flush(&mut para, &mut blocks);
            in_list = false;
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if line.starts_with('|') && lines.get(i + 1).is_some_and(|n| is_table_separator(n)) {
            flush(&mut para, &mut blocks);
            in_list = false;
            let mut rows = vec![table_cells(line)];
            i += 2;
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(table_cells(lines[i]));
                i += 1;
            }
            let width = rows.iter().map(Vec::len).max().unwrap_or(0);
            let rows = rows
                .into_iter()
                .map(|mut r| {
                    r.resize(width, String::new());
                    r.iter().map(|c| inline(c)).collect()
                })
                .collect();
            blocks.push(Block::Table(rows));
            continue;
        }
        if let Some(q) = line.strip_prefix('>') {
            flush(&mut para, &mut blocks);
            in_list = false;
            let mut quote = vec![q.trim()];
            i += 1;
            while let Some(q) = lines.get(i).and_then(|l| l.trim_start().strip_prefix('>')) {
                quote.push(q.trim());
                i += 1;
            }
            blocks.push(Block::Quote(inline(&quote.join(" "))));
            continue;
        }
        if let Some((number, t)) = list_item(line) {
            flush(&mut para, &mut blocks);
            let depth = (indent / 2).min(2) as u8;
            // Bullets after a numbered list (or the reverse) are a new list.
            let switched = depth == 0
                && blocks
                    .iter()
                    .rev()
                    .take_while(|b| matches!(b, Block::Item { .. }))
                    .find_map(|b| match b {
                        Block::Item {
                            depth: 0,
                            number: n,
                            ..
                        } => Some(n.is_some()),
                        _ => None,
                    })
                    .is_some_and(|was_numbered| was_numbered != number.is_some());
            if !in_list || switched {
                list_id += 1;
                in_list = true;
            }
            blocks.push(Block::Item {
                depth,
                number,
                list: list_id,
                runs: inline(t.trim()),
            });
            i += 1;
            continue;
        }
        // A wrapped line of a list item continues it.
        if in_list && indent > 0 && para.is_empty() {
            if let Some(Block::Item { runs, .. }) = blocks.last_mut() {
                runs.push(Run::plain(" "));
                runs.extend(inline(line));
                i += 1;
                continue;
            }
        }
        in_list = false;
        para.push(line);
        i += 1;
    }
    flush(&mut para, &mut blocks);
    blocks
}

/// Splits a line into styled runs: `**bold**`, `__bold__`, `*italic*`,
/// `_italic_`, `` `code` ``. `[text](url)` keeps the text and the address.
pub fn inline(text: &str) -> Vec<Run> {
    let chars: Vec<char> = text.chars().collect();
    let mut runs: Vec<Run> = Vec::new();
    let mut cur = String::new();
    let (mut bold, mut italic) = (false, false);
    let mut i = 0;

    let push = |runs: &mut Vec<Run>, cur: &mut String, bold: bool, italic: bool, code: bool| {
        if cur.is_empty() {
            return;
        }
        let text = std::mem::take(cur);
        match runs.last_mut() {
            Some(last) if last.bold == bold && last.italic == italic && last.code == code => {
                last.text.push_str(&text);
            }
            _ => runs.push(Run {
                text,
                bold,
                italic,
                code,
            }),
        }
    };
    let closes = |from: usize, marker: &[char]| -> bool {
        (from..chars.len()).any(|j| chars[j..].starts_with(marker))
    };

    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() && "*_`[]\\|#".contains(chars[i + 1]) {
            cur.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' {
            if let Some(end) = (i + 1..chars.len()).find(|j| chars[*j] == '`') {
                push(&mut runs, &mut cur, bold, italic, false);
                cur.extend(&chars[i + 1..end]);
                push(&mut runs, &mut cur, bold, italic, true);
                i = end + 1;
                continue;
            }
        }
        let double = i + 1 < chars.len() && chars[i + 1] == c;
        if (c == '*' || c == '_') && double {
            let marker = [c, c];
            if bold || closes(i + 2, &marker) {
                push(&mut runs, &mut cur, bold, italic, false);
                bold = !bold;
                i += 2;
                continue;
            }
        }
        if c == '*'
            || (c == '_' && (i == 0 || !chars[i - 1].is_alphanumeric()))
            || (c == '_' && italic)
        {
            let opening = !italic;
            let next_ok = chars.get(i + 1).is_some_and(|n| !n.is_whitespace());
            if (opening && next_ok && closes(i + 1, &[c])) || (!opening) {
                push(&mut runs, &mut cur, bold, italic, false);
                italic = !italic;
                i += 1;
                continue;
            }
        }
        if c == '[' {
            if let Some(mid) = (i + 1..chars.len()).find(|j| chars[*j] == ']') {
                if chars.get(mid + 1) == Some(&'(') {
                    if let Some(end) = (mid + 2..chars.len()).find(|j| chars[*j] == ')') {
                        let label: String = chars[i + 1..mid].iter().collect();
                        let url: String = chars[mid + 2..end].iter().collect();
                        cur.push_str(&label);
                        if !url.is_empty() && url != label {
                            cur.push_str(&format!(" ({url})"));
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        cur.push(c);
        i += 1;
    }
    push(&mut runs, &mut cur, bold, italic, false);
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_come_out_in_order() {
        let md = "# Relatório\n\nPrimeiro parágrafo\ncontinua aqui.\n\n- um\n- dois\n  - dentro\n\n1. a\n2. b\n\n| Nome | Valor |\n|---|---:|\n| A | 10 |\n| B | 20 |\n\n> citação\n\n```\nlet x = 1;\n```\n\n---\n\\pagebreak\n";
        let b = parse(md);
        assert!(matches!(&b[0], Block::Heading(1, r) if plain_text(r) == "Relatório"));
        assert!(
            matches!(&b[1], Block::Paragraph(r) if plain_text(r) == "Primeiro parágrafo continua aqui.")
        );
        assert!(matches!(
            &b[2],
            Block::Item {
                depth: 0,
                number: None,
                list: 1,
                ..
            }
        ));
        assert!(matches!(&b[4], Block::Item { depth: 1, .. }));
        assert!(matches!(
            &b[5],
            Block::Item {
                number: Some(1),
                list: 2,
                ..
            }
        ));
        let Block::Table(rows) = &b[7] else {
            panic!("table: {:?}", b[7]);
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(plain_text(&rows[2][1]), "20");
        assert!(matches!(&b[8], Block::Quote(_)));
        assert_eq!(b[9], Block::Code("let x = 1;".into()));
        assert_eq!(b[10], Block::Rule);
        assert_eq!(b[11], Block::PageBreak);
        assert_eq!(b.len(), 12);
    }

    #[test]
    fn bold_italic_code_and_links() {
        let r = inline("um **forte** e *leve* com `x` e [site](https://a.b) snake_case_name");
        assert!(r.iter().any(|r| r.bold && r.text == "forte"));
        assert!(r.iter().any(|r| r.italic && r.text == "leve"));
        assert!(r.iter().any(|r| r.code && r.text == "x"));
        let all = plain_text(&r);
        assert!(all.contains("site (https://a.b)"), "{all}");
        assert!(all.contains("snake_case_name"), "{all}");
    }

    #[test]
    fn a_lone_star_is_text() {
        assert_eq!(plain_text(&inline("5 * 3 = 15")), "5 * 3 = 15");
        assert_eq!(plain_text(&inline("preço: 10*")), "preço: 10*");
    }
}
