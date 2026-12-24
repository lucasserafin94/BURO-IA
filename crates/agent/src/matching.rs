//! Finding the text a model asks to change. Small models copy a passage
//! almost right: spaces at the end of a line, one level of indentation, the
//! line numbers `fs_read` shows. Each way of looking is tried in turn, and
//! only one that finds exactly one place is used; nothing here guesses.
//! When there is none, the model gets the most similar passages back.

use std::ops::Range;

/// One replacement asked by the model.
#[derive(Debug, Clone, Default)]
pub(crate) struct Edit {
    pub old: String,
    pub new: String,
    /// Every place, not only one.
    pub all: bool,
    /// Which one, when `old` is in several places: the one nearest this line.
    pub near_line: Option<usize>,
}

/// How the text was found, for the card and the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    Exact,
    /// Ignoring spaces at the end of lines.
    TrailingSpace,
    /// With another indentation: `new` was given the file's.
    Indentation,
}

/// Where an edit changed the number of lines: the line (of the text before
/// it) of each place, and how many lines more or fewer it has.
pub(crate) type Moved = Vec<(usize, isize)>;

/// Where line `n` is after an edit that moved lines at `places`.
pub(crate) fn after_move(n: usize, places: &[(usize, isize)]) -> usize {
    let by: isize = places
        .iter()
        .filter(|(line, _)| *line < n)
        .map(|(_, by)| by)
        .sum();
    n.saturating_add_signed(by)
}

/// `text` with the edit made.
pub(crate) fn apply(
    text: &str,
    edit: &Edit,
    strict_indent: bool,
) -> Result<(String, Found), String> {
    apply_at(text, edit, strict_indent).map(|(text, found, _)| (text, found))
}

/// [`apply`], and the lines it moved.
pub(crate) fn apply_at(
    text: &str,
    edit: &Edit,
    strict_indent: bool,
) -> Result<(String, Found, Moved), String> {
    let doc = Doc::new(text);
    let old = edit.old.replace("\r\n", "\n");
    let new = edit.new.replace("\r\n", "\n");
    if old.is_empty() {
        return Err("parâmetro obrigatório ausente: old_text".into());
    }
    if let Some(r) = doc.try_all(&old, &new, edit, strict_indent)? {
        return Ok(r);
    }
    // Copied from `fs_read` with its line numbers.
    if let Some(bare) = without_numbers(&old) {
        let new = strip_numbers(&new);
        if let Some(r) = doc.try_all(&bare, &new, edit, strict_indent)? {
            return Ok(r);
        }
    }
    let similar = closest(&doc, without_numbers(&old).as_deref().unwrap_or(&old));
    Err(if similar.is_empty() {
        "old_text não foi encontrado no arquivo: leia o arquivo de novo e copie o trecho \
         exatamente como está"
            .into()
    } else {
        format!(
            "old_text não foi encontrado no arquivo; nada foi alterado. O mais parecido \
             (número da linha antes do texto):\n{similar}"
        )
    })
}

/// A text with `\n` line ends, and the way back to the original.
struct Doc<'a> {
    original: &'a str,
    text: String,
    /// Where in `text` the lines ending in `\r\n` end.
    crlf: Vec<usize>,
    /// Lines of `text`, without their ends.
    lines: Vec<Range<usize>>,
}

impl<'a> Doc<'a> {
    fn new(original: &'a str) -> Self {
        let mut text = String::with_capacity(original.len());
        let mut crlf = Vec::new();
        let mut lines = Vec::new();
        for l in original.split_inclusive('\n') {
            let start = text.len();
            let body = match l.strip_suffix("\r\n") {
                Some(b) => {
                    crlf.push(start + b.len());
                    b
                }
                None => l.strip_suffix('\n').unwrap_or(l),
            };
            text.push_str(body);
            lines.push(start..text.len());
            if l.ends_with('\n') {
                text.push('\n');
            }
        }
        Self {
            original,
            text,
            crlf,
            lines,
        }
    }

    fn line(&self, i: usize) -> &str {
        &self.text[self.lines[i].clone()]
    }

    /// Line (from 1) of a place in `text`.
    fn line_at(&self, at: usize) -> usize {
        self.lines.partition_point(|l| l.end < at) + 1
    }

    fn original_at(&self, at: usize) -> usize {
        at + self.crlf.partition_point(|c| *c < at)
    }

