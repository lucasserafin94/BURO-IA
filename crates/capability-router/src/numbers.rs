//! Numbers and arithmetic as people write them in an answer, in Brazilian
//! ("1.200", "1,5", "1.234,56") or English ("1,200", "1.5", "1,234.56")
//! notation. Each style is strict: a number that does not fit it makes the
//! whole expression unreadable in that style, so a caller can compare the
//! readings and stay quiet when they disagree.

use crate::Calc;

/// How digits are grouped and where the decimals start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberStyle {
    /// "1.234,56": dots group thousands, the comma starts the decimals.
    Brazilian,
    /// "1,234.56": commas group thousands, the dot starts the decimals.
    English,
}

/// Value of an expression, with the most decimal places any of its numbers
/// was written with ("3,33" → 2) and whether it ends in "%".
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Evaluation {
    pub value: f64,
    pub decimals: u32,
    pub percent: bool,
}

/// One number in `style` ("1.200" → 1200 in Brazilian, 1.2 in English);
/// `None` when it is not written that way ("1.20" is not Brazilian).
pub fn parse_number(token: &str, style: NumberStyle) -> Option<(f64, u32)> {
    let (group, decimal) = match style {
        NumberStyle::Brazilian => ('.', ','),
        NumberStyle::English => (',', '.'),
    };
    let (int, frac) = match token.split_once(decimal) {
        Some((i, f)) => (i, Some(f)),
        None => (token, None),
    };
    if let Some(f) = frac {
        if f.is_empty() || !f.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    let groups: Vec<&str> = int.split(group).collect();
    let first = groups.first()?;
    if first.is_empty() || !first.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if groups.len() > 1 {
        // "1.200.000": a leading group of 1–3 digits, then groups of 3.
        if first.len() > 3 || first.starts_with('0') {
            return None;
        }
        if groups[1..]
            .iter()
            .any(|g| g.len() != 3 || !g.chars().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
    }
    let plain = format!("{}.{}", groups.concat(), frac.unwrap_or("0"));
    let decimals = frac.map_or(0, |f| f.chars().count() as u32);
    plain.parse().ok().map(|v| (v, decimals))
}

/// Value of an arithmetic expression written in `style`: digits, + − × ÷ ^,
/// parentheses, "R$"/"$"/"€" before a number and "%" after one. `None` when
/// anything else is there, a number does not fit the style, or it is
/// ambiguous ("100 + 10%", "3 4", "3(4)").
pub fn evaluate_in(expr: &str, style: NumberStyle) -> Option<Evaluation> {
    let expr = expr
        .replace("R$", " ")
        .replace("US$", " ")
        .replace(['$', '€', '£'], " ");
    let chars: Vec<char> = expr.chars().collect();
    let mut plain = String::new();
    let mut decimals = 0;
    let mut percent = false;
    let mut has_percent = false;
    // What the previous meaningful piece was: a value ends with a number,
    // ")" or "%"; anything else (start, operator, "(") expects a value.
    let mut after_value = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        percent = false;
        if c.is_ascii_digit() {
            if after_value {
                return None;
            }
            // A separator belongs to the number only between digits.
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || (matches!(chars[i], '.' | ',')
                        && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())))
            {
                i += 1;
            }
            let token: String = chars[start..i].iter().collect();
            let (v, d) = parse_number(&token, style)?;
            decimals = decimals.max(d);
            // "12%" is twelve hundredths, kept together against "^".
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if chars.get(j) == Some(&'%') {
                plain.push_str(&format!("({v}/100)"));
                has_percent = true;
                percent = true;
                i = j + 1;
            } else {
                plain.push_str(&v.to_string());
            }
            after_value = true;
            continue;
        }
        let op = match c {
            '+' => '+',
            '-' | '−' | '–' => '-',
            '*' | '×' | '·' | '⋅' | '∙' => '*',
            '/' | '÷' => '/',
            '^' => '^',
            // "3 x 4": an x between two values is a multiplication.
            'x' | 'X' if after_value => {
                let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                if !next.is_some_and(|n| n.is_ascii_digit() || *n == '(') {
                    return None;
                }
                '*'
            }
            '(' => {
                if after_value {
                    return None;
                }
                plain.push('(');
                i += 1;
                continue;
            }
            ')' => {
                if !after_value {
                    return None;
                }
                plain.push(')');
                i += 1;
                continue;
            }
            _ => return None,
        };
        // Two values need an operator between them; a sign may start one.
        if !after_value && op != '-' {
            return None;
        }
        plain.push(op);
        after_value = false;
        i += 1;
    }
    if plain.is_empty() || !after_value {
        return None;
    }
    // "100 + 10%" may mean 100,1 or 110: not something to judge.
    if has_percent
        && plain
            .strip_prefix('-')
            .unwrap_or(&plain)
            .contains(['+', '-'])
    {
        return None;
    }
    let mut p = Calc {
        s: plain.as_bytes(),
        i: 0,
    };
    let value = p.expr()?;
    (p.i == p.s.len() && value.is_finite()).then_some(Evaluation {
        value,
        decimals,
        percent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use NumberStyle::{Brazilian as Br, English as En};

    fn val(e: &str, s: NumberStyle) -> Option<f64> {
        evaluate_in(e, s).map(|v| v.value)
    }

    #[test]
    fn numbers_follow_the_style() {
        assert_eq!(parse_number("1.200", Br), Some((1200.0, 0)));
        assert_eq!(parse_number("1.200", En), Some((1.2, 3)));
        assert_eq!(parse_number("1,5", Br), Some((1.5, 1)));
        assert_eq!(parse_number("1,5", En), None);
        assert_eq!(parse_number("1.234,56", Br), Some((1234.56, 2)));
        assert_eq!(parse_number("1.234,56", En), None);
        assert_eq!(parse_number("1,234.56", En), Some((1234.56, 2)));
        assert_eq!(parse_number("1,234.56", Br), None);
        assert_eq!(parse_number("1.200.000", Br), Some((1_200_000.0, 0)));
        assert_eq!(parse_number("1.20", Br), None);
        assert_eq!(parse_number("1234.567", Br), None);
        assert_eq!(parse_number("3000", Br), Some((3000.0, 0)));
    }

    #[test]
    fn expressions_as_written() {
        assert_eq!(val("590 + 630 + 670 + 740 + 250", Br), Some(2880.0));
        assert_eq!(val("4 × 300", Br), Some(1200.0));
        assert_eq!(val("3.000 − 2.880", Br), Some(120.0));
        assert_eq!(val("R$ 3.000 − R$ 2.880", Br), Some(120.0));
        assert_eq!(val("300 × 12%", Br), Some(36.0));
        assert_eq!(val("36%", Br), Some(0.36));
        assert_eq!(val("1,234.56 + 1", En), Some(1235.56));
        assert_eq!(val("3 x 4", Br), Some(12.0));
        assert_eq!(val("-500 + 200", Br), Some(-300.0));
        assert_eq!(val("2 ^ 10", Br), Some(1024.0));
        assert_eq!(val("(3847 × 29) − 617", Br), Some(110_946.0));
    }

    #[test]
    fn ambiguous_or_foreign_text_is_not_evaluated() {
        assert_eq!(val("100 + 10%", Br), None);
        assert_eq!(val("2024 3 + 4", Br), None);
        assert_eq!(val("3(4)", Br), None);
        assert_eq!(val("252 km", Br), None);
        assert_eq!(val("x + 3", Br), None);
        assert_eq!(val("3 +", Br), None);
        assert_eq!(val("* 3", Br), None);
        assert_eq!(val("", Br), None);
        assert_eq!(val("1,5 + 1.5", Br), None);
        assert_eq!(val("1,5 + 1.5", En), None);
    }

    #[test]
    fn decimals_and_percent_are_reported() {
        let e = evaluate_in("3,33", Br).unwrap_or(Evaluation {
            value: 0.0,
            decimals: 0,
            percent: false,
        });
        assert_eq!((e.decimals, e.percent), (2, false));
        assert!(evaluate_in("36 %", Br).is_some_and(|e| e.percent));
    }
}
