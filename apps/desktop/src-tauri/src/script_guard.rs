//! Words from another alphabet in an answer ("limite de 速率").
//!
//! Small models trained on much Chinese text slip Chinese, Japanese, Korean
//! or Cyrillic words into Portuguese answers. The finished answer is checked
//! against the scripts the conversation already has (the person's messages,
//! attachments, web or video text the model read); when it trips, a local
//! model answers again once with a stricter rule, and if that still trips
//! (or the model is in the cloud, where a second answer costs money), the
//! foreign runs are removed with a short notice.

use buro_capability_router::normalize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    Kana,
    Han,
    Hangul,
    Cyrillic,
}

fn script_of(c: char) -> Option<Script> {
    match u32::from(c) {
        0x3040..=0x30FF => Some(Script::Kana),
        0x3400..=0x9FFF | 0xF900..=0xFAFF => Some(Script::Han),
        0xAC00..=0xD7AF => Some(Script::Hangul),
        0x0400..=0x04FF => Some(Script::Cyrillic),
        _ => None,
    }
}

impl Script {
    fn name(self) -> &'static str {
        match self {
            Script::Kana => "japonês",
            Script::Han => "chinês",
            Script::Hangul => "coreano",
            Script::Cyrillic => "cirílico",
        }
    }
}

/// Shown under an answer whose foreign words were removed.
pub const STRIPPED_NOTICE: &str =
    "\n\n_(Removi desta resposta palavras de outro alfabeto que o modelo misturou por engano.)_";

/// A message about these languages may get them back ("como se escreve
/// obrigado em japonês?").
const LANGUAGE_WORDS: &[&str] = &[
    "chines",
    "mandarim",
    "cantones",
    "japones",
    "coreano",
    "russo",
    "ucraniano",
    "bulgaro",
    "cirilic",
    "kanji",
    "hiragana",
    "katakana",
    "hanzi",
    "hangul",
    "chinese",
    "japanese",
    "korean",
    "russian",
    "cyrillic",
];

/// Scripts an answer may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed(Option<Vec<Script>>);

impl Allowed {
    /// The scripts in the person's message and in everything else the model
    /// read for this answer (`context`: earlier turns, attachments, web or
    /// video text), or all of them when the message talks about those
    /// languages ("como se escreve obrigado em japonês?").
    pub fn new(user: &str, context: &[&str]) -> Self {
        let n = normalize(user);
        if LANGUAGE_WORDS.iter().any(|w| n.contains(w)) {
            return Allowed(None);
        }
        let mut seen = Vec::new();
        for s in std::iter::once(user)
            .chain(context.iter().copied())
            .flat_map(str::chars)
            .filter_map(script_of)
        {
            if !seen.contains(&s) {
                seen.push(s);
            }
        }
        Allowed(Some(seen))
    }

    fn rejects(&self, c: char) -> bool {
        match &self.0 {
            None => false,
            Some(ok) => script_of(c).is_some_and(|s| !ok.contains(&s)),
        }
    }
}

/// Calls `f` for every character outside ``` code blocks.
fn outside_code(text: &str, mut f: impl FnMut(char)) {
    for (i, part) in text.split("```").enumerate() {
        if i % 2 == 0 {
            part.chars().for_each(&mut f);
        }
    }
}

/// How many characters of the answer (outside code blocks) come from an
/// alphabet the conversation does not have.
pub fn foreign_chars(answer: &str, allowed: &Allowed) -> usize {
    let mut n = 0;
    outside_code(answer, |c| {
        if allowed.rejects(c) {
            n += 1;
        }
    });
    n
}

/// Whether the answer has words from another alphabet.
pub fn trips(answer: &str, allowed: &Allowed) -> bool {
    foreign_chars(answer, allowed) > 0
}

/// What to do with a finished answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Clean: keep it.
    Keep,
    /// Answer again once with [`retry_rule`] (local models).
    Retry,
    /// Remove the foreign runs now (cloud models: a second answer would
    /// cost money and time).
    Strip,
}

/// The decision for a finished answer.
pub fn decide(answer: &str, allowed: &Allowed, cloud: bool) -> Action {
    if !trips(answer, allowed) {
        Action::Keep
    } else if cloud {
        Action::Strip
    } else {
        Action::Retry
    }
}

/// Whether the second try can replace the first: not stopped, not caught
/// repeating itself, and not cut by a length or spend limit (a cut answer
/// would end mid-sentence).
pub fn retry_usable(cancelled: bool, looped: bool, done_reason: Option<&str>) -> bool {
    !cancelled && !looped && !matches!(done_reason, Some("length" | "spend_limit"))
}

/// The note added to the person's message for the second try, naming the
/// alphabets that slipped in. It goes at the end of the request (after
/// the cached system prompt and history), so the engine does not read the
/// whole conversation again.
pub fn retry_rule(answer: &str, allowed: &Allowed) -> String {
    let mut found: Vec<&str> = Vec::new();
    outside_code(answer, |c| {
        if allowed.rejects(c) {
            if let Some(name) = script_of(c).map(Script::name) {
                if !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    });
    format!(
        "\n\n(Responda no idioma desta conversa, sem palavras em {}.)",
        found.join(", ")
    )
}

/// The answer without the foreign runs (code blocks untouched), with the
/// spaces around them tidied.
pub fn strip_foreign(answer: &str, allowed: &Allowed) -> String {
    let mut out = String::with_capacity(answer.len());
    for (i, part) in answer.split("```").enumerate() {
        if i > 0 {
            out.push_str("```");
        }
        if i % 2 == 1 {
            out.push_str(part);
            continue;
        }
        let kept: String = part.chars().filter(|c| !allowed.rejects(*c)).collect();
        out.push_str(&tidy(&kept));
    }
    out
}

/// "limite de  ." → "limite de.": double spaces and spaces before
/// punctuation left by a removed word.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == ' ' && out.ends_with(' ') {
            continue;
        }
        if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')') && out.ends_with(' ') {
            out.pop();
        }
        out.push(c);
    }
    out
}

