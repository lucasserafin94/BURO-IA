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
    /// `want` written like the claim: same notation, as a percent when the
    /// claim is one ("36%", "1,500").
    pub shown: String,
}

const OPS: &[char] = &['+', '-', '−', '–', '*', '×', '·', '/', '÷', '^'];
const MINUS: &[char] = &['-', '−', '–'];
/// Words that make the number after them something else ("metade de 10 + 4").
const FUNCTION_WORDS: &[&str] = &[
    "metade", "dobro", "triplo", "raiz", "quadrado", "cubo", "média", "media", "log", "ln", "sqrt",
    "sen", "cos", "tan", "half", "double", "root", "square", "average",
];

/// Words after a result that rescale its number ("18 mil", "2,07 milhões",
/// "25 por cento", "1 MB", "10 dúzias"): the number alone is not the result,
/// so the step is skipped.
const SCALE_WORDS: &[&str] = &[
    "mil",
    "milhão",
    "milhao",
    "milhões",
    "milhoes",
    "mi",
    "bi",
    "bilhão",
    "bilhao",
    "bilhões",
    "bilhoes",
    "tri",
    "trilhão",
    "trilhao",
    "trilhões",
    "trilhoes",
    "k",
    "thousand",
    "thousands",
    "million",
    "millions",
    "billion",
    "billions",
    "trillion",
    "trillions",
    "mm",
    "bn",
    "percent",
    "pct",
    "porcento",
    "b",
    "kb",
    "mb",
    "gb",
    "tb",
    "kib",
    "mib",
    "gib",
    "tib",
    "byte",
    "bytes",
    "kbps",
    "mbps",
    "gbps",
    "bit",
    "bits",
    "dúzia",
    "duzia",
    "dúzias",
    "duzias",
    "dezena",
    "dezenas",
    "centena",
    "centenas",
];

const HOUR: &[f64] = &[60.0, 3600.0, 24.0];
const MINUTE: &[f64] = &[60.0, 60_000.0];
const SECOND: &[f64] = &[60.0, 1000.0];
const DAY: &[f64] = &[24.0, 1440.0, 7.0, 30.0];
const WEEK: &[f64] = &[7.0, 4.0];
const MONTH: &[f64] = &[30.0, 4.0, 12.0];
const YEAR: &[f64] = &[12.0, 365.0, 52.0];
const DISTANCE: &[f64] = &[10.0, 100.0, 1000.0, 100_000.0];
const AREA: &[f64] = &[100.0, 10_000.0, 1_000_000.0];
const MASS: &[f64] = &[1000.0, 1_000_000.0];
const VOLUME: &[f64] = &[1000.0];
const NONE: &[f64] = &[];

