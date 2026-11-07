//! Technical names whisper mishears ("Cloud codo", "Chat de Petri"):
//! the initial prompt that biases the spelling, a deterministic correction
//! table, and the guard for an optional model correction.

/// whisper.cpp's initial prompt: a natural sentence with the names, so the
/// decoder prefers these spellings. Short (the prompt takes context).
pub const VOCABULARY_PROMPT: &str = "Conversa sobre o BURO e o BURO IA, o Claude e o Claude Code, \
o ChatGPT, a API, os LLMs, o Ollama, uma skill, um plugin e as limitações de cada um.";

/// Mishearings fixed after transcription. Only multi-word or unambiguous
/// phrases: a single word like "cloud", "pi" or "imitações" is a real word
/// too and is never touched. Words are matched case-insensitively, whole,
/// with any whitespace between them.
const FIXES: &[(&[&str], &str)] = &[
    (&["chat", "de", "petri"], "ChatGPT"),
    (&["chat", "de", "pt"], "ChatGPT"),
    (&["chat", "gpt"], "ChatGPT"),
    (&["chatgpt"], "ChatGPT"),
    (&["bulu", "ia"], "BURO IA"),
    (&["bulú", "ia"], "BURO IA"),
    (&["ború", "ia"], "BURO IA"),
    (&["boru", "ia"], "BURO IA"),
    (&["buru", "ia"], "BURO IA"),
    (&["burô", "ia"], "BURO IA"),
    (&["buro", "ia"], "BURO IA"),
    (&["yuburuya"], "BURO IA"),
    (&["cloud", "code"], "Claude Code"),
    (&["cloud", "codo"], "Claude Code"),
    (&["cloud", "codi"], "Claude Code"),
    (&["claude", "codo"], "Claude Code"),
    (&["claude", "codi"], "Claude Code"),
    (&["claude", "code"], "Claude Code"),
    (&["clode", "code"], "Claude Code"),
];

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Length in chars of `words` matched at `chars[at..]`, or `None`.
fn match_at(chars: &[char], at: usize, words: &[&str]) -> Option<usize> {
    let mut i = at;
    for (n, word) in words.iter().enumerate() {
        if n > 0 {
            let start = i;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            if i == start {
                return None;
            }
        }
        for w in word.chars() {
            if chars.get(i).map(|c| lower(*c)) != Some(w) {
                return None;
            }
            i += 1;
        }
    }
    // Whole words only: "chatgpts" or "cloud codos" are left alone.
    if chars.get(i).is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    Some(i - at)
}