/// The content to keep: the second try when it came back clean, otherwise
/// the answer (the second try if there was one) without the foreign runs and
/// with a notice. `retry` is `None` when the second try failed or was
/// stopped.
pub fn settle(first: &str, retry: Option<&str>, allowed: &Allowed) -> String {
    match retry.filter(|r| !r.trim().is_empty()) {
        Some(r) if !trips(r, allowed) => r.to_string(),
        Some(r) => format!("{}{STRIPPED_NOTICE}", strip_foreign(r, allowed).trim_end()),
        None => format!(
            "{}{STRIPPED_NOTICE}",
            strip_foreign(first, allowed).trim_end()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(user: &str) -> Allowed {
        Allowed::new(user, &[])
    }

    fn trips_for(answer: &str, user: &str) -> bool {
        trips(answer, &only(user))
    }

    #[test]
    fn detects_foreign_words_the_person_did_not_use() {
        let user = only("qual o limite de requisições?");
        assert_eq!(foreign_chars("O limite de 速率 é 60 por minuto.", &user), 2);
        assert!(trips_for("Привет, tudo bem?", "oi"));
        assert!(trips_for("こんにちは", "oi"));
        assert!(trips_for("안녕하세요", "oi"));
        assert!(!trips_for("Olá! Tudo bem? Café, ação, ñ, ü.", "oi"));
    }

    #[test]
    fn the_persons_own_script_and_language_questions_are_fine() {
        assert!(!trips_for("你好 quer dizer olá.", "o que significa 你好?"));
        assert!(!trips_for(
            "Em japonês: ありがとう (arigatou).",
            "como se diz obrigado em japonês?"
        ));
        assert!(!trips_for("Привет = oi", "traduza oi para o russo"));
        // Code blocks are left alone.
        assert!(!trips_for(
            "Veja:\n```python\nprint('你好')\n```\nPronto.",
            "oi"
        ));
    }

    #[test]
    fn the_rest_of_the_conversation_counts() {
        // A chat in Russian: "ok, continue" has no Cyrillic, earlier turns do.
        let russian = Allowed::new("ok, continue", &["Привет, как дела?", "Хорошо!"]);
        assert!(!trips("Конечно, продолжаю.", &russian));
        // A Japanese video transcript or a Chinese PDF the model read.
        let video = Allowed::new("resuma este vídeo", &["[Transcrição] 東京の天気"]);
        assert!(!trips("O vídeo fala do tempo em 東京.", &video));
        // Kana in the context does not allow Hangul.
        assert!(trips("O vídeo diz 안녕.", &video));
    }

    #[test]
    fn decision_retries_local_and_strips_cloud() {
        let user = only("oi");
        assert_eq!(decide("Olá!", &user, false), Action::Keep);
        assert_eq!(decide("Olá 你好", &user, false), Action::Retry);
        assert_eq!(decide("Olá 你好", &user, true), Action::Strip);
        assert!(retry_usable(false, false, Some("stop")));
        assert!(retry_usable(false, false, None));
        assert!(!retry_usable(true, false, None));
        assert!(!retry_usable(false, true, None));
        assert!(!retry_usable(false, false, Some("length")));
        assert!(!retry_usable(false, false, Some("spend_limit")));
    }

    #[test]
    fn retry_rule_names_what_slipped_in() {
        let rule = retry_rule("O limite de 速率 e Привет", &only("oi"));
        assert!(rule.contains("chinês") && rule.contains("cirílico"));
        assert!(!rule.contains("coreano"));
    }

    #[test]
    fn stripping_removes_the_runs_and_tidies_spaces() {
        let oi = only("oi");
        assert_eq!(
            strip_foreign("O limite de 速率 é alto.", &oi),
            "O limite de é alto."
        );
        assert_eq!(strip_foreign("Use o 速率.", &oi), "Use o.");
        let code = "```\nx = '你好'\n```";
        assert_eq!(strip_foreign(code, &oi), code);
    }

    #[test]
    fn settle_prefers_a_clean_retry_then_strips() {
        let user = only("oi");
        assert_eq!(settle("Olá 你好", Some("Olá!"), &user), "Olá!");
        let stripped = settle("Olá 你好", Some("Oi 速率"), &user);
        assert!(stripped.starts_with("Oi"));
        assert!(stripped.ends_with(STRIPPED_NOTICE));
        assert!(!trips(&stripped, &user));
        let failed = settle("Olá 你好 mundo", None, &user);
        assert!(failed.starts_with("Olá mundo"));
        assert!(failed.ends_with(STRIPPED_NOTICE));
        // An empty retry is no answer.
        assert!(settle("Olá 你好", Some("  "), &user).starts_with("Olá"));
    }
}
