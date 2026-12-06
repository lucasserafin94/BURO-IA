//! Formulas in tables for the formats that cannot calculate (Word,
//! PowerPoint, PDF): `=SOMA(B2:B3)` shows its result, formatted like the
//! numbers it adds up ("R$ 2.900,00", "16%"). Cells are addressed as in a
//! sheet: the header is row 1. Supported: numbers, cells, ranges, `+ - * /`,
//! parentheses and SUM/AVERAGE/MIN/MAX/COUNT (also in Portuguese). Anything
//! else is left as written; Excel gets the real formula.

use crate::markdown::{plain_text, Block, Run};
use crate::xlsx::{self, Cell, CURRENCY, PERCENT};

/// A value and the format it shows with.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Value {
    n: f64,
    style: u8,
}

struct Table<'a> {
    cells: &'a [Vec<String>],
}

impl Table<'_> {
    fn get(&self, col: usize, row: usize, depth: u8) -> Option<Value> {
        let text = self.cells.get(row)?.get(col)?;
        match xlsx::cell(text) {
            Cell::Number(n, style) => Some(Value { n, style }),
            Cell::Formula(_) if depth < 8 => self.eval(text, depth + 1),
            _ => None,
        }
    }

    fn eval(&self, formula: &str, depth: u8) -> Option<Value> {
        let src: Vec<char> = formula.trim().trim_start_matches('=').chars().collect();
        let mut p = Parser {
            s: &src,
            i: 0,
            t: self,
            depth,
        };
        let v = p.expr()?;
        p.skip();
        (p.i == src.len() && v.n.is_finite()).then_some(v)
    }
}

struct Parser<'a> {
    s: &'a [char],
    i: usize,
    t: &'a Table<'a>,
    depth: u8,
}

/// `B12` → (column 1, row 11).
fn reference(s: &str) -> Option<(usize, usize)> {
    let letters: String = s.chars().take_while(char::is_ascii_alphabetic).collect();
    let digits = &s[letters.len()..];
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() {
        return None;
    }
    let row: usize = digits.parse().ok()?;
    let col = letters
        .to_ascii_uppercase()
        .bytes()
        .fold(0usize, |acc, b| acc * 26 + usize::from(b - b'A' + 1));
    (row >= 1).then(|| (col - 1, row - 1))
}

impl Parser<'_> {
    fn skip(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip();
        if self.s.get(self.i) == Some(&c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Option<Value> {
        let mut v = self.term()?;
        loop {
            if self.eat('+') {
                let r = self.term()?;
                v = Value {
                    n: v.n + r.n,
                    style: v.style.max(r.style),
                };
            } else if self.eat('-') {
                let r = self.term()?;
                v = Value {
                    n: v.n - r.n,
                    style: v.style.max(r.style),
                };
            } else {
                return Some(v);
            }
        }
    }

    fn term(&mut self) -> Option<Value> {
        let mut v = self.factor()?;
        loop {
            if self.eat('*') {
                let r = self.factor()?;
                // Money times a rate is still money.
                v = Value {
                    n: v.n * r.n,
                    style: if v.style == PERCENT { r.style } else { v.style },
                };
            } else if self.eat('/') {
                let r = self.factor()?;
                if r.n == 0.0 {
                    return None;
                }
                let style = if v.style == r.style { 0 } else { v.style };
                v = Value {
                    n: v.n / r.n,
                    style,
                };
            } else {
                return Some(v);
            }
        }
    }

    fn factor(&mut self) -> Option<Value> {
        self.skip();
        if self.eat('-') {
            let v = self.factor()?;
            return Some(Value { n: -v.n, ..v });
        }
        if self.eat('(') {
            let v = self.expr()?;
            return self.eat(')').then_some(v);
        }
        let start = self.i;
        while self
            .s
            .get(self.i)
            .is_some_and(|c| c.is_alphanumeric() || *c == '.')
        {
            self.i += 1;
        }
        let word: String = self.s[start..self.i].iter().collect();
        if word.is_empty() {
            return None;
        }
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            let n = word.parse().ok()?;
            return Some(Value { n, style: 0 });
        }
        if self.eat('(') {
            return self.function(&word);
        }
        let (c, r) = reference(&word)?;
        self.t.get(c, r, self.depth)
    }

    fn function(&mut self, name: &str) -> Option<Value> {
        let mut values: Vec<Value> = Vec::new();
        loop {
            self.skip();
            if self.eat(')') {
                break;
            }
            let save = self.i;
            if let Some(range) = self.range() {
                values.extend(range);
            } else {
                self.i = save;
                values.push(self.expr()?);
            }
            if !(self.eat(',') || self.eat(';')) {
                if self.eat(')') {
                    break;
                }
                return None;
            }
        }
        let upper = name.to_uppercase();
        let english = xlsx::english_function(&upper).unwrap_or(&upper);
        let style = values.first().map_or(0, |v| v.style);
        let nums = values.iter().map(|v| v.n);
        let n = match english {
            "SUM" => nums.sum(),
            "AVERAGE" if !values.is_empty() => nums.sum::<f64>() / values.len() as f64,
            "MIN" => nums.fold(f64::INFINITY, f64::min),
            "MAX" => nums.fold(f64::NEG_INFINITY, f64::max),
            "COUNT" => {
                return Some(Value {
                    n: values.len() as f64,
                    style: 0,
                })
            }
            _ => return None,
        };
        n.is_finite().then_some(Value { n, style })
    }

    /// `A1:B3` → the numbers in it (empty and text cells are skipped).
    fn range(&mut self) -> Option<Vec<Value>> {
        self.skip();
        let start = self.i;
        while self
            .s
            .get(self.i)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == ':')
        {
            self.i += 1;
        }
        let word: String = self.s[start..self.i].iter().collect();
        let (a, b) = word.split_once(':')?;
        let (c1, r1) = reference(a)?;
        let (c2, r2) = reference(b)?;
        let mut out = Vec::new();
        for r in r1.min(r2)..=r1.max(r2).min(100_000) {
            for c in c1.min(c2)..=c1.max(c2).min(1000) {
                out.extend(self.t.get(c, r, self.depth));
            }
        }
        Some(out)
    }
}

