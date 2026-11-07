//! Finds the steps "a = b" of an answer whose arithmetic does not hold.
//!
//! It only speaks up when it is sure: list bullets ("- 4 × 300") are not
//! minus signs, "1.200" may be Brazilian thousands or English decimals, and a
//! step is wrong only when every sensible reading of it is wrong. Anything
//! glued to words, units, times or variables is left alone.

use buro_capability_router::{evaluate_in, Evaluation, NumberStyle};

/// A step whose two sides disagree under every reading.
#[derive(Debug, Clone, PartialEq)]
pub struct WrongStep {
    /// Left side as written ("3847 × 29").
    pub expr: String,
    /// Right side as written ("111.463").
    pub claimed: String,
    /// What the left side really is.
    pub want: f64,
}

const OPS: &[char] = &['+', '-', '−', '–', '*', '×', '·', '/', '÷', '^'];
const MINUS: &[char] = &['-', '−', '–'];
/// Words that make the number after them something else ("metade de 10 + 4").
const FUNCTION_WORDS: &[&str] = &[
    "metade", "dobro", "triplo", "raiz", "quadrado", "cubo", "média", "media", "log", "ln", "sqrt",
    "sen", "cos", "tan", "half", "double", "root", "square", "average",
];

/// Characters an arithmetic expression in an answer is made of.
fn is_expr_char(c: char) -> bool {
    c.is_ascii_digit()
        || matches!(
            c,
            ' ' | '.'
                | ','
                | '+'
                | '-'
                | '*'
                | '/'
                | '('
                | ')'
                | '×'
                | '÷'
                | '−'
                | '–'
                | '%'
                | '^'
                | '·'
        )
}

/// The line without markdown and list markers, with "x" between numbers
/// as "×" and currency symbols dropped.
fn clean_line(line: &str) -> String {
    let mut s = line
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace("\\times", "×")
        .replace("\\cdot", "×")
        .replace("\\div", "÷")
        .replace(['\u{a0}', '\u{202f}', '\u{2009}', '\t'], " ")
        .replace("R$", " ")
        .replace("US$", " ")
        .replace(['$', '€', '£', '\\'], " ");
    // Leading headings, quotes, bullets, checkboxes and "1." / "1)".
    loop {
        let t = s.trim_start();
        let rest = if let Some(r) = t.strip_prefix(['#', '>']) {
            Some(r)
        } else if let Some(r) = t
            .strip_prefix(['-', '*', '+', '•', '–', '—', '·', '−'])
            .filter(|r| r.starts_with(' '))
        {
            Some(r)
        } else if let Some(r) = t.strip_prefix("[ ]").or_else(|| t.strip_prefix("[x]")) {
            Some(r)
        } else {
            let digits = t.chars().take_while(char::is_ascii_digit).count();
            if (1..=3).contains(&digits) {
                t[digits..]
                    .strip_prefix(['.', ')'])
                    .filter(|r| r.starts_with(' '))
            } else {
                None
            }
        };
        match rest {
            Some(r) => s = r.to_string(),
            None => break,
        }
    }
    // "4 x 300": an x between two numbers is a multiplication.
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, 'x' | 'X') {
            let prev = chars[..i].iter().rev().find(|c| **c != ' ');
            let next = chars[i + 1..].iter().find(|c| **c != ' ');
            let glued_word = chars.get(i + 1).is_some_and(|n| n.is_alphabetic())
                || (i > 0 && chars[i - 1].is_alphabetic());
            if !glued_word
                && prev.is_some_and(|p| p.is_ascii_digit() || *p == ')')
                && next.is_some_and(|n| n.is_ascii_digit() || *n == '(')
            {
                out.push('×');
                continue;
            }
        }
        out.push(c);
    }
    out
}

fn balance(s: &str) -> i32 {
    s.chars().fold(0, |n, c| match c {
        '(' => n + 1,
        ')' => n - 1,
        _ => n,
    })
}

/// Readings of a side that starts with a dash followed by a space: it may
/// be a minus sign or punctuation.
fn sign_readings(side: &str) -> Vec<String> {
    let mut v = vec![side.to_string()];
    if let Some(rest) = side.strip_prefix(MINUS) {
        if rest.starts_with(' ') {
            v.push(rest.trim().to_string());
        }
    }
    v
}

