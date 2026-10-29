//! Skills. A skill is a reliable path for a kind of request, chosen by
//! rules (not by the model), so it works the same with a 3B or a 30B model:
//!
//! - **Built-in** skills are pipelines BURO runs itself (read a YouTube
//!   transcript, read a web page, open a site); the model only writes the
//!   final answer from what BURO gathered.
//! - **Instruction** skills add focused instructions for one kind of task
//!   (translate, proofread, write an e-mail). Users can create their own.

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

/// First http(s) link in the text.
pub fn first_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| matches!(c, '<' | '>' | '(' | ')' | '"' | '\'' | ',' | '.'))
        })
        .find(|w| {
            let l = w.to_ascii_lowercase();
            (l.starts_with("https://") || l.starts_with("http://")) && w.len() > 10
        })
        .map(str::to_string)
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

fn has_any(normalized: &str, phrases: &[String]) -> bool {
    phrases.iter().any(|p| {
        let p = normalize(p);
        !p.trim().is_empty() && normalized.contains(p.as_str())
    })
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
        // Built-ins that take a URL also run when the message is mostly the link.
        let link_only = s.needs_url
            && url
                .as_deref()
                .is_some_and(|u| message.trim().len() <= u.len() + 25);
        if !(link_only || has_any(&t, &s.triggers)) {
            continue;
        }
        // Prefer built-ins, then the longest matching trigger.
        let longest = s
            .triggers
            .iter()
            .filter(|p| t.contains(normalize(p).as_str()))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Vec<Skill> {
        catalog()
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