    /// `new` with the line ends used where it goes.
    fn with_line_ends(&self, new: &str, range: &Range<usize>) -> String {
        let here = &self.original[self.original_at(range.start)..self.original_at(range.end)];
        let crlf = if here.contains('\n') {
            here.contains("\r\n")
        } else {
            self.crlf.len() * 2 > self.lines.len().saturating_sub(1)
        };
        if crlf {
            new.replace('\n', "\r\n")
        } else {
            new.to_string()
        }
    }

    fn replace(&self, places: &[(Range<usize>, String)]) -> String {
        let mut out = String::with_capacity(self.original.len());
        let mut from = 0;
        for (r, new) in places {
            out.push_str(&self.original[from..self.original_at(r.start)]);
            out.push_str(&self.with_line_ends(new, r));
            from = self.original_at(r.end);
        }
        out.push_str(&self.original[from..]);
        out
    }

    /// Each way of looking for `old`, in order. `None`: not found.
    fn try_all(
        &self,
        old: &str,
        new: &str,
        edit: &Edit,
        strict_indent: bool,
    ) -> Result<Option<(String, Found, Moved)>, String> {
        let done = |places: &[(Range<usize>, String)], found| {
            let moved = places
                .iter()
                .map(|(r, new)| {
                    let breaks = |s: &str| s.matches('\n').count() as isize;
                    (
                        self.line_at(r.start),
                        breaks(new) - breaks(&self.text[r.clone()]),
                    )
                })
                .collect();
            Ok(Some((self.replace(places), found, moved)))
        };
        let exact: Vec<_> = self
            .text
            .match_indices(old)
            .map(|(at, m)| (at..at + m.len(), new.to_string()))
            .collect();
        if !exact.is_empty() {
            let places = if edit.all {
                exact
            } else {
                vec![self.only_one(exact, edit)?]
            };
            return done(&places, Found::Exact);
        }
        let wanted = Wanted::new(old);
        let Some(wanted) = wanted else {
            return Ok(None);
        };
        let trailing = self.windows(&wanted, |file, old| {
            file.iter()
                .zip(old)
                .all(|(f, o)| f.trim_end() == o.trim_end())
                .then(|| new.to_string())
        });
        if !trailing.is_empty() {
            let place = self.only_one(trailing, edit)?;
            return done(&[place], Found::TrailingSpace);
        }
        let shifted = self.windows(&wanted, |file, old| {
            Shift::between(old, file, strict_indent).map(|s| s.apply(new))
        });
        if shifted.is_empty() {
            return Ok(None);
        }
        let (place, new) = self.only_one(shifted, edit)?;
        let new = new.ok_or(
            "o trecho existe com outra indentação, e new_text não acompanha a do arquivo: copie \
             old_text e new_text com a indentação exata do arquivo",
        )?;
        done(&[(place, new)], Found::Indentation)
    }

    /// Places where as many whole lines as `wanted` has pass `check`.
    fn windows<T>(
        &self,
        wanted: &Wanted,
        check: impl Fn(&[&str], &[&str]) -> Option<T>,
    ) -> Vec<(Range<usize>, T)> {
        let n = wanted.lines.len();
        let lines: Vec<&str> = (0..self.lines.len()).map(|i| self.line(i)).collect();
        lines
            .windows(n)
            .enumerate()
            .filter_map(|(i, w)| {
                // Most places fail on the first line with text.
                (w[wanted.anchor].trim() == wanted.lines[wanted.anchor].trim())
                    .then(|| check(w, &wanted.lines))
                    .flatten()
                    .map(|t| {
                        let mut end = self.lines[i + n - 1].end;
                        if wanted.ends_line && end < self.text.len() {
                            end += 1;
                        }
                        (self.lines[i].start..end, t)
                    })
            })
            .collect()
    }

