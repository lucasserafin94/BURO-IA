//! Skills. A skill is a reliable path for a kind of request, chosen by
//! rules (not by the model), so it works the same with a 3B or a 30B model:
//!
//! - **Built-in** skills are pipelines BURO runs itself (read a YouTube
//!   transcript, read a web page, open a site); the model only writes the
//!   final answer from what BURO gathered.
//! - **Instruction** skills add focused instructions for one kind of task
//!   (translate, proofread, write an e-mail). Users can create their own.
//!
//! Skills in the SKILL.md format of other programs are something else: the
//! model reads them, and they are not trusted ([`skill_md`]).

pub mod skill_md;

use buro_capability_router::{normalize, AttachmentKind};
use serde::{Deserialize, Serialize};

/// A pipeline implemented by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Builtin {
    YoutubeSummary,
    PageSummary,
    OpenSite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Requirement {
    /// Internet access set to "Total" (opening pages).
    InternetFull,
    /// A Chromium browser on this machine.
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    /// Set for pipelines the app runs.
    pub builtin: Option<Builtin>,
    /// Extra instructions for the model (instruction skills).
    pub instructions: String,
    /// Phrases (any of) that activate the skill, matched without accents.
    pub triggers: Vec<String>,
    /// For built-ins that need a link in the message.
    pub needs_url: bool,
    /// Needs an attached document (text, code or PDF).
    pub needs_document: bool,
    pub requires: Vec<Requirement>,
    pub examples: Vec<String>,
    /// Shipped with BURO (vs. created by the user).
    pub official: bool,
}

impl Default for Skill {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: String::new(),
            category: "Geral".into(),
            builtin: None,
            instructions: String::new(),
            triggers: Vec::new(),
            needs_url: false,
            needs_document: false,
            requires: Vec::new(),
            examples: Vec::new(),
            official: false,
        }
    }
}

/// The skill chosen for a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMatch {
    pub skill: Skill,
    /// The first link in the message, when the skill uses one.
    pub url: Option<String>,
}

/// Skills shipped with BURO.
pub fn catalog() -> Vec<Skill> {
    serde_json::from_str(include_str!("catalog.json")).unwrap_or_default()
}

/// IDs enabled on a fresh install.
pub fn default_enabled() -> Vec<String> {
    catalog().into_iter().map(|s| s.id).collect()
}

/// Endings that make a bare word a web address ("iptvburo.com"); file
/// names ("notas.txt") never match.
const WEB_TLDS: &[&str] = &[
    "com", "net", "org", "br", "io", "dev", "app", "ai", "gov", "edu", "info", "tv", "me", "co",
    "pt", "us", "uk", "de", "site", "online", "store", "tech", "xyz",
];