/// Left side of a step: the arithmetic right before "=", or `None` when it
/// is glued to text or continues something that is not arithmetic.
fn left_side(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut k = chars.len();
    while k > 0 && is_expr_char(chars[k - 1]) {
        k -= 1;
    }
    let mut s = k;
    while s < chars.len() && (chars[s].is_whitespace() || ",.)%*/+×÷^·".contains(chars[s])) {
        s += 1;
    }
    // "x2 + 3", "COVID-19 + 3", "10:30 + 2": the number belongs to the text.
    if s == k && k > 0 {
        let p = chars[k - 1];
        if !matches!(p, '[' | '{' | '"' | '\'' | '“' | '‘' | '«' | '|' | ';') {
            return None;
        }
    }
    let mut left: String = chars[s..].iter().collect::<String>().trim().to_string();
    while balance(&left) > 0 && left.starts_with('(') {
        left.remove(0);
        left = left.trim_start().to_string();
    }
    if left.is_empty() || balance(&left) != 0 {
        return None;
    }
    let before: String = chars[..s].iter().collect();
    let before = before.trim_end();
    // "y + 3 + 4": the sum started before what can be read.
    if before.ends_with(OPS) {
        return None;
    }
    // "Total – 590 + 630", "2x - 3": a dash after a word.
    if left.starts_with(MINUS) && before.chars().last().is_some_and(char::is_alphanumeric) {
        return None;
    }
    // "metade de 10 + 4", "raiz de 16 + 9".
    let words: Vec<String> = before
        .split_whitespace()
        .rev()
        .take(2)
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .collect();
    let named = |w: Option<&String>| w.is_some_and(|w| FUNCTION_WORDS.contains(&w.as_str()));
    if named(words.first())
        || (words
            .first()
            .is_some_and(|w| matches!(w.as_str(), "de" | "da" | "do" | "of"))
            && named(words.get(1)))
    {
        return None;
    }
    // It must be a calculation, not a lone number.
    let body = left.trim_start_matches(MINUS);
    if !body.contains(OPS) {
        return None;
    }
    Some(left)
}

/// Right side of a step: the arithmetic right after "=".
fn right_side(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut e = 0;
    while e < chars.len() && is_expr_char(chars[e]) {
        e += 1;
    }
    let mut right: String = chars[..e].iter().collect();
    let mut cut = false;
    // "1.200 (a resposta…": the remark is not part of the result.
    if balance(&right) > 0 {
        let at = right.find('(')?;
        right.truncate(at);
        cut = true;
    }
    // "= 5km", "= 12:30", "= 3h": a unit or a time, not a number.
    if !cut && e < chars.len() && e > 0 {
        let q = chars[e];
        if !chars[e - 1].is_whitespace() && (q.is_alphanumeric() || matches!(q, ':' | '_')) {
            return None;
        }
    }
    let mut right = right
        .trim()
        .trim_end_matches(['.', ',', ';'])
        .trim()
        .to_string();
    while balance(&right) < 0 && right.ends_with(')') {
        right.pop();
        right = right.trim_end().to_string();
    }
    let first = right.chars().next()?;
    if !(first.is_ascii_digit() || first == '(' || MINUS.contains(&first)) {
        return None;
    }
    Some(right)
}

/// Whether `got` is `want` as written: rounded to the places it shows.
fn agrees(want: &Evaluation, got: &Evaluation) -> bool {
    let scale = if got.percent { 0.01 } else { 1.0 };
    let mut tolerance = 0.5 * 10f64.powi(-(got.decimals as i32)) * scale + 1e-9;
    if want.value.fract().abs() > 1e-9 {
        tolerance = tolerance.max(want.value.abs() * 0.005);
    }
    (want.value - got.value).abs() <= tolerance
}

/// The step between two pieces of a line split at "=", if it is wrong.
fn check(before: &str, after: &str) -> Option<WrongStep> {
    let left = left_side(before)?;
    let right = right_side(after)?;
    let mut readings: Vec<(Evaluation, Evaluation)> = Vec::new();
    for style in [NumberStyle::Brazilian, NumberStyle::English] {
        for l in sign_readings(&left) {
            for r in sign_readings(&right) {
                if let (Some(a), Some(b)) = (evaluate_in(&l, style), evaluate_in(&r, style)) {
                    if agrees(&a, &b) {
                        return None;
                    }
                    readings.push((a, b));
                }
            }
        }
    }
    // Shown with the reading that comes closest to what the answer says.
    let off = |(a, b): &(Evaluation, Evaluation)| {
        (a.value - b.value).abs() / a.value.abs().max(b.value.abs()).max(1e-9)
    };
    let (want, _) = readings.iter().min_by(|x, y| off(x).total_cmp(&off(y)))?;
    Some(WrongStep {
        expr: left,
        claimed: right,
        want: want.value,
    })
}

/// Every step "left = right" of an answer whose sides disagree.
pub fn wrong_steps(text: &str) -> Vec<WrongStep> {
    let mut out = Vec::new();
    let mut in_code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let line = clean_line(line);
        let parts: Vec<&str> = line.split('=').collect();
        for pair in parts.windows(2) {
            if let Some(w) = check(pair[0], pair[1]) {
                out.push(w);
            }
        }
    }
    out
}

