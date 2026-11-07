//! How sure the router is about a media request (image, image edit, video).
//!
//! The keyword rules fire on a create verb and a media noun anywhere in the
//! text, so a message that *describes* the app ("o BURO pode criar imagens,
//! vídeos…") used to start a video by itself. Here the wording is checked:
//! descriptions, negated verbs, how-to questions and long messages that list
//! several abilities are conversation; a short direct request is high
//! confidence; polite questions, conditionals and mid-length messages are
//! in between (the app asks before doing anything costly).

use super::{any, classify_rules, normalize, AttachmentKind, Intent, IMAGE_NOUNS, VAGUE_TAIL};
use super::{VIDEO_NOUNS, VIDEO_REQUEST};
use serde::Serialize;

/// The intent of a message, how sure the rules are, and what to make.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Classification {
    pub intent: Intent,
    /// 0..1. For media: >= [`HIGH_CONFIDENCE`] a short direct request,
    /// below [`CHECK_BELOW`] an ambiguous one.
    pub confidence: f32,
    /// The subject of a media request ("um gato pulando").
    pub extracted_prompt: Option<String>,
}

/// A short, direct media request.
pub const HIGH_CONFIDENCE: f32 = 0.9;
/// Below this, a loaded local model is asked to confirm a media intent.
pub const CHECK_BELOW: f32 = 0.8;
/// Longest extracted prompt, in chars.
pub const MAX_PROMPT_CHARS: usize = 300;

const DIRECT: f32 = 0.92;
const POLITE: f32 = 0.7;
const UNSURE: f32 = 0.6;
/// Confidence of a media request turned into conversation, and of every
/// non-media intent (the rules are unchanged there).
const DEFAULT: f32 = 0.9;
const TURNED_DOWN: f32 = 0.85;

/// Longer than this, or more than two sentences, is not a short request.
const SHORT_CHARS: usize = 160;
/// Longer than this (or more than two sentences) and naming two or more
/// abilities: a description, not a request.
const LONG_CHARS: usize = 280;

/// Whether an intent makes an image, edits one or makes a video.
pub fn is_media(intent: Intent) -> bool {
    matches!(
        intent,
        Intent::ImageGeneration | Intent::ImageEditing | Intent::VideoGeneration
    )
}

/// [`super::classify`] with a confidence and, for media, what to make.
pub fn classify_scored(message: &str, attachments: &[AttachmentKind]) -> Classification {
    let intent = classify_rules(message, attachments);
    if !is_media(intent) {
        return Classification {
            intent,
            confidence: DEFAULT,
            extracted_prompt: None,
        };
    }
    score_media(message, intent)
}