/// First link in the text: http(s), "www." or a bare domain with a known
/// ending. Always returned with a scheme.
pub fn first_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| {
                matches!(
                    c,
                    '<' | '>' | '(' | ')' | '"' | '\'' | ',' | '.' | ';' | ':' | '!' | '?'
                )
            })
        })
        .find_map(|w| {
            let l = w.to_ascii_lowercase();
            if (l.starts_with("https://") || l.starts_with("http://")) && w.len() > 10 {
                return Some(w.to_string());
            }
            if w.contains('@') || w.len() < 5 {
                return None;
            }
            let host = l.split('/').next().unwrap_or_default();
            let labels: Vec<&str> = host.split('.').collect();
            let valid = labels.len() >= 2
                && labels.iter().all(|p| {
                    !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
                && labels.last().is_some_and(|t| WEB_TLDS.contains(t));
            (valid || (l.starts_with("www.") && labels.len() >= 3)).then(|| format!("https://{w}"))
        })
}

pub fn is_youtube(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    let host = l
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("");
    let host = host.trim_start_matches("www.").trim_start_matches("m.");
    (host == "youtube.com"
        && (l.contains("/watch") || l.contains("/shorts/") || l.contains("/live/")))
        || host == "youtu.be"
}

/// True when `needle` occurs in `hay` starting at a word: "revisa" matches
/// "revisar" but not "previsao".
pub fn contains_at_word(hay: &str, needle: &str) -> bool {
    !needle.trim().is_empty()
        && hay.match_indices(needle).any(|(i, _)| {
            needle.starts_with(|c: char| !c.is_alphanumeric())
                || !hay[..i].ends_with(|c: char| c.is_alphanumeric())
        })
}

/// Words of a request to act on the computer (a folder path, the terminal,
/// running a program). Writing skills only answer with text, so they must
/// not take these: "rode o teste no terminal e, se falhar, corrija o
/// defeito" went to the proofreader and nothing was run or fixed.
fn acts_on_computer(original: &str, normalized: &str) -> bool {
    let path = original.contains(":\\") || original.contains(":/") && !original.contains("://");
    path || [
        " terminal ",
        " no terminal",
        " powershell",
        " prompt de comando",
        " rode ",
        " rodar ",
        " execute ",
        " executar ",
        " na pasta ",
        " da pasta ",
        " o arquivo ",
        " os arquivos ",
    ]
    .iter()
    .any(|w| normalized.contains(w))
}

/// Correction verbs that say nothing about *what* to correct: "corrija"
/// fits a text and a sum alike.
const GENERIC_FIX: &[&str] = &[
    "corrija",
    "corrige",
    "corrigir",
    "revise",
    "revisa",
    "revisar",
    "confira",
    "confere",
    "verifique",
];

/// Words of a calculation to check ("refaça as somas", "o orçamento"),
/// matched as whole words ("total" is not "totalmente").
const NUMBER_WORDS: &[&str] = &[
    "soma",
    "somas",
    "somar",
    "conta",
    "contas",
    "calculo",
    "calculos",
    "total",
    "totais",
    "subtotal",
    "orcamento",
    "tabela",
    "planilha",
    "valores",
    "porcentagem",
    "media",
];

/// Words that make the object a text ("revise este texto", "corrija a
/// ortografia", "revise meu e-mail"): then it is proofreading, numbers or
/// not. "resposta" is left out: "confira a tabela da resposta anterior"
/// checks numbers.
const TEXT_WORDS: &[&str] = &[
    "texto",
    "textos",
    "ortografia",
    "gramatica",
    "portugues",
    "frase",
    "frases",
    "redacao",
    "paragrafo",
    "acentuacao",
    "pontuacao",
    "concordancia",
    "escrita",
    "mensagem",
    "email",
    "mail",
    "carta",
    "legenda",
    "post",
];

/// The instruction part of a message: up to the first ':' or line break
/// after the first correction verb. What follows is usually the text to
/// fix ("corrija: nós vai pagar a conta"), whose words say nothing about
/// what kind of fix is asked.
fn instruction(normalized: &str) -> &str {
    let verb = GENERIC_FIX
        .iter()
        .filter_map(|v| {
            normalized
                .match_indices(v)
                .find(|(i, _)| !normalized[..*i].ends_with(|c: char| c.is_alphanumeric()))
                .map(|(i, _)| i)
        })
        .min()
        .unwrap_or(0);
    let end = normalized[verb..]
        .find([':', '\n'])
        .map_or(normalized.len(), |e| verb + e);
    &normalized[..end]
}

/// An equation written out ("7 + 8 = 16"): a number on each side of '='.
fn has_equation(text: &str) -> bool {
    text.match_indices('=').any(|(i, _)| {
        text[..i].trim_end().ends_with(|c: char| c.is_ascii_digit())
            && text[i + 1..]
                .trim_start()
                .starts_with(|c: char| c.is_ascii_digit())
    })
}

/// The message checks numbers (a table, sums, a budget, an equation), not
/// a text: a bare "corrija"/"revise" must not pick a writing skill.
/// "Confira a tabela de orçamento, refaça as somas… se não fechar,
/// corrija" went to the proofreader.
fn checks_numbers(normalized: &str) -> bool {
    let ask = instruction(normalized);
    let words: Vec<&str> = ask
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let numbers = words.iter().any(|w| NUMBER_WORDS.contains(w))
        || ask.contains("r$")
        || has_equation(normalized);
    numbers && !words.iter().any(|w| TEXT_WORDS.contains(w))
}

/// Picks the skill for a message among the enabled ones. Built-ins whose
/// inputs are present win over instruction skills; `None` = no skill.
pub fn match_skill(
    message: &str,
    attachments: &[AttachmentKind],
    enabled: &[Skill],
) -> Option<SkillMatch> {
    let t = format!(" {} ", normalize(message));
    let url = first_url(message);
    let has_doc = attachments.contains(&AttachmentKind::Document);
    let computer = acts_on_computer(message, &t);
    let numbers = checks_numbers(&t);
    // A trigger counts unless it is a bare correction verb in a message
    // about numbers.
    let counts = |p: &String| {
        let p = normalize(p);
        contains_at_word(&t, p.as_str()) && !(numbers && GENERIC_FIX.contains(&p.trim()))
    };

    // A YouTube link always goes to the video pipeline: whatever the user
    // asks about it ("resuma", "do que fala", "transcreva"), it needs the
    // transcript.
    if let Some(u) = url.as_deref().filter(|u| is_youtube(u)) {
        if let Some(s) = enabled
            .iter()
            .find(|s| s.builtin == Some(Builtin::YoutubeSummary))
        {
            return Some(SkillMatch {
                skill: s.clone(),
                url: Some(u.to_string()),
            });
        }
    }
    let mut best: Option<(usize, &Skill)> = None;
    for s in enabled {
        if s.needs_url && url.is_none() || s.needs_document && !has_doc {
            continue;
        }
        if s.builtin == Some(Builtin::YoutubeSummary) {
            continue;
        }
        // A writing skill (instructions only) cannot run or change anything.
        if computer && s.builtin.is_none() && !has_doc {
            continue;
        }
        // Built-ins that take a URL also run when the message is mostly the link.
        let link_only = s.needs_url
            && url
                .as_deref()
                .is_some_and(|u| message.trim().len() <= u.len() + 25);
        if !(link_only || s.triggers.iter().any(counts)) {
            continue;
        }
        // Prefer built-ins, then the longest matching trigger.
        let longest = s
            .triggers
            .iter()
            .filter(|p| counts(p))
            .map(|p| p.len())
            .max()
            .unwrap_or(0);
        let score = longest + if s.builtin.is_some() { 1000 } else { 0 };
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, s));
        }
    }
    best.map(|(_, s)| SkillMatch {
        skill: s.clone(),
        url: if s.needs_url { url } else { None },
    })
}

