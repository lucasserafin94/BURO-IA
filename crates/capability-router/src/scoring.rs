//! How sure the router is about a media request (image, image edit, video).
//!
//! The keyword rules fire on a create verb and a media noun anywhere in the
//! text, so a message that *describes* the app ("o BURO pode criar imagens,
//! vídeos…") used to start a video by itself. Here the wording is checked:
//! descriptions, negated verbs, how-to questions and long messages that list
//! several abilities are conversation; a short direct request is high
//! confidence; polite questions, conditionals and mid-length messages are
//! in between (the app asks before doing anything costly).

use super::{any, classify_rules, non_media_rules, normalize, AttachmentKind, Intent};
use super::{CODING, IMAGE_NOUNS, VAGUE_TAIL, VIDEO_NOUNS};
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
    score_media(message, intent, attachments).0
}

/// Why the rules did not keep a media request they saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnedDown {
    /// A description of the app, a negated verb, a how-to or ability
    /// question: never an action, the model is not asked.
    OnPurpose,
    /// A long message naming several abilities, text about a video (a
    /// script, a caption, code), a video someone saw: the loaded model may
    /// still find a request in it.
    Unsure,
}

/// Whether (and why) the rules turned down a media request they saw.
pub(crate) fn turned_down(message: &str, attachments: &[AttachmentKind]) -> Option<TurnedDown> {
    let intent = classify_rules(message, attachments);
    if !is_media(intent) {
        return None;
    }
    score_media(message, intent, attachments).1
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
/// Ability verbs that are never an imperative: "BURO pode criar imagens"
/// describes, "Buro gera uma imagem" (a dictated vocative) asks.
const STATEMENT_VERBS: &[&str] = &[
    "pode", "podera", "consegue", "vai", "tem", "e", "deve", "deveria", "sabe", "permite", "can",
    "will", "does", "has", "is",
];
/// "sistema" and "programa" are common words: only these make them the app.
const MODAL_VERBS: &[&str] = &[
    "pode", "podera", "consegue", "deve", "deveria", "sabe", "permite", "can",
];
/// A modal that, with "um vídeo de…", asks the assistant for one thing
/// ("o BURO pode gerar um vídeo de um gato pra mim?").
const ASKING_MODALS: &[&str] = &[
    "pode",
    "poderia",
    "podia",
    "consegue",
    "conseguiria",
    "can",
    "could",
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
/// imagens e vídeos", "a ideia é que…": a statement about the app. Only the
/// words before the media noun count ("uma imagem do sistema solar", "um
/// vídeo de uma bailarina enquanto ela faz um giro" are requests).
/// `one_thing`: the noun is "um vídeo"/"uma imagem" with a subject, so a
/// modal asks for it instead of describing an ability.
fn describes_the_app(head_t: &str, head: &[Vec<&str>], one_thing: bool) -> bool {
    if any(head_t, ABOUT_THE_APP) {
        return true;
    }
    head.iter().enumerate().any(|(c, clause)| {
        clause.iter().enumerate().any(|(i, w)| {
            let next = &clause[i + 1..clause.len().min(i + 4)];
            if PRONOUNS.contains(w) {
                return next.iter().any(|n| THIRD_PERSON_CREATE.contains(n));
            }
            if !APP_SUBJECTS.contains(w) {
                return false;
            }
            let verbs: &[&str] = match *w {
                "sistema" | "programa" => MODAL_VERBS,
                // The first word of the message is a vocative unless a
                // statement verb follows ("Buro gera uma imagem…" asks).
                _ if c == 0 && i == 0 => STATEMENT_VERBS,
                _ => ABILITY_VERBS,
            };
            match next.iter().find(|n| verbs.contains(n)) {
                Some(v) => !(one_thing && ASKING_MODALS.contains(v)),
                None => false,
            }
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
    "nao", "nunca", "jamais", "nem", "don", "dont", "never", "not", "doesn",
];
/// Words that may sit between a negation and the verb it negates ("não
/// quero que você gere", "você não vai criar"). Any other word means the
/// negation is about something else ("não gostei gera outra").
const NEGATION_BRIDGE: &[&str] = &[
    "vai", "va", "quero", "que", "voce", "vc", "me", "te", "precisa", "deve", "deveria", "e",
    "pra", "para", "mais", "eu", "mesmo", "nada", "t", "will", "you", "want", "need", "should",
    "i", "to", "ever",
];
/// Modals that make a negated verb a polite question ("você não pode
/// criar…?", "não dá pra você gerar…?").
const NEGATED_MODALS: &[&str] = &[
    "pode",
    "poderia",
    "podia",
    "da",
    "consegue",
    "conseguiria",
    "can",
    "could",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Negation {
    /// A create verb said plainly (or no create verb negated).
    None,
    /// "Não crie", "nunca gere", "não quero que você gere".
    Refused,
    /// "Você não pode criar…?", "por que você não gera…": a request.
    Polite,
}

/// Whether the create verbs are negated: every one of them for a refusal
/// ("crie um vídeo sem som" is not: "sem" never negates a verb).
/// `one_question`: the message is a single question.
fn negation(words: &[Vec<&str>], one_question: bool) -> Negation {
    let mut refused = false;
    let mut polite = false;
    for clause in words {
        for (i, w) in clause.iter().enumerate() {
            if !CREATE_WORDS.contains(w) {
                continue;
            }
            let wish = *w == "quero" || *w == "want";
            let start = i.saturating_sub(4);
            let Some(j) = clause[start..i]
                .iter()
                .rposition(|p| NEGATIONS.contains(p))
                .map(|j| start + j)
            else {
                if !wish {
                    // A create verb said plainly: the request stands.
                    return Negation::None;
                }
                continue;
            };
            let bridge = &clause[j + 1..i];
            let before = &clause[..j];
            let why = before.contains(&"porque")
                || before.contains(&"why")
                || before.windows(2).any(|p| p == ["por", "que"]);
            if why || one_question || bridge.iter().any(|b| NEGATED_MODALS.contains(b)) {
                polite = true;
            } else if bridge.iter().all(|b| NEGATION_BRIDGE.contains(b)) {
                refused = true;
            } else if !wish {
                // "Não gostei gera outra": the negation is about something else.
                return Negation::None;
            }
        }
    }
    if polite {
        Negation::Polite
    } else if refused {
        Negation::Refused
    } else {
        Negation::None
    }
}

const HOW_TO: &[&str] = &[
    " como faco",
    " como eu faco",
    " como faz ",
    " como fazer",
    " como posso",
    " como eu posso",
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

/// Text a create verb can ask for about a video or an image ("um roteiro
/// para um vídeo", "uma função que gera uma imagem"): not a media request.
const TEXT_OBJECTS: &[&str] = &[
    "roteiro",
    "roteiros",
    "legenda",
    "legendas",
    "titulo",
    "titulos",
    "descricao",
    "funcao",
    "script",
    "codigo",
    "prompt",
    "prompts",
    "texto",
    "resumo",
    "sinopse",
    "letra",
    "post",
    "tutorial",
    "artigo",
    "historia",
    "ideias",
    "slogan",
    "caption",
    "title",
    "description",
    "function",
    "code",
    "summary",
    "story",
];
/// What links that text to the media noun ("roteiro para um vídeo").
const TEXT_LINKS: &[&str] = &[
    "para", "pra", "pro", "de", "do", "da", "sobre", "em", "que", "for", "of", "about", "in",
    "that",
];
/// A video or picture someone saw or sent: telling, not asking.
const NARRATIVE: &[&str] = &[
    "vi", "assisti", "assistiu", "viu", "vimos", "gravei", "gravou", "postei", "postou", "mandou",
    "mandei", "recebi", "recebeu", "ontem", "saw", "watched", "seen",
];

/// The words before the media noun ask for text about it.
fn asks_for_text(head: &[Vec<&str>]) -> bool {
    head.iter().any(|clause| {
        clause
            .windows(2)
            .any(|p| TEXT_OBJECTS.contains(&p[0]) && TEXT_LINKS.contains(&p[1]))
    })
}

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
                .map(|(i, _)| {
                    // To the end of the word ("video" in "videos"); a needle
                    // ending in a space ("foto ") stops before it.
                    let end = i + needle.trim_end().len();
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

/// The subject of the request: what follows the media noun, to the end of
/// the message, so later sentences (a style, a detail) are kept ("crie um
/// vídeo de um gato pulando." -> "um gato pulando"). An edit is the whole
/// instruction ("remova o fundo desta foto e coloque uma praia"). `None`
/// when nothing concrete follows ("crie um vídeo").
fn subject(message: &str, intent: Intent) -> Option<String> {
    if intent == Intent::ImageEditing {
        let s = message.trim();
        return (!s.is_empty()).then(|| cap(s, MAX_PROMPT_CHARS));
    }
    let (n, map) = normalize_mapped(message);
    let start = match first_noun(&n, nouns(intent)) {
        Some((_, end)) => map[end],
        None => return None,
    };
    let mut s = message[start..]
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

/// `message` without the parts that name an image or a video: its
/// sentences (`whole_sentences`) or its clauses.
fn without_media(message: &str, whole_sentences: bool) -> String {
    let split: &[char] = if whole_sentences {
        &['.', '!', '?', '\n']
    } else {
        &[',', '.', ';', '!', '?', ':', '\n']
    };
    message
        .split(split)
        .filter(|part| {
            let t = format!(" {} ", normalize(part));
            !any(&t, IMAGE_NOUNS) && !any(&t, VIDEO_NOUNS)
        })
        .collect::<Vec<_>>()
        .join(". ")
}

/// Some sentence asks directly: a direct verb or wish before the media noun
/// in that sentence ("Oi BURO. Crie um vídeo de um gato…").
fn some_sentence_direct(n: &str, intent: Intent) -> bool {
    n.split(['.', '!', '?', '\n'])
        .any(|s| first_noun(s, nouns(intent)).is_some_and(|(start, _)| direct(&s[..start])))
}

fn score_media(
    message: &str,
    intent: Intent,
    attachments: &[AttachmentKind],
) -> (Classification, Option<TurnedDown>) {
    let n = normalize(message);
    let spaced = |s: &str| format!(" {} ", s.replace(['?', '!', ',', '.', ':', ';'], " "));
    let t = spaced(&n);
    let words = clauses(&n);
    let head = match first_noun(&n, nouns(intent)) {
        Some((start, _)) => &n[..start],
        None => n.as_str(),
    };
    let head_t = spaced(head);
    let head_words = clauses(head);
    // Not a media request after all: what the other rules say about the
    // rest of the message ("não gere imagem, liste os arquivos" is still a
    // computer task). A description drops its sentences, the rest their
    // clauses that name the media.
    let turn_down = |why: TurnedDown, rest: &str| {
        let other = non_media_rules(rest, attachments);
        let confidence = if other == Intent::Conversation {
            TURNED_DOWN
        } else {
            DEFAULT
        };
        (
            Classification {
                intent: other,
                confidence,
                extracted_prompt: None,
            },
            Some(why),
        )
    };
    let chars = message.chars().count();
    let sentence_count = sentences(message);
    let question = message.contains('?');
    let subject = subject(message, intent);
    let one_thing = subject.is_some()
        && matches!(
            head_words.last().and_then(|c| c.last()),
            Some(&("um" | "uma" | "a" | "an"))
        );
    let negated = negation(&words, question && sentence_count == 1);
    // Only what comes before the media noun: "crie um vídeo mostrando como
    // fazer pão" is a request.
    if describes_the_app(&head_t, &head_words, one_thing)
        || negated == Negation::Refused
        || any(&head_t, HOW_TO)
    {
        let describes = describes_the_app(&head_t, &head_words, one_thing);
        return turn_down(TurnedDown::OnPurpose, &without_media(message, describes));
    }
    // "Escreva um roteiro para um vídeo", "crie uma função em Python que
    // gera uma imagem", "eu vi um vídeo de um gato ontem".
    let is_direct = direct(head);
    if asks_for_text(&head_words)
        || any(&head_t, CODING)
        || (!is_direct && head_words.iter().flatten().any(|w| NARRATIVE.contains(w)))
    {
        // The whole message: "crie uma função que gera uma imagem" is code.
        return turn_down(TurnedDown::Unsure, message);
    }
    let families = FAMILIES.iter().filter(|f| any(&t, f)).count();
    let long = chars > LONG_CHARS || sentence_count > 2;
    if long && families >= 2 && !some_sentence_direct(&n, intent) {
        return turn_down(TurnedDown::Unsure, &without_media(message, true));
    }
    // "Você consegue criar vídeos?", "dá para criar vídeo?": about the
    // ability, nothing to make.
    if subject.is_none() && (question || any(&t, ABILITY_QUESTION)) {
        return turn_down(TurnedDown::OnPurpose, &without_media(message, false));
    }
    let confidence = if any(&t, CONDITIONAL) {
        UNSURE
    } else if negated == Negation::Polite
        || question
        || any(&head_t, POLITE_WORDS)
        || any(&t, ABILITY_QUESTION)
    {
        POLITE
    } else if subject.is_none() || chars > SHORT_CHARS || sentence_count > 2 {
        UNSURE
    } else if is_direct || head.trim().is_empty() {
        DIRECT
    } else {
        POLITE
    };
    let fallback = || Some(cap(message.trim(), MAX_PROMPT_CHARS));
    (
        Classification {
            intent,
            confidence,
            extracted_prompt: subject.or_else(fallback),
        },
        None,
    )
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