/// Ordinary units after a result ("45 horas", "3 km"): the number is still
/// checked as written, but it may also be the left side converted from a
/// related unit ("2 × 30 = 1 hora" is 60 minutes, "500 × 4 = 2 km" is
/// 2.000 m), so each unit lists the factors to the units next to it.
const UNIT_WORDS: &[(&str, &[f64])] = &[
    ("h", HOUR),
    ("hora", HOUR),
    ("horas", HOUR),
    ("hour", HOUR),
    ("hours", HOUR),
    ("min", MINUTE),
    ("minuto", MINUTE),
    ("minutos", MINUTE),
    ("minute", MINUTE),
    ("minutes", MINUTE),
    ("s", SECOND),
    ("seg", SECOND),
    ("segundo", SECOND),
    ("segundos", SECOND),
    ("second", SECOND),
    ("seconds", SECOND),
    ("ms", SECOND),
    ("dia", DAY),
    ("dias", DAY),
    ("day", DAY),
    ("days", DAY),
    ("semana", WEEK),
    ("semanas", WEEK),
    ("week", WEEK),
    ("weeks", WEEK),
    ("mês", MONTH),
    ("mes", MONTH),
    ("meses", MONTH),
    ("month", MONTH),
    ("months", MONTH),
    ("ano", YEAR),
    ("anos", YEAR),
    ("year", YEAR),
    ("years", YEAR),
    ("km", DISTANCE),
    ("m", DISTANCE),
    ("cm", DISTANCE),
    ("m²", AREA),
    ("km²", AREA),
    ("ha", AREA),
    ("kg", MASS),
    ("g", MASS),
    ("mg", MASS),
    ("t", MASS),
    ("ton", MASS),
    ("tonelada", MASS),
    ("toneladas", MASS),
    ("l", VOLUME),
    ("litro", VOLUME),
    ("litros", VOLUME),
    ("ml", VOLUME),
    ("vezes", NONE),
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
    // "1.300, 300 + 200": a comma or dot before a space ends a piece of the
    // sentence; it is not inside a number.
    while k > 0
        && is_expr_char(chars[k - 1])
        && !(matches!(chars[k - 1], ',' | '.') && chars.get(k).is_some_and(|c| c.is_whitespace()))
    {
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
    // "Páginas 10-12", "Itens 1-3": a range after a word, not a subtraction.
    let glued_dash = {
        let l: Vec<char> = left.chars().collect();
        (1..l.len().saturating_sub(1)).any(|i| {
            MINUS.contains(&l[i]) && l[i - 1].is_ascii_digit() && l[i + 1].is_ascii_digit()
        })
    };
    if glued_dash
        && before
            .chars()
            .last()
            .is_some_and(|c| c.is_alphabetic() || c == ':')
    {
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

/// Right side of a step: the arithmetic right after "=", with the
/// conversion factors of the unit written after it (none without a unit).
fn right_side(text: &str) -> Option<(String, &'static [f64])> {
    let chars: Vec<char> = text.chars().collect();
    let mut e = 0;
    // "= 1.300, 300 + 200 = …": a comma before a space ends the result.
    while e < chars.len()
        && is_expr_char(chars[e])
        && !(matches!(chars[e], ',' | '.') && chars.get(e + 1).is_some_and(|c| c.is_whitespace()))
    {
        e += 1;
    }
    let mut right: String = chars[..e].iter().collect();
    let mut cut = false;
    let mut factors: &'static [f64] = NONE;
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
    // "= 18 mil", "= 25 por cento", "= 1 MB": a scale follows; "= 45 horas":
    // a unit follows, and the number may be converted to it.
    if !cut {
        let rest: String = chars[e..].iter().collect();
        if rest.starts_with(|c: char| c.is_alphabetic()) {
            let mut words = rest
                .split(|c: char| !(c.is_alphanumeric() || c == '²'))
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase);
            let first = words.next().unwrap_or_default();
            let second = words.next().unwrap_or_default();
            if SCALE_WORDS.contains(&first.as_str())
                || (first == "por" && second == "cento")
                || (first == "per" && second == "cent")
            {
                return None;
            }
            if let Some((_, f)) = UNIT_WORDS.iter().find(|(w, _)| *w == first) {
                factors = f;
            }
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
    Some((right, factors))
}

/// Whether `got` is `want` as written: rounded to the places it shows. Only
/// a left side with a division or a power (`inexact`) may carry rounded
/// intermediate steps, so only then is a relative 0,5% allowed; otherwise the
/// claim must be right to the most places either side uses, so a sum of
/// centavos must be right to the centavo even when the claim drops them
/// ("49,90 × 3 = 150" is wrong). A percent claim may be the
/// fraction ("9 / 25 = 36%") or already times 100 ("30 / 120 × 100 = 25%").
fn agrees(want: &Evaluation, got: &Evaluation, inexact: bool) -> bool {
    let near = |w: f64, g: f64, unit: f64| {
        let places = if inexact {
            got.decimals
        } else {
            got.decimals.max(want.decimals)
        };
        let mut tolerance = 0.5 * 10f64.powi(-(places as i32)) * unit + 1e-9;
        if inexact && w.fract().abs() > 1e-9 {
            tolerance = tolerance.max(w.abs() * 0.005);
        }
        (w - g).abs() <= tolerance
    };
    if got.percent {
        near(want.value, got.value, 0.01)
            || (!want.percent && near(want.value, got.value * 100.0, 1.0))
    } else {
        near(want.value, got.value, 1.0)
    }
}

/// Whether the claim is `want` converted to the unit after it by one of
/// `factors`, either way ("2 × 30 = 1 hora", "1,5 × 2 = 180 min"). A
/// conversion is rounded, so the relative 0,5% applies.
fn converted(want: &Evaluation, got: &Evaluation, factors: &[f64]) -> bool {
    factors.iter().any(|f| {
        [want.value / f, want.value * f].into_iter().any(|value| {
            let scaled = Evaluation {
                value,
                decimals: got.decimals,
                ..*want
            };
            agrees(&scaled, got, true)
        })
    })
}

/// `want` and the claim in the claim's units (the percent number when the
/// claim is a percent), with the scale of `want` closest to the claim.
fn in_claim_units(want: &Evaluation, got: &Evaluation) -> (f64, f64) {
    if !got.percent {
        return (want.value, got.value);
    }
    let claim = got.value * 100.0;
    let as_fraction = want.value * 100.0;
    if !want.percent && (want.value - claim).abs() < (as_fraction - claim).abs() {
        (want.value, claim)
    } else {
        (as_fraction, claim)
    }
}

/// `v` as people write it in `style`: "1.500" / "1,500", "3,50" / "3.50".
pub fn format_in(v: f64, style: NumberStyle) -> String {
    let (group, decimal) = match style {
        NumberStyle::Brazilian => ('.', ','),
        NumberStyle::English => (',', '.'),
    };
    let text = if (v - v.round()).abs() < 1e-9 {
        format!("{:.0}", v.round())
    } else {
        format!("{v:.2}")
    };
    let (negative, text) = match text.strip_prefix('-') {
        Some(t) => (true, t.to_string()),
        None => (false, text),
    };
    let (int, frac) = match text.split_once('.') {
        Some((i, f)) => (i.to_string(), Some(f.to_string())),
        None => (text, None),
    };
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(group);
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push(decimal);
        out.push_str(&f);
    }
    if negative && out.chars().any(|c| c.is_ascii_digit() && c != '0') {
        out.insert(0, '-');
    }
    out
}

/// The step between two pieces of a line split at "=", if it is wrong.
fn check(before: &str, after: &str) -> Option<WrongStep> {
    let left = left_side(before)?;
    let (right, factors) = right_side(after)?;
    let inexact = left.contains(['/', '÷', '^']);
    let mut readings: Vec<(Evaluation, Evaluation, NumberStyle)> = Vec::new();
    for style in [NumberStyle::Brazilian, NumberStyle::English] {
        for l in sign_readings(&left) {
            for r in sign_readings(&right) {
                if let (Some(a), Some(b)) = (evaluate_in(&l, style), evaluate_in(&r, style)) {
                    if agrees(&a, &b, inexact) || converted(&a, &b, factors) {
                        return None;
                    }
                    readings.push((a, b, style));
                }
            }
        }
    }
    // Shown with the reading that comes closest to what the answer says,
    // in that reading's notation and units.
    let off = |(a, b, _): &(Evaluation, Evaluation, NumberStyle)| {
        let (w, g) = in_claim_units(a, b);
        (w - g).abs() / w.abs().max(g.abs()).max(1e-9)
    };
    let (want, got, style) = readings.iter().min_by(|x, y| off(x).total_cmp(&off(y)))?;
    let (value, _) = in_claim_units(want, got);
    let shown = if got.percent {
        format!("{}%", format_in(value, *style))
    } else {
        format_in(value, *style)
    };
    Some(WrongStep {
        expr: left,
        claimed: right,
        want: want.value,
        shown,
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
    fn percent_worked_out_times_100_is_correct() {
        for line in [
            "(30 / 120) × 100 = 25%",
            "0,25 × 100 = 25%",
            "(3.300 − 3.000) / 3.000 × 100 = 10%",
            "- (3.300 - 3.000) / 3.000 x 100 = **10%**",
            "9 / 25 = 36%",
            "1 / 3 × 100 = 33,3%",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        let w = wrong("(30 / 120) × 100 = 30%");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].shown, "25%");
        let w = wrong("9 / 25 = 40%");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].shown, "36%");
    }

    #[test]
    fn a_scale_or_unit_after_the_result_is_left_alone() {
        for line in [
            "R$ 1.500 × 12 = R$ 18 mil",
            "1920 × 1080 = 2,07 milhões de pixels",
            "30 / 120 = 25 por cento",
            "1024 × 1024 = 1 MB",
            "2 × 30 = 1 hora",
            "3 × 4 = 12 mil reais",
            "1.500 × 12 = 18 thousand",
            "500 × 4 = 2 km",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        // A plain word after the result does not hide a wrong sum.
        assert_eq!(wrong("590 + 630 = 1.300 reais").len(), 1);
    }

    #[test]
    fn a_wrong_result_followed_by_a_unit_is_still_found() {
        for (line, want) in [
            ("8 × 22 = 186 horas", 176.0),
            ("500 × 4 = 3 km", 2000.0),
            ("3 × 2 = 7 kg", 6.0),
            ("12 × 4 = 50 semanas", 48.0),
            ("12 × 30 = 340 dias", 360.0),
            ("8 × 5 = 45 horas", 40.0),
            ("2 × 3 = 7 vezes", 6.0),
        ] {
            let w = wrong(line);
            assert_eq!(w.len(), 1, "{line}: {w:?}");
            assert_eq!(w[0].want, want, "{line}");
        }
        // Right as written, or right once converted to the unit.
        for line in [
            "8 × 22 = 176 horas",
            "2 × 45 = 1,5 horas",
            "1,5 × 2 = 180 min",
            "250 × 4 = 1 kg",
            "12 × 30 = 360 dias",
            "3 × 4 = 1 ano",
            "5 × 200 = 1 litro",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
    }

    #[test]
    fn centavos_must_be_right_to_the_centavo() {
        let w = wrong("R$ 1.234,50 + R$ 10,25 = R$ 1.240,00");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].shown, "1.244,75");
        assert_eq!(wrong("R$ 10.000,50 + R$ 20,00 = R$ 10.050,00").len(), 1);
        assert_eq!(wrong("1,234.50 + 10.25 = 1,240.00")[0].shown, "1,244.75");
        for line in [
            "R$ 1.234,50 + R$ 10,25 = R$ 1.244,75",
            "1,15 × 1,15 = 1,32",
            "1.234,56 × 12% = 148,15",
            "1.000 / 7 = 142,86",
            "R$ 49,90 × 3 = R$ 149,7",
            "590,40 + 630 = 1.220,40",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        // A claim that drops the centavos must still be right to the centavo.
        let w = wrong("R$ 49,90 × 3 = R$ 150");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].shown, "149,70");
        let w = wrong("R$ 590,40 + R$ 630 = R$ 1.220");
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].shown, "1.220,40");
    }

    #[test]
    fn hyphenated_ranges_are_not_subtractions() {
        for line in [
            "Páginas 10-12 = 3 páginas",
            "Itens 1-3 = 3 itens",
            "Capítulos: 4-6 = 3 capítulos",
        ] {
            assert!(wrong(line).is_empty(), "{line}: {:?}", wrong(line));
        }
        // A spaced subtraction after a word is still checked.
        assert_eq!(wrong("Sobra: 3.000 − 2.880 = 220").len(), 1);
    }

    #[test]
    fn several_steps_on_one_line_are_each_checked() {
        let w = wrong("590 + 630 = 1.300, 300 + 200 = 600");
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!((w[0].want, w[1].want), (1220.0, 500.0));
        assert!(wrong("590 + 630 = 1.220, 300 + 200 = 500.").is_empty());
        assert!(wrong("4 × 300 = 1.200. Depois, 1.200 + 300 = 1.500").is_empty());
    }

    #[test]
    fn the_correction_is_written_like_the_claim() {
        assert_eq!(wrong("1,200 + 300 = 1,600")[0].shown, "1,500");
        assert_eq!(wrong("590 + 630 = 1.300")[0].shown, "1.220");
        assert_eq!(wrong("10 ÷ 4 = 3,5")[0].shown, "2,50");
        assert_eq!(wrong("10 / 4 = 3.5")[0].shown, "2.50");
        assert_eq!(wrong("3.000 − 4.000 = 1.000")[0].shown, "-1.000");
        assert_eq!(format_in(1_234_567.0, NumberStyle::Brazilian), "1.234.567");
        assert_eq!(format_in(-0.001, NumberStyle::English), "0.00");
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