/// Site name in "abra o youtube" → a URL. Unknown names become a search.
pub fn site_url(message: &str) -> Option<String> {
    if let Some(u) = first_url(message) {
        return Some(u);
    }
    const KNOWN: &[(&str, &str)] = &[
        ("youtube", "https://www.youtube.com"),
        ("google", "https://www.google.com"),
        ("gmail", "https://mail.google.com"),
        ("whatsapp", "https://web.whatsapp.com"),
        ("instagram", "https://www.instagram.com"),
        ("facebook", "https://www.facebook.com"),
        ("netflix", "https://www.netflix.com"),
        ("wikipedia", "https://pt.wikipedia.org"),
        ("github", "https://github.com"),
        ("linkedin", "https://www.linkedin.com"),
        ("mercado livre", "https://www.mercadolivre.com.br"),
        ("amazon", "https://www.amazon.com.br"),
        ("spotify", "https://open.spotify.com"),
        ("twitter", "https://x.com"),
        ("chatgpt", "https://chatgpt.com"),
        ("outlook", "https://outlook.live.com"),
        ("maps", "https://www.google.com/maps"),
    ];
    let t = normalize(message);
    if let Some((_, u)) = KNOWN.iter().find(|(k, _)| t.contains(k)) {
        return Some((*u).to_string());
    }
    // A bare domain ("abra o g1.globo.com").
    t.split_whitespace()
        .find(|w| w.contains('.') && !w.starts_with('.') && !w.ends_with('.') && w.len() > 4)
        .map(|w| format!("https://{w}"))
}

/// "Open program X" read from a message, for opening installed apps by
/// rules (Start menu entries), never through a shell command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppQuery {
    /// Words that name the program ("nvidia").
    pub words: Vec<String>,
    /// The user said "app", "programa" or "aplicativo".
    pub explicit: bool,
}