    fn only_one<T>(
        &self,
        mut places: Vec<(Range<usize>, T)>,
        edit: &Edit,
    ) -> Result<(Range<usize>, T), String> {
        if places.len() > 1 {
            let at: Vec<usize> = places.iter().map(|p| self.line_at(p.0.start)).collect();
            if let Some(near) = edit.near_line {
                let nearest = at.iter().map(|l| l.abs_diff(near)).min();
                let mut best = (0..at.len()).filter(|i| Some(at[*i].abs_diff(near)) == nearest);
                if let (Some(i), None) = (best.next(), best.next()) {
                    return Ok(places.swap_remove(i));
                }
            }
            let shown: Vec<String> = at.iter().take(20).map(usize::to_string).collect();
            return Err(format!(
                "old_text aparece {} vezes (linhas {}{}); nada foi alterado: {}",
                at.len(),
                shown.join(", "),
                if at.len() > shown.len() { "…" } else { "" },
                if edit.all {
                    "para trocar todas, copie old_text exatamente como está no arquivo, com os \
                     mesmos espaços"
                } else {
                    "inclua mais linhas ao redor para ficar único, indique a certa com near_line, \
                     ou use replace_all para trocar todas"
                }
            ));
        }
        places
            .pop()
            .ok_or_else(|| "old_text não foi encontrado no arquivo".to_string())
    }
}

/// `old_text` as whole lines.
struct Wanted<'a> {
    lines: Vec<&'a str>,
    /// First line with text in it.
    anchor: usize,
    /// It ended with a line break, which is replaced too.
    ends_line: bool,
}

impl<'a> Wanted<'a> {
    fn new(old: &'a str) -> Option<Self> {
        let ends_line = old.ends_with('\n');
        let lines: Vec<&str> = old.strip_suffix('\n').unwrap_or(old).split('\n').collect();
        let anchor = lines.iter().position(|l| !l.trim().is_empty())?;
        Some(Self {
            lines,
            anchor,
            ends_line,
        })
    }
}

fn split_indent(line: &str) -> (&str, &str) {
    let text = line.trim_start_matches([' ', '\t']);
    line.split_at(line.len() - text.len())
}