/// Words of each clause (split at punctuation), normalized.
fn clauses(n: &str) -> Vec<Vec<&str>> {
    n.split([',', '.', ';', '!', '?', ':', '\n'])
        .map(|c| {
            c.split(|ch: char| !ch.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|c| !c.is_empty())
        .collect()
}

fn sentences(message: &str) -> usize {
    message
        .split(['.', '!', '?', '\n'])
        .filter(|s| s.chars().any(char::is_alphanumeric))
        .count()
}

/// Who a description of the app talks about.
const APP_SUBJECTS: &[&str] = &["buro", "app", "aplicativo", "sistema", "programa"];
/// What the app "can do" in a description.
const ABILITY_VERBS: &[&str] = &[
    "pode",
    "podera",
    "consegue",
    "vai",
    "faz",
    "cria",
    "gera",
    "tem",
    "e",
    "deve",
    "deveria",
    "sabe",
    "permite",
    "produz",
    "edita",
    "roda",
    "can",
    "will",
    "does",
    "creates",
    "generates",
    "makes",
    "has",
    "is",
];
/// Third person ("ele cria imagens"): only with a create verb after it.
const PRONOUNS: &[&str] = &["ele", "ela", "it"];
const THIRD_PERSON_CREATE: &[&str] = &[
    "cria",
    "criar",
    "gera",
    "gerar",
    "faz",
    "fazer",
    "produz",
    "produzir",
    "edita",
    "editar",
    "creates",
    "generates",
    "makes",
    "make",
    "create",
    "generate",
];
/// Statements about the app's purpose.
const ABOUT_THE_APP: &[&str] = &[
    " a ideia e que",
    " a ideia e o ",
    " a ideia e ter",
    " a ideia eh",
    " a funcao de",
    " as funcoes",
    " a funcionalidade",
    " as funcionalidades",
    " the idea is",
];

/// "O BURO pode criar imagens", "o app consegue gerar vídeos?", "ele cria
/// imagens e vídeos", "a ideia é que…": a statement about the app.
fn describes_the_app(t: &str, words: &[Vec<&str>]) -> bool {
    if any(t, ABOUT_THE_APP) {
        return true;
    }
    words.iter().any(|clause| {
        clause.iter().enumerate().any(|(i, w)| {
            let next = &clause[i + 1..clause.len().min(i + 4)];
            (APP_SUBJECTS.contains(w) && next.iter().any(|n| ABILITY_VERBS.contains(n)))
                || (PRONOUNS.contains(w) && next.iter().any(|n| THIRD_PERSON_CREATE.contains(n)))
        })
    })
}

/// Words that ask to make something, for the negation check.
const CREATE_WORDS: &[&str] = &[
    "gere", "gera", "gerar", "crie", "cria", "criar", "desenhe", "desenha", "desenhar", "faca",
    "faz", "fazer", "produza", "produzir", "pinte", "pintar", "edite", "edita", "editar", "quero",
    "make", "generate", "create", "draw", "render", "paint", "edit", "want",
];
const NEGATIONS: &[&str] = &[
    "nao", "nunca", "jamais", "nem", "sem", "don", "dont", "never", "not", "doesn",
];

/// "Não crie", "nunca gere", "não quero que você gere", "você não vai
/// criar": every create verb is negated ("crie um vídeo sem som" is not:
/// the "sem" comes after the verb).
fn negated_create(words: &[Vec<&str>]) -> bool {
    let mut negated = false;
    for clause in words {
        for (i, w) in clause.iter().enumerate() {
            if !CREATE_WORDS.contains(w) {
                continue;
            }
            if clause[i.saturating_sub(4)..i]
                .iter()
                .any(|p| NEGATIONS.contains(p))
            {
                negated = true;
            } else if *w != "quero" && *w != "want" {
                // A create verb said plainly: the request stands.
                return false;
            }
        }
    }
    negated
}

const HOW_TO: &[&str] = &[
    " como faco",
    " como eu faco",
    " como faz ",
    " como fazer",
    " como posso",
    " como eu posso",
    " como se ",
    " como crio",
    " como gero",
    " como criar",
    " como gerar",
    " como edito",
    " como editar",
    " como peco",
    " how do i",
    " how can i",
    " how to ",
];
const ABILITY_QUESTION: &[&str] = &[
    " da para",
    " da pra",
    " tem como",
    " e possivel",
    " eh possivel",
    " is it possible",
];
const POLITE_WORDS: &[&str] = &[
    " pode ",
    " poderia",
    " podia ",
    " consegue",
    " conseguiria",
    " sera que",
    " gostaria",
    " could you",
    " can you",
    " would you",
    " would like",
];
const CONDITIONAL: &[&str] = &[
    " se der",
    " se puder",
    " se possivel",
    " se for possivel",
    " se conseguir",
    " se quiser",
    " talvez",
    " quem sabe",
    " if you can",
    " if possible",
    " maybe",
];
/// Abilities a description lists ("cria imagens, vídeos, programa…").
const FAMILIES: &[&[&str]] = &[
    IMAGE_NOUNS,
    VIDEO_NOUNS,
    &["codigo", "program", "codar", "script", "site "],
    &["musica", "audio", "som ", "voz "],
    &["convers", "chat"],
    &["modelo", "nuvem", "local", "locais"],
    &["internet", "pesquis", "navega"],
    &["arquivo", "pasta"],
];

/// A verb or wish that makes a request direct ("crie", "quero", "me gera").
const DIRECT_WORDS: &[&str] = &[
    "crie",
    "cria",
    "gere",
    "gera",
    "desenhe",
    "desenha",
    "faca",
    "produza",
    "pinte",
    "edite",
    "edita",
    "coloque",
    "coloca",
    "adicione",
    "transforme",
    "transforma",
    "remova",
    "mude",
    "troque",
    "deixe",
    "quero",
    "preciso",
    "make",
    "generate",
    "create",
    "draw",
    "render",
    "paint",
    "edit",
    "turn",
    "add",
    "remove",
    "want",
    "need",
];

fn nouns(intent: Intent) -> &'static [&'static str] {
    match intent {
        Intent::VideoGeneration => VIDEO_NOUNS,
        _ => IMAGE_NOUNS,
    }
}

/// Normalized text and, for each byte of it, the byte of `s` it came from.
fn normalize_mapped(s: &str) -> (String, Vec<usize>) {
    let mut out = String::new();
    let mut map = Vec::new();
    for (i, c) in s.char_indices() {
        let n = normalize(c.encode_utf8(&mut [0; 4]));
        for _ in 0..n.len() {
            map.push(i);
        }
        out.push_str(&n);
    }
    map.push(s.len());
    (out, map)
}

/// The first media noun at a word start: (start, end) bytes in `n`.
fn first_noun(n: &str, needles: &[&str]) -> Option<(usize, usize)> {
    needles
        .iter()
        .flat_map(|needle| {
            n.match_indices(needle)
                .filter(|(i, _)| !n[..*i].ends_with(|c: char| c.is_alphanumeric()))
                .map(|(i, m)| {
                    // To the end of the word ("video" in "videos").
                    let end = i + m.len();
                    let rest = n[end..]
                        .find(|c: char| !c.is_alphanumeric())
                        .unwrap_or(n.len() - end);
                    (i, end + rest)
                })
                .collect::<Vec<_>>()
        })
        .min()
}

const LEADING: &[(&str, &str)] = &[
    ("de ", ""),
    ("do ", "o "),
    ("da ", "a "),
    ("dos ", "os "),
    ("das ", "as "),
    ("com ", ""),
    ("sobre ", ""),
    ("mostrando ", ""),
    ("em que ", ""),
    ("onde ", ""),
    ("of ", ""),
    ("about ", ""),
    ("with ", ""),
    ("showing ", ""),
];
const TRAILING: &[&str] = &[
    "por favor",
    "pra mim",
    "para mim",
    "agora",
    "please",
    "for me",
    "pfv",
    "pf",
];

/// Caps `s` at `max` chars (on a char boundary).
fn cap(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => s[..i].trim_end().to_string(),
        None => s.to_string(),
    }
}