const OPEN_VERBS: &[&str] = &[
    "abra", "abre", "abrir", "inicie", "inicia", "iniciar", "execute", "executa", "executar",
    "rode", "roda", "open", "launch", "start", "run",
];
const APP_WORDS: &[&str] = &[
    "app",
    "aplicativo",
    "aplicacao",
    "programa",
    "application",
    "program",
];
const APP_FILLER: &[&str] = &[
    "o",
    "a",
    "os",
    "as",
    "um",
    "uma",
    "meu",
    "minha",
    "do",
    "da",
    "de",
    "pra",
    "para",
    "mim",
    "por",
    "favor",
    "agora",
    "ai",
    "no",
    "na",
    "pc",
    "computador",
    "the",
    "my",
    "please",
    "me",
];
/// Words that mean the target is not a program (folders, files, sites).
const NOT_APP: &[&str] = &[
    "pasta",
    "arquivo",
    "arquivos",
    "site",
    "pagina",
    "link",
    "url",
    "navegador",
    "folder",
    "file",
    "website",
    "page",
    "comando",
    "terminal",
];

pub fn app_query(message: &str) -> Option<AppQuery> {
    if first_url(message).is_some() || message.chars().count() > 80 {
        return None;
    }
    let n = normalize(message);
    let words: Vec<&str> = n
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    // The verb comes first, after at most a polite lead ("buro, por favor").
    let verb = words.iter().take(4).position(|w| OPEN_VERBS.contains(w))?;
    let rest = &words[verb + 1..];
    if rest.iter().any(|w| NOT_APP.contains(w)) {
        return None;
    }
    let explicit = rest.iter().any(|w| APP_WORDS.contains(w));
    let named: Vec<String> = rest
        .iter()
        .filter(|w| !APP_WORDS.contains(w) && !APP_FILLER.contains(w))
        .map(|w| w.to_string())
        .collect();
    if named.is_empty() || named.len() > 5 {
        return None;
    }
    Some(AppQuery {
        words: named,
        explicit,
    })
}

/// Indices of the programs whose names contain every query word, best
/// first (more words of the message in the name, then the shorter name).
pub fn rank_apps(query: &AppQuery, names: &[String]) -> Vec<usize> {
    let mut hits: Vec<(usize, usize, usize)> = names
        .iter()
        .enumerate()
        .filter_map(|(i, name)| {
            let n = normalize(name);
            let name_words: Vec<&str> = n
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            let all = query
                .words
                .iter()
                .all(|q| name_words.iter().any(|w| w.starts_with(q.as_str())));
            if !all {
                return None;
            }
            let bonus = usize::from(query.explicit && name_words.contains(&"app"));
            Some((i, query.words.len() + bonus, n.len()))
        })
        .collect();
    hits.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
    hits.into_iter().map(|h| h.0).collect()
}

/// A program named directly (the agent's `app_open`: "Spotify", "bloco de
/// notas"). Never a link, a path or a command: only a name to look up in
/// the installed programs.
pub fn app_name_query(name: &str) -> Option<AppQuery> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || first_url(name).is_some()
        || name.contains(['/', '\\', ':', ';', '|', '&', '<', '>', '"', '`', '$'])
    {
        return None;
    }
    let n = normalize(name);
    let all: Vec<String> = n
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let words: Vec<String> = all
        .iter()
        .filter(|w| !APP_WORDS.contains(&w.as_str()) && !APP_FILLER.contains(&w.as_str()))
        .cloned()
        .collect();
    // "Meu app" → nothing left: keep what was written ("App").
    let words = if words.is_empty() { all } else { words };
    if words.is_empty() || words.len() > 6 {
        return None;
    }
    Some(AppQuery {
        words,
        explicit: false,
    })
}

/// Which installed program a name means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppMatch {
    /// This one (index in the names).
    One(usize),
    /// More than one fits and none is exactly the name: ask which.
    Ambiguous(Vec<usize>),
    None,
}