/// The one difference between the indentation the model wrote and the
/// file's, the same on every line.
#[derive(Debug, PartialEq, Eq)]
enum Shift<'a> {
    /// The file has this much more.
    Add(&'a str),
    /// The model wrote this much more.
    Remove(&'a str),
    /// The model wrote this many spaces for each tab of the file.
    SpacesToTabs(usize),
    /// The model wrote a tab for each of this many spaces.
    TabsToSpaces(usize),
}

impl<'a> Shift<'a> {
    /// `strict`: indentation is part of the program (Python, YAML), so only
    /// adding or removing the same prefix counts, never another width.
    fn between(old: &[&'a str], file: &[&'a str], strict: bool) -> Option<Self> {
        let mut pairs = Vec::with_capacity(old.len());
        for (o, f) in old.iter().zip(file) {
            let ((oi, ot), (fi, ft)) = (split_indent(o), split_indent(f));
            if ot.trim_end() != ft.trim_end() {
                return None;
            }
            if !ot.trim_end().is_empty() {
                pairs.push((oi, fi));
            }
        }
        let (o, f) = *pairs.first()?;
        if let Some(extra) = f.strip_suffix(o).filter(|e| !e.is_empty()) {
            if pairs.iter().all(|(o, f)| f.strip_prefix(extra) == Some(*o)) {
                return Some(Shift::Add(extra));
            }
        }
        if let Some(extra) = o.strip_suffix(f).filter(|e| !e.is_empty()) {
            if pairs.iter().all(|(o, f)| o.strip_prefix(extra) == Some(*f)) {
                return Some(Shift::Remove(extra));
            }
        }
        if strict {
            return None;
        }
        let only = |s: &str, c: char| s.chars().all(|x| x == c);
        let width = |many: &str, few: &str| {
            (!few.is_empty() && many.len().is_multiple_of(few.len()))
                .then(|| many.len() / few.len())
                .filter(|w| (1..=8).contains(w))
        };
        if pairs.iter().all(|(o, f)| only(o, ' ') && only(f, '\t')) {
            let w = pairs.iter().find_map(|(o, f)| width(o, f))?;
            return pairs
                .iter()
                .all(|(o, f)| o.len() == f.len() * w)
                .then_some(Shift::SpacesToTabs(w));
        }
        if pairs.iter().all(|(o, f)| only(o, '\t') && only(f, ' ')) {
            let w = pairs.iter().find_map(|(o, f)| width(f, o))?;
            return pairs
                .iter()
                .all(|(o, f)| f.len() == o.len() * w)
                .then_some(Shift::TabsToSpaces(w));
        }
        None
    }

    /// `new` with the file's indentation. `None`: a line of it has less
    /// than what has to be removed.
    fn apply(&self, new: &str) -> Option<String> {
        let mut out = Vec::new();
        for l in new.split('\n') {
            if l.trim().is_empty() {
                out.push(l.to_string());
                continue;
            }
            let (indent, text) = split_indent(l);
            out.push(match self {
                Shift::Add(p) => format!("{p}{l}"),
                Shift::Remove(p) => l.strip_prefix(p)?.to_string(),
                Shift::SpacesToTabs(w) => {
                    let spaces = indent.chars().filter(|c| *c == ' ').count();
                    let tabs = indent.len() - spaces;
                    format!(
                        "{}{}{text}",
                        "\t".repeat(tabs + spaces / w),
                        " ".repeat(spaces % w)
                    )
                }
                Shift::TabsToSpaces(w) => {
                    format!("{}{text}", indent.replace('\t', &" ".repeat(*w)))
                }
            });
        }
        Some(out.join("\n"))
    }
}

/// `12<tab>text` → `(12, "text")`; `12` alone is an empty line.
pub(crate) fn numbered(line: &str) -> Option<(usize, &str)> {
    let l = line.trim_start_matches(' ');
    let digits = l.len() - l.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let n = l[..digits].parse().ok()?;
    match &l[digits..] {
        "" => Some((n, "")),
        rest => rest.strip_prefix('\t').map(|t| (n, t)),
    }
}

/// `text` without the numbers `fs_read` puts before each line, when every
/// line has one and they follow each other.
fn without_numbers(text: &str) -> Option<String> {
    let ends_line = text.ends_with('\n');
    let mut out = Vec::new();
    let mut last = None;
    for l in text.strip_suffix('\n').unwrap_or(text).split('\n') {
        let (n, t) = numbered(l)?;
        if last.is_some_and(|p| n != p + 1) {
            return None;
        }
        last = Some(n);
        out.push(t);
    }
    // A lone number is a number, not an empty line.
    if out.iter().all(|t| t.is_empty()) {
        return None;
    }
    Some(out.join("\n") + if ends_line { "\n" } else { "" })
}

/// The same for the new text: lines the model added may have no number.
fn strip_numbers(text: &str) -> String {
    text.split('\n')
        .map(|l| match numbered(l) {
            Some((_, t)) if l.contains('\t') => t,
            _ => l,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Lines of `old` and of the file compared when looking for what is similar.
const OLD_LINES: usize = 12;
const FILE_LINES: usize = 20_000;
/// Passages shown, and their size.
const SHOWN: usize = 2;
const SHOWN_LINES: usize = 20;
const SHOWN_CHARS: usize = 3_000;
/// Less alike than this (0 to 1) is noise.
const ALIKE: f32 = 0.45;

/// The passages of the file most like `old`, with line numbers.
fn closest(doc: &Doc, old: &str) -> String {
    let Some(wanted) = Wanted::new(old) else {
        return String::new();
    };
    let words = |l: &str| -> Vec<String> {
        let mut w: Vec<String> = l
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        w.sort_unstable();
        w.dedup();
        w
    };
    let alike = |a: &[String], b: &[String]| -> f32 {
        let common = a.iter().filter(|w| b.binary_search(w).is_ok()).count();
        let all = a.len() + b.len() - common;
        if all == 0 {
            0.0
        } else {
            common as f32 / all as f32
        }
    };
    let old_words: Vec<_> = wanted
        .lines
        .iter()
        .take(OLD_LINES)
        .map(|l| words(l))
        .collect();
    let file_words: Vec<_> = (0..doc.lines.len().min(FILE_LINES))
        .map(|i| words(doc.line(i)))
        .collect();
    let mut starts: Vec<(f32, usize)> = (0..file_words.len())
        .map(|i| {
            let score = old_words
                .iter()
                .zip(&file_words[i..])
                .map(|(o, f)| alike(o, f))
                .sum::<f32>();
            (score, i)
        })
        .filter(|(s, _)| *s > 0.0)
        .collect();
    starts.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    starts.truncate(12);
    let n = wanted.lines.len();
    let old_block: String = wanted
        .lines
        .iter()
        .take(SHOWN_LINES)
        .map(|l| l.trim())
        .collect::<Vec<_>>()
        .join("\n");
    let mut ranked: Vec<(f32, usize)> = starts
        .into_iter()
        .map(|(_, i)| {
            let block = (i..(i + n.min(SHOWN_LINES)).min(doc.lines.len()))
                .map(|k| doc.line(k).trim())
                .collect::<Vec<_>>()
                .join("\n");
            let ratio = similar::TextDiff::configure()
                .timeout(std::time::Duration::from_millis(100))
                .diff_chars(&clip(&old_block, 2_000), &clip(&block, 2_000))
                .ratio();
            (ratio, i)
        })
        .filter(|(r, _)| *r >= ALIKE)
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out = String::new();
    let mut shown: Vec<usize> = Vec::new();
    for (_, i) in ranked {
        if shown.len() == SHOWN {
            break;
        }
        if shown.iter().any(|s| s.abs_diff(i) < n) {
            continue;
        }
        shown.push(i);
        if shown.len() > 1 {
            out.push_str("…\n");
        }
        for k in i..(i + n.min(SHOWN_LINES)).min(doc.lines.len()) {
            if out.chars().count() > SHOWN_CHARS {
                out.push_str("…\n");
                break;
            }
            out.push_str(&format!("{}\t{}\n", k + 1, clip(doc.line(k), 500)));
        }
    }
    out.truncate(out.trim_end().len());
    out
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> Edit {
        Edit {
            old: old.into(),
            new: new.into(),
            ..Edit::default()
        }
    }

    #[test]
    fn table_of_matches() {
        use Found::*;
        // file, old, new, python or yaml, result
        let ok: &[(&str, &str, &str, bool, &str, Found)] = &[
            ("a b c", "b", "X", false, "a X c", Exact),
            // Line ends: the file's, of the place changed.
            ("a\r\nb\r\n", "a\nb", "x\ny", false, "x\r\ny\r\n", Exact),
            ("a\nb\n", "a\r\nb", "x\r\ny", false, "x\ny\n", Exact),
            (
                "a\r\nb\nc\nd\r\n",
                "b\nc",
                "1\n2",
                false,
                "a\r\n1\n2\nd\r\n",
                Exact,
            ),
            (
                "a\r\nb\nc\r\nd\r\n",
                "c\nd",
                "1\n2",
                false,
                "a\r\nb\n1\r\n2\r\n",
                Exact,
            ),
            ("a\r\nb\r\nc", "b", "1\n2", false, "a\r\n1\r\n2\r\nc", Exact),
            // Spaces at the end of lines, in the file or in the request.
            (
                "a  \nb\t\nc\n",
                "a\nb\n",
                "x\ny\n",
                false,
                "x\ny\nc\n",
                TrailingSpace,
            ),
            ("a\nb\nc", "a \nb ", "x", false, "x\nc", TrailingSpace),
            ("a \nb", "a\nb\n", "x\n", false, "x\n", TrailingSpace),
            // One indentation more in the file, or less.
            (
                "m {\n    if a {\n        b;\n    }\n}\n",
                "if a {\n    b;\n}",
                "if a {\n    c;\n\n    d;\n}",
                false,
                "m {\n    if a {\n        c;\n\n        d;\n    }\n}\n",
                Indentation,
            ),
            (
                "a:\n  b\n",
                "    a:\n      b",
                "    a:\n      c",
                true,
                "a:\n  c\n",
                Indentation,
            ),
            (
                "class A:\n    def f(self):\n        return 1\n",
                "def f(self):\n    return 1\n",
                "def f(self):\n    return 2\n",
                true,
                "class A:\n    def f(self):\n        return 2\n",
                Indentation,
            ),
            // Tabs in the file, spaces from the model, and the reverse.
            (
                "f() {\n\tif (a) {\n\t\tb();\n\t}\n}\n",
                "    if (a) {\n        b();\n    }",
                "    if (a) {\n        c();\n          d();\n    }",
                false,
                "f() {\n\tif (a) {\n\t\tc();\n\t\t  d();\n\t}\n}\n",
                Indentation,
            ),
            (
                "{\n  a;\n    b;\n}",
                "\ta;\n\t\tb;",
                "\t\tz;",
                false,
                "{\n    z;\n}",
                Indentation,
            ),
            // Copied with the line numbers of fs_read.
            (
                "a\nb\nc\n",
                "2\tb\n3\tc",
                "2\tx\ny\n3\tz",
                false,
                "a\nx\ny\nz\n",
                Exact,
            ),
            ("a\n\nc\n", "1\ta\n2\n3\tc\n", "1\tx\n", false, "x\n", Exact),
            (
                "  a\n  b\n",
                " 9\ta\n10\tb",
                " 9\tc",
                false,
                "  c\n",
                Indentation,
            ),
            // Numbers that are the file's own.
            (
                "1\ta\n2\tb\n",
                "1\ta\n2\tb",
                "1\tc\n2\td",
                false,
                "1\tc\n2\td\n",
                Exact,
            ),
        ];
        for (file, old, new, strict, want, how) in ok {
            let got = apply(file, &edit(old, new), *strict);
            assert_eq!(got, Ok((want.to_string(), *how)), "{file:?} {old:?}");
        }

        // file, old, python or yaml, part of the message
        let refused: &[(&str, &str, bool, &str)] = &[
            ("a a", "a", false, "2 vezes (linhas 1, 1)"),
            ("x \ny\nx \ny\n", "x\ny\n", false, "2 vezes (linhas 1, 3)"),
            (
                "  a\n  b\n    a\n    b\n",
                "a\nb",
                false,
                "2 vezes (linhas 1, 3)",
            ),
            // Another width is another program in Python and YAML.
            (
                "if a:\n\tb\n\t\tc",
                "    b\n        c",
                true,
                "não foi encontrado",
            ),
            // The indentation differs in more than one way.
            ("  a\n   b\n", "a\n b2", false, "não foi encontrado"),
            ("  a\n      b\n", " a\n  b", false, "não foi encontrado"),
            ("a\n\nb\n", "a\nb", false, "não foi encontrado"),
            ("a", "   \n ", false, "não foi encontrado"),
            ("a", "7", false, "não foi encontrado"),
            // The new text cannot follow the file's indentation.
            ("a\n  b\n", "    a\n      b", false, "outra indentação"),
        ];
        for (file, old, strict, want) in refused {
            let e = apply(file, &edit(old, "novo"), *strict).unwrap_err();
            assert!(e.contains(want), "{file:?} {old:?}: {e}");
        }
    }

    #[test]
    fn several_places_need_a_line_or_replace_all() {
        let file = "a\nb\na\nb\na\n";
        let near = |n| Edit {
            near_line: Some(n),
            ..edit("a", "X")
        };
        assert_eq!(apply(file, &near(5), false).unwrap().0, "a\nb\na\nb\nX\n");
        assert_eq!(apply(file, &near(3), false).unwrap().0, "a\nb\nX\nb\na\n");
        // As near to one as to the other.
        assert!(apply(file, &near(2), false).is_err());
        let all = Edit {
            all: true,
            ..edit("a", "X")
        };
        assert_eq!(apply(file, &all, false).unwrap().0, "X\nb\nX\nb\nX\n");
        // All of them, but none is written like that: the way out is not the
        // one already taken.
        let all = Edit {
            all: true,
            ..edit("a\nb", "X")
        };
        let e = apply("a \nb\na \nb\n", &all, false).unwrap_err();
        assert!(
            e.contains("2 vezes") && !e.contains("use replace_all"),
            "{e}"
        );
    }

    #[test]
    fn a_miss_shows_the_most_similar_passage_with_its_lines() {
        let mut file: String = (1..=300)
            .map(|i| format!("linha de número {i}\n"))
            .collect();
        file.push_str(
            "fn total(itens: &[Item]) -> u32 {\n    itens.iter().map(|i| i.preco).sum()\n}\n",
        );
        let e = apply(
            &file,
            &edit(
                "fn total(items: &[Item]) -> u32 {\n    items.iter().map(|i| i.price).sum()\n}",
                "x",
            ),
            false,
        )
        .unwrap_err();
        assert!(e.contains("301\tfn total(itens: &[Item]) -> u32 {"), "{e}");
        assert!(e.contains("302\t    itens.iter()"), "{e}");
        assert!(e.len() < 4_000);
        // Nothing alike: no made-up suggestion.
        let e = apply(&file, &edit("import React from 'react'", "x"), false).unwrap_err();
        assert!(!e.contains('\t'), "{e}");
    }
}