/// "1.234,56" with Brazilian separators.
fn brazilian(n: f64, decimals: usize) -> String {
    let s = format!("{:.*}", decimals, n.abs());
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(c);
    }
    let sign = if n < 0.0 && s.chars().any(|c| c.is_ascii_digit() && c != '0') {
        "-"
    } else {
        ""
    };
    if frac.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped},{frac}")
    }
}

fn show(v: Value) -> String {
    match v.style {
        CURRENCY => format!("R$ {}", brazilian(v.n, 2)),
        PERCENT => {
            let p = v.n * 100.0;
            let d = if (p - p.round()).abs() < 0.05 { 0 } else { 1 };
            format!("{}%", brazilian(p, d))
        }
        _ => {
            let d = if (v.n - v.n.round()).abs() < 1e-9 {
                0
            } else {
                2
            };
            brazilian(v.n, d)
        }
    }
}

/// A formula's result in a sheet and the format it shows with (the format
/// of the numbers it uses), when BURO can calculate it.
pub(crate) fn evaluate(cells: &[Vec<String>], formula: &str) -> Option<(f64, u8)> {
    Table { cells }.eval(formula, 0).map(|v| (v.n, v.style))
}

/// Replaces the formulas in every table by their results.
pub fn calculate_tables(blocks: &mut [Block]) {
    for b in blocks {
        let Block::Table(rows) = b else { continue };
        let cells: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(|c| plain_text(c)).collect())
            .collect();
        let table = Table { cells: &cells };
        for (r, row) in rows.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                let text = &cells[r][c];
                if !text.trim_start().starts_with('=') {
                    continue;
                }
                if let Some(v) = table.eval(text, 0) {
                    let bold = cell.iter().any(|run| run.bold);
                    *cell = vec![Run {
                        bold,
                        ..Run::plain(show(v))
                    }];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse;

    fn cell(md: &str, row: usize, col: usize) -> String {
        let mut b = parse(md);
        calculate_tables(&mut b);
        match &b[0] {
            Block::Table(rows) => plain_text(&rows[row][col]),
            other => panic!("{other:?}"),
        }
    }

    const T: &str = "| Região | Vendas | Meta | Cresc |\n|---|---|---|---|\n| Norte | 1.200,50 | R$ 1.500,00 | 12% |\n| Sul | 980 | R$ 1.400,00 | 20% |\n| Total | =SOMA(B2:B3) | =SUM(C2;C3) | =MÉDIA(D2:D3) |\n| Dif | =B2-B3 | =C4*D2 | =(1+2)*3 |\n";

    #[test]
    fn sums_and_averages_show_like_their_column() {
        assert_eq!(cell(T, 3, 1), "2.180,50");
        assert_eq!(cell(T, 3, 2), "R$ 2.900,00");
        assert_eq!(cell(T, 3, 3), "16%");
    }

    #[test]
    fn arithmetic_and_formulas_using_formulas() {
        assert_eq!(cell(T, 4, 1), "220,50");
        // C4 is itself a formula: R$ 2.900,00 × 12%.
        assert_eq!(cell(T, 4, 2), "R$ 348,00");
        assert_eq!(cell(T, 4, 3), "9");
    }

    #[test]
    fn unknown_formulas_stay_as_written() {
        let md = "| a |\n|---|\n| =PROCV(1;A1:A2;1) |\n| =1/0 |\n| =A4 |\n";
        assert_eq!(cell(md, 1, 0), "=PROCV(1;A1:A2;1)");
        assert_eq!(cell(md, 2, 0), "=1/0");
        // A cell that points at itself does not loop forever.
        assert_eq!(cell(md, 3, 0), "=A4");
    }

    #[test]
    fn brazilian_number_format() {
        assert_eq!(brazilian(1234567.891, 2), "1.234.567,89");
        assert_eq!(brazilian(-12.0, 0), "-12");
        assert_eq!(brazilian(999.0, 0), "999");
    }
}