/// The subject of the request: what follows the media noun, up to the end
/// of that sentence ("crie um vídeo de um gato pulando." → "um gato
/// pulando"). An edit without a noun ("coloque uma capa nele") is the whole
/// instruction. `None` when nothing concrete follows ("crie um vídeo").
fn subject(message: &str, intent: Intent) -> Option<String> {
    let (n, map) = normalize_mapped(message);
    let start = match first_noun(&n, nouns(intent)) {
        Some((_, end)) => map[end],
        None if intent == Intent::ImageEditing => 0,
        None => return None,
    };
    let rest = &message[start..];
    let end = rest.find(['.', '!', '?', '\n', ';']).unwrap_or(rest.len());
    let mut s = rest[..end]
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_string();
    loop {
        let lower = s.to_lowercase();
        let before = s.len();
        for (lead, repl) in LEADING {
            if lower.starts_with(lead) && s.len() > lead.len() {
                s = format!("{repl}{}", &s[lead.len()..]);
                break;
            }
        }
        let lower = s.to_lowercase();
        for tail in TRAILING {
            if lower.ends_with(tail) && s.len() > tail.len() {
                s = s[..s.len() - tail.len()]
                    .trim_end()
                    .trim_end_matches(|c: char| !c.is_alphanumeric())
                    .to_string();
                break;
            }
        }
        if s.len() == before {
            break;
        }
    }
    let concrete = normalize(&s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| !VAGUE_TAIL.contains(&w));
    concrete.then(|| cap(s.trim(), MAX_PROMPT_CHARS))
}