/// The program `query` names among `names`: the only one that fits, or the
/// one whose name is exactly the query; otherwise the candidates, best
/// first (at most 8).
pub fn match_app(query: &AppQuery, names: &[String]) -> AppMatch {
    let ranked = rank_apps(query, names);
    match ranked.as_slice() {
        [] => AppMatch::None,
        [one] => AppMatch::One(*one),
        _ => {
            let wanted = query.words.join(" ");
            let exact = ranked.iter().copied().find(|&i| {
                normalize(&names[i])
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
                    == wanted
            });
            match exact {
                Some(i) => AppMatch::One(i),
                None => AppMatch::Ambiguous(ranked.into_iter().take(8).collect()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_named_directly() {
        let names: Vec<String> = [
            "Spotify",
            "Visual Studio Code",
            "Visual Studio 2022",
            "Word",
            "WordPad",
            "Bloco de Notas",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let m = |n: &str| match_app(&app_name_query(n).unwrap(), &names);
        assert_eq!(m("Spotify"), AppMatch::One(0));
        assert_eq!(m("spotify"), AppMatch::One(0));
        assert_eq!(m("o bloco de notas"), AppMatch::One(5));
        // "Word" is a program and the start of another: the exact one.
        assert_eq!(m("Word"), AppMatch::One(3));
        assert_eq!(m("visual studio"), AppMatch::Ambiguous(vec![1, 2]));
        assert_eq!(m("Photoshop"), AppMatch::None);
        for bad in [
            "",
            "https://example.com",
            "www.example.com",
            r"C:\Windows\System32\cmd.exe",
            "notepad; calc",
            "../evil",
            "$env:TEMP",
        ] {
            assert!(app_name_query(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn links_without_scheme() {
        assert_eq!(
            first_url("abra site www.iptvburo.com e analise").as_deref(),
            Some("https://www.iptvburo.com")
        );
        assert_eq!(
            first_url("resuma g1.globo.com/economia.").as_deref(),
            Some("https://g1.globo.com/economia")
        );
        assert!(first_url("leia o arquivo notas.txt").is_none());
        assert!(first_url("meu email é ana@gmail.com").is_none());
        assert!(first_url("ok. tudo bem").is_none());
        let m = match_skill("abra site www.iptvburo.com e analise", &[], &enabled()).unwrap();
        assert_eq!(m.skill.id, "page-summary");
    }

    #[test]
    fn apps_are_found_by_name() {
        let names: Vec<String> = [
            "NVIDIA Broadcast",
            "NVIDIA Control Panel",
            "NVIDIA App",
            "Calculadora",
            "Bloco de Notas",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let q = app_query("abra o app nvidia").unwrap();
        assert!(q.explicit);
        assert_eq!(q.words, vec!["nvidia"]);
        let r = rank_apps(&q, &names);
        assert_eq!(r.len(), 3);
        assert_eq!(names[r[0]], "NVIDIA App");
        let q = app_query("buro, abre a calculadora").unwrap();
        assert_eq!(names[rank_apps(&q, &names)[0]], "Calculadora");
        let q = app_query("abra o bloco de notas").unwrap();
        assert_eq!(names[rank_apps(&q, &names)[0]], "Bloco de Notas");
        assert!(rank_apps(&app_query("abra o photoshop").unwrap(), &names).is_empty());
        assert!(app_query("abra a pasta Downloads").is_none());
        assert!(app_query("abra https://example.com").is_none());
        assert!(app_query("o que é nvidia").is_none());
    }

    fn enabled() -> Vec<Skill> {
        catalog()
    }

    #[test]
    fn triggers_match_whole_words_only() {
        let c = catalog();
        // "previsao" contains "revisa": it must not open the proofreader.
        assert!(match_skill("qual a previsão do tempo para amanhã?", &[], &c).is_none());
        let m = match_skill("revise este texto: eu vai na escola", &[], &c).map(|m| m.skill.id);
        assert_eq!(m.as_deref(), Some("proofread"));
        assert!(contains_at_word(" revisar o texto ", "revisa"));
        assert!(!contains_at_word(" previsao ", "revisa"));
    }

    #[test]
    fn catalog_is_valid() {
        let c = catalog();
        assert!(c.len() >= 8, "catalog parsed");
        let mut ids: Vec<_> = c.iter().map(|s| s.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), c.len(), "unique ids");
        assert!(c.iter().all(|s| s.official && !s.name.is_empty()));
        assert!(c
            .iter()
            .all(|s| s.builtin.is_some() || !s.instructions.is_empty()));
    }

    #[test]
    fn youtube_links_always_use_the_video_skill() {
        for m in [
            "https://www.youtube.com/watch?v=8zDRgtgF0ac resume pra mim esse video",
            "do que fala https://youtu.be/abc123xyz",
            "https://m.youtube.com/shorts/abc123",
        ] {
            let got = match_skill(m, &[], &enabled()).unwrap();
            assert_eq!(got.skill.builtin, Some(Builtin::YoutubeSummary), "{m}");
            assert!(got.url.is_some());
        }
        assert!(!is_youtube("https://www.youtube.com/"));
    }

    #[test]
    fn page_links_and_sites() {
        let m = match_skill(
            "resuma https://pt.wikipedia.org/wiki/Brasil",
            &[],
            &enabled(),
        )
        .unwrap();
        assert_eq!(m.skill.builtin, Some(Builtin::PageSummary));
        let m = match_skill(
            "https://g1.globo.com/economia/noticia.ghtml",
            &[],
            &enabled(),
        )
        .unwrap();
        assert_eq!(m.skill.builtin, Some(Builtin::PageSummary), "link alone");
        let m = match_skill("abra o youtube pra mim", &[], &enabled()).unwrap();
        assert_eq!(m.skill.builtin, Some(Builtin::OpenSite));
        assert_eq!(
            site_url("abra o youtube").as_deref(),
            Some("https://www.youtube.com")
        );
        assert_eq!(
            site_url("abre o site g1.globo.com").as_deref(),
            Some("https://g1.globo.com")
        );
    }

    #[test]
    fn instruction_skills_and_no_match() {
        let m = match_skill("traduza para inglês: bom dia", &[], &enabled()).unwrap();
        assert_eq!(m.skill.id, "translate");
        // A task on the computer is not a text to proofread.
        assert!(match_skill(
            r"Na pasta C:\Users\x\bug, rode no terminal: python test_conta.py. Se falhar, corrija o defeito.",
            &[],
            &enabled()
        )
        .is_none());
        assert!(match_skill(
            "revise o arquivo notas.txt da pasta Documentos",
            &[],
            &enabled()
        )
        .is_none());
        let m = match_skill("corrija este texto: eu vai na escola", &[], &enabled()).unwrap();
        assert_eq!(m.skill.id, "proofread");
        assert!(match_skill("oi, tudo bem?", &[], &enabled()).is_none());
        let doc = match_skill(
            "resuma esse documento",
            &[AttachmentKind::Document],
            &enabled(),
        )
        .unwrap();
        assert_eq!(doc.skill.id, "document-summary");
        assert!(match_skill("resuma esse documento", &[], &enabled())
            .is_none_or(|m| m.skill.id != "document-summary"));
    }

    #[test]
    fn checking_sums_is_not_proofreading() {
        let skill = |m: &str| match_skill(m, &[], &enabled()).map(|m| m.skill.id);
        for m in [
            "Agora (você é outro modelo, continuando a mesma conversa): confira a tabela de \
             orçamento da resposta anterior, refaça as somas e diga se o total fecha em \
             R$ 3.000. Se não fechar, corrija.",
            "confira as contas da planilha e corrija o total",
            "refaça as somas da tabela e corrija se estiver errado",
            "revise o orçamento: as somas fecham?",
            "corrija o cálculo da média: 7, 8 e 9",
            // Punctuation right after the word.
            "corrija a conta: 7 + 8 = 16",
            "revise a média. Deu 8 com 7, 8 e 9?",
            "corrija: 7 + 8 = 16",
        ] {
            assert_ne!(skill(m).as_deref(), Some("proofread"), "{m}");
        }
        // Real proofreading still is.
        for m in [
            "revise este texto: eu vai na escola amanhã",
            "corrija a ortografia: ontem eu vou no mercado",
            "corrija este texto da tabela: os aluno foi",
            "revisa a gramática dessa frase pra mim",
            "corrija: a gente vamos sair",
            // Words of the pasted text ("conta", "valores", "orçamento") or
            // "totalmente" do not make it a calculation.
            "corrija: nós vai pagar a conta amanhã e os cliente reclamou",
            "revise meu e-mail pro cliente sobre o orçamento: prezado senhor, segue os valores",
            "corrija, estou totalmente perdido: vou a praia amanhã",
            "revise minha mensagem:\nsegue a tabela com os total do mês",
            "corrija a legenda do post: o total de seguidor cresceu",
        ] {
            assert_eq!(skill(m).as_deref(), Some("proofread"), "{m}");
        }
    }

    #[test]
    fn disabled_skills_never_match() {
        assert!(match_skill("traduza: bom dia", &[], &[]).is_none());
    }

    #[test]
    fn urls_are_extracted_cleanly() {
        assert_eq!(
            first_url("veja (https://exemplo.com/a?b=1).").as_deref(),
            Some("https://exemplo.com/a?b=1")
        );
        assert_eq!(first_url("sem link"), None);
    }
}