/// Applies the correction table, keeping everything around the names.
pub fn fix_names(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let word_start = i == 0 || !chars[i - 1].is_alphanumeric();
        let hit = if word_start {
            FIXES
                .iter()
                .filter_map(|(words, to)| match_at(&chars, i, words).map(|n| (n, *to)))
                .max_by_key(|(n, _)| *n)
        } else {
            None
        };
        match hit {
            Some((n, to)) => {
                out.push_str(to);
                i += n;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Word-level edit distance (insertions, deletions, substitutions).
fn word_distance(a: &[String], b: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, wa) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, wb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(wa != wb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Words a name fix may bring in (lowercase). Any other new word means
/// the model rewrote or answered instead of fixing a name.
const NAME_WORDS: &[&str] = &[
    "buro",
    "ia",
    "claude",
    "code",
    "api",
    "apis",
    "llm",
    "llms",
    "chatgpt",
    "gpt",
    "skill",
    "skills",
    "plugin",
    "plugins",
    "ollama",
    "limitação",
    "limitações",
];

/// Whether a model's correction of `original` only fixed a few names: it
/// may change at most 40% of the words (at least 3, enough for
/// "Chat de Petri" → "ChatGPT"), its length stays within 30%, and every
/// word it adds is a technical name. Anything else (a rewrite, an answer,
/// a translation, even a short one) is refused.
pub fn accept_correction(original: &str, corrected: &str) -> bool {
    let (a, b) = (words(original), words(corrected));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let (la, lb) = (
        original.chars().count() as f64,
        corrected.chars().count() as f64,
    );
    if lb < la * 0.7 || lb > la * 1.3 + 4.0 {
        return false;
    }
    // Words of the correction not in the original (counting repeats).
    let mut pool = a.clone();
    for w in &b {
        match pool.iter().position(|x| x == w) {
            Some(i) => {
                pool.swap_remove(i);
            }
            None if NAME_WORDS.contains(&w.as_str()) => {}
            None => return false,
        }
    }
    word_distance(&a, &b) <= (a.len() * 2 / 5).max(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_known_mishearings() {
        let cases = [
            ("abre o Chat de Petri pra mim", "abre o ChatGPT pra mim"),
            ("o bulu ia é local", "o BURO IA é local"),
            ("Ború IA, oi", "BURO IA, oi"),
            ("yuburuya funciona", "BURO IA funciona"),
            (
                "uso o cloud codo no terminal",
                "uso o Claude Code no terminal",
            ),
            ("Cloud Code.", "Claude Code."),
            ("CLOUD   codo", "Claude Code"),
            ("chat gpt ou claude code?", "ChatGPT ou Claude Code?"),
        ];
        for (input, want) in cases {
            assert_eq!(fix_names(input), want, "{input}");
        }
    }

    #[test]
    fn leaves_single_ambiguous_words_alone() {
        for keep in [
            "a cloud da empresa caiu",
            "o número pi",
            "as imitações eram boas",
            "um codo de pano",
            "o buro é lento",
            "cloudcode junto",
            "chatgpts",
            "cloud codos",
            "",
        ] {
            assert_eq!(fix_names(keep), keep, "{keep}");
        }
    }

    #[test]
    fn keeps_unicode_around_the_fix() {
        assert_eq!(
            fix_names("Ação: chat de petri — ótimo"),
            "Ação: ChatGPT — ótimo"
        );
    }

    #[test]
    fn prompt_names_the_vocabulary() {
        for w in [
            "BURO IA",
            "Claude Code",
            "ChatGPT",
            "API",
            "LLMs",
            "limitações",
        ] {
            assert!(VOCABULARY_PROMPT.contains(w), "{w}");
        }
    }

    #[test]
    fn accepts_a_few_name_fixes() {
        assert!(accept_correction(
            "eu uso o cloud codo e o chat de petri todo dia no trabalho",
            "eu uso o Claude Code e o ChatGPT todo dia no trabalho"
        ));
        assert!(accept_correction(
            "quais as imitações dos LMS",
            "quais as limitações dos LLMs"
        ));
    }

    #[test]
    fn refuses_rewrites_answers_and_empties() {
        let original = "me explica como funciona a peri do cloud para mandar mensagens";
        assert!(!accept_correction(original, ""));
        assert!(!accept_correction("", "algo"));
        assert!(!accept_correction(
            original,
            "Claro! A API do Claude permite enviar mensagens usando uma chave e um endpoint HTTP."
        ));
        assert!(!accept_correction(
            original,
            "explain how the Claude API works for sending messages"
        ));
        assert!(!accept_correction(original, "API Claude"));
    }

    #[test]
    fn refuses_short_rewrites() {
        for (said, reply) in [
            ("abre o navegador", "Abrindo o navegador"),
            ("abre o navegador", "Claro, já abro"),
            ("toca uma música", "toca outra música"),
            ("que horas são agora", "agora são três horas"),
            ("manda pro cloud", "manda pro Cloudflare"),
        ] {
            assert!(!accept_correction(said, reply), "{said} → {reply}");
        }
    }

    #[test]
    fn accepts_short_name_fixes() {
        assert!(accept_correction(
            "abre o chat de petri agora",
            "abre o ChatGPT agora"
        ));
        assert!(accept_correction(
            "usa a peri do cloud",
            "usa a API do Claude"
        ));
        assert!(accept_correction("abre o yuburuya", "abre o BURO IA"));
    }
}