/// Words before the first media noun include a direct verb or wish.
fn direct(words_before: &str) -> bool {
    words_before
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| DIRECT_WORDS.contains(&w))
}

fn score_media(message: &str, intent: Intent) -> Classification {
    let n = normalize(message);
    let t = format!(" {} ", n.replace(['?', '!', ',', '.', ':', ';'], " "));
    let words = clauses(&n);
    let fallback = || Some(cap(message.trim(), MAX_PROMPT_CHARS));
    let chat = Classification {
        intent: Intent::Conversation,
        confidence: TURNED_DOWN,
        extracted_prompt: None,
    };
    let chars = message.chars().count();
    let sentence_count = sentences(message);
    let head = match first_noun(&n, nouns(intent)) {
        Some((start, _)) => &n[..start],
        None => n.as_str(),
    };
    // The first sentence is a direct request: a long message that starts
    // with "crie um vídeo de…" is a detailed request, not a description.
    let first_sentence_end = n.find(['.', '!', '?', '\n']).unwrap_or(n.len());
    let starts_direct = head.len() <= first_sentence_end && direct(head);
    let families = FAMILIES.iter().filter(|f| any(&t, f)).count();
    let long = chars > LONG_CHARS || sentence_count > 2;
    if describes_the_app(&t, &words)
        || negated_create(&words)
        || any(&t, HOW_TO)
        || (long && families >= 2 && !starts_direct)
    {
        return chat;
    }
    let subject = subject(message, intent);
    let question = message.contains('?');
    // "Você consegue criar vídeos?", "dá para criar vídeo?": about the
    // ability, nothing to make.
    if subject.is_none() && (question || any(&t, ABILITY_QUESTION)) {
        return chat;
    }
    let confidence = if any(&t, CONDITIONAL) {
        UNSURE
    } else if question || any(&t, POLITE_WORDS) || any(&t, ABILITY_QUESTION) {
        POLITE
    } else if subject.is_none() || chars > SHORT_CHARS || sentence_count > 2 {
        UNSURE
    } else if direct(head) || any(&t, VIDEO_REQUEST) {
        DIRECT
    } else {
        POLITE
    };
    Classification {
        intent,
        confidence,
        extracted_prompt: subject.or_else(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(m: &str) -> Option<String> {
        classify_scored(m, &[]).extracted_prompt
    }

    #[test]
    fn the_subject_is_what_follows_the_noun() {
        assert_eq!(
            prompt("crie um vídeo de um gato pulando.").as_deref(),
            Some("um gato pulando")
        );
        assert_eq!(
            prompt("você poderia gerar uma imagem do mar?").as_deref(),
            Some("o mar")
        );
        assert_eq!(
            prompt("Gere uma imagem de um café, por favor").as_deref(),
            Some("um café")
        );
        assert_eq!(
            prompt("Generate an image of a dog").as_deref(),
            Some("a dog")
        );
        // Nothing concrete: the trimmed message.
        assert_eq!(
            prompt("  crie um vídeo  ").as_deref(),
            Some("crie um vídeo")
        );
    }

    #[test]
    fn long_prompts_are_capped_on_a_char_boundary() {
        let long = format!("crie uma imagem de {}", "ação ".repeat(200));
        let p = classify_scored(&long, &[])
            .extracted_prompt
            .unwrap_or_default();
        assert!(p.chars().count() <= MAX_PROMPT_CHARS);
    }

    #[test]
    fn non_media_intents_keep_a_default_confidence() {
        let c = classify_scored("oi, tudo bem?", &[]);
        assert_eq!(c.intent, Intent::Conversation);
        assert!(c.confidence >= HIGH_CONFIDENCE);
        assert_eq!(c.extracted_prompt, None);
    }
}