/// The notice shown under an answer with wrong arithmetic.
pub fn notice(lines: &[String]) -> String {
    format!(
        "Conferi as contas desta resposta e {}:\n{}\nO que depende {} também pode estar errado.",
        if lines.len() == 1 {
            "uma está errada"
        } else {
            "algumas estão erradas"
        },
        lines.join("\n"),
        if lines.len() == 1 { "dela" } else { "delas" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrong(text: &str) -> Vec<WrongStep> {
        wrong_steps(text)
    }

    #[test]
    fn the_reported_false_alarms_are_correct() {
        for line in [
            "- 590 + 630 + 670 + 740 + 250 = 2.880",
            "- 4 × 300 = 1.200",
            "3.000 − 2.880 = 120",
            "- 3.000 − 2.880 = 120",
            "* 4 x 300 = 1.200",
            "1. 4 × 300 = 1.200",
            "2) 590 + 630 + 670 + 740 + 250 = 2.880 reais",
            "**Total:** 590 + 630 + 670 + 740 + 250 = **2.880**",
            "- **Sobra:** R$ 3.000 − R$ 2.880 = R$ 120.",
            "> - 4 × 300 = 1.200 (quatro semanas)",
            "  - 4 × 300 = 1.200",
            "• 4 × 300 = 1.200",
            "### 3.000 − 2.880 = 120",
            "`4 * 300 = 1200`",
            "\\(4 \\times 300 = 1.200\\)",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        let answer = "Gastos do mês:\n\
                      - 590 + 630 + 670 + 740 + 250 = 2.880\n\
                      - 4 × 300 = 1.200\n\
                      Sobra: 3.000 − 2.880 = 120";
        assert!(wrong(answer).is_empty());
    }

    #[test]
    fn both_number_notations_are_understood() {
        for line in [
            "1,5 + 1,5 = 3",
            "1.234,56 + 1 = 1.235,56",
            "1,234.56 + 1 = 1,235.56",
            "1,200 + 300 = 1,500",
            "1.5 + 1.5 = 3",
            "R$ 1.200 × 3 = R$ 3.600",
            "300 × 12% = 36",
            "12% de 300 = 36",
            "9 / 25 = 36%",
            "1 / 3 = 33%",
            "1.200.000 / 1.000 = 1.200",
            "10 ÷ 3 = 3,33",
            "2 / 3 = 0,67",
            "2 / 3 = 0,7",
            "7 / 2 = 3,5",
            "2 ^ 10 = 1.024",
            "0,1 + 0,2 = 0,3",
            "1.000 + 200 = 1.200",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
    }

    #[test]
    fn ambiguous_lines_are_never_flagged() {
        for line in [
            "Saldo -500 + 200 = -300",
            "Saldo: -500 + 200 = -300",
            "10:30 + 2 = 12:30",
            "y + 3 + 4 = 10",
            "2x - 3 = 7",
            "2x -3 + 1 = 5",
            "metade de 10 + 4 = 9",
            "raiz de 16 + 9 = 13",
            "COVID-19 + 3 = 22",
            "Total – 590 + 630 = 9",
            "100 + 10% = 110",
            "5 kg + 3 kg = 8 kg",
            "14h40 + 3h30 = 18h10",
            "Tempo = 252 km / 72 km/h = 3,5 horas",
            "x = 5 e max = 3",
            "em 2024-10-01 = dia útil",
            "Em 2024 3 + 4 = 9",
            "5 + 3 != 9",
            "5 + 3 == 9",
            "3 + 4 = 7km",
            "a <= 3 + 4",
            "1,5 + 1.5 = 9",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        let code = "```\ni = 2 + 2 = 5\n```";
        assert!(wrong(code).is_empty());
    }

    #[test]
    fn wrong_sums_are_still_found() {
        let w = wrong("590 + 630 = 1.300");
        assert_eq!(w.len(), 1);
        assert_eq!(
            (w[0].expr.as_str(), w[0].claimed.as_str()),
            ("590 + 630", "1.300")
        );
        assert_eq!(w[0].want, 1220.0);

        let w = wrong("- 4 × 300 = 1.100");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].want, 1200.0);

        let w = wrong("- 590 + 630 + 670 + 740 + 250 = 2.800");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].want, 2880.0);

        let w = wrong("- **Sobra:** R$ 3.000 − R$ 2.880 = R$ 220");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].want, 120.0);

        assert_eq!(wrong("2 + 2 = 5").len(), 1);
        assert_eq!(wrong("1,200 + 300 = 1,600")[0].want, 1500.0);
        assert_eq!(wrong("1,5 × 2 = 4")[0].want, 3.0);
        assert_eq!(wrong("300 × 12% = 46")[0].want, 36.0);
        assert_eq!(wrong("10 ÷ 4 = 3,5")[0].want, 2.5);
        assert_eq!(wrong("1. 4 x 300 = 1.300")[0].want, 1200.0);

        let w = wrong("(3847 * 29) - 617 = 111463 - 617 = 110846");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].want, 110_946.0);
        assert!(wrong("3847 × 29 = 111.563 e 111.563 − 617 = 110.946").is_empty());
        assert_eq!(wrong("3847 × 29 = 111.463 (a conta)")[0].want, 111_563.0);
    }

    #[test]
    fn the_notice_agrees_in_number() {
        let one = notice(&["- 2 + 2 = **4** (a resposta diz 5)".into()]);
        assert!(one.starts_with("Conferi as contas desta resposta e uma está errada:"));
        assert!(one.contains("O que depende dela"));
        let many = notice(&["a".into(), "b".into()]);
        assert!(many.starts_with("Conferi as contas desta resposta e algumas estão erradas:"));
        assert!(many.contains("O que depende delas"));
        assert!(!many.contains("estão errada:"));
    }
}
