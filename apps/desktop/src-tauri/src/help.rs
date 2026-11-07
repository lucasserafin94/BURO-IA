//! What the model may say about BURO's own interface.
//!
//! Local models invented menus that do not exist ("ícone verde no canto
//! inferior esquerdo", "Conexões > Modo de Operação"). The prompt now carries
//! the real Configurações sections and, for questions about the app, the
//! matching parts of the curated help (`docs/AJUDA.md`).

use buro_capability_router::normalize;

/// Configurações sections, in the order of `SECTIONS` in
/// `apps/desktop/src/components/Settings.tsx` (a test keeps them in sync),
/// with what lives in each one.
pub const SETTINGS_SECTIONS: &[(&str, &str)] = &[
    (
        "Geral",
        "modo automático, modelo principal, tema, modo sem censura, detalhes das respostas",
    ),
    (
        "Modelos",
        "instalar, remover e ajustar modelos locais (abas Instalados, Descobrir e Ajustes)",
    ),
    (
        "Nuvem",
        "provedores de nuvem (OpenRouter, Claude, ChatGPT, Gemini), chaves de API, endereço e limite de gasto",
    ),
    ("Tarefas", "lembretes e pedidos no horário"),
    ("Skills", "caminhos prontos para tipos de pedido"),
    (
        "Ferramentas (MCP)",
        "servidores MCP que dão novas ferramentas ao agente",
    ),
    ("Memória", "o que o BURO lembra entre conversas"),
    (
        "Agente",
        "o que o agente faz no computador e a atividade recente",
    ),
    ("Conexões", "celular, Telegram e WhatsApp"),
    (
        "Servidor local (API)",
        "API local para VS Code, Cursor e outros programas",
    ),
    ("Áudio", "voz para texto e voz das respostas"),
    (
        "Privacidade",
        "acesso à internet, buscador da web e onde ficam os dados",
    ),
    (
        "Avançado",
        "motor de IA, uso da RAM, janela de contexto e hardware",
    ),
];

/// One line per section: "  - Nuvem: provedores…".
pub fn settings_menu() -> String {
    SETTINGS_SECTIONS
        .iter()
        .map(|(label, what)| format!("  - {label}: {what}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Labels only, for the short prompt: "Geral, Modelos, Nuvem, …".
pub fn settings_labels() -> String {
    SETTINGS_SECTIONS
        .iter()
        .map(|(label, _)| *label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The rule that goes with the menu list.
pub const MENU_RULE: &str = "Cite só menus e botões desta lista. Se o que o usuário procura não estiver \
     nela, diga que não sabe onde fica; nunca invente menus, ícones ou botões do BURO, nem endereços ou      formatos de requisição do BURO.";

const AJUDA: &str = include_str!("../../../../docs/AJUDA.md");

/// Phrases that make a message a question about BURO itself, besides
/// [`buro_capability_router::asks_about_assistant`]. Matched on the
/// normalized text with spaces around words.
const ABOUT_APP: &[&str] = &[
    " onde fica",
    " onde ficam",
    " onde configuro",
    " onde coloco",
    " onde ativo",
    " onde encontro",
    " onde acho",
    " onde mudo",
    " onde troco",
    " como ativo",
    " como ativar",
    " como conecto",
    " como conectar",
    " como configuro",
    " como configurar",
    " como ligo",
    " como troco",
    " como trocar",
    " como instalo",
    " chave",
    " configuracao",
    " configuracoes",
    " menu",
    " buro ",
];

/// "API" and "endpoint" are also coding words ("um POST no endpoint da API
/// do Stripe"): they count only next to a word about BURO itself.
const API_WORDS: &[&str] = &[" api ", " apis ", " endpoint"];
const APP_CONTEXT: &[&str] = &[
    " buro",
    " configurac",
    " app ",
    " aplicativo",
    " servidor local",
];

/// True when the message asks about BURO's own interface or setup.
pub fn asks_about_app(message: &str) -> bool {
    if buro_capability_router::asks_about_assistant(message) {
        return true;
    }
    let t = format!(" {} ", words(message).join(" "));
    ABOUT_APP.iter().any(|p| t.contains(p))
        || (API_WORDS.iter().any(|p| t.contains(p)) && APP_CONTEXT.iter().any(|p| t.contains(p)))
}

/// Words that say nothing about which section fits.
const STOP: &[&str] = &[
    "onde", "como", "que", "para", "uma", "uns", "umas", "com", "dos", "das", "nos", "nas", "por",
    "meu", "minha", "meus", "minhas", "fica", "ficam", "esta", "isso", "isto", "este", "essa",
    "esse", "tem", "ter", "voce", "pelo", "pela", "mais", "seu", "sua", "qual", "quais", "faco",
    "fazer", "posso", "consigo", "ele", "ela", "the", "and", "how", "where",
];

fn words(text: &str) -> Vec<String> {
    normalize(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Rough stems: "conectar"/"conecto" and "configuracoes"/"configuro" meet
/// on their first five letters.
fn stems(text: &str) -> std::collections::BTreeSet<String> {
    words(text)
        .into_iter()
        .filter(|w| w.chars().count() >= 3 && !STOP.contains(&w.as_str()))
        .map(|w| w.chars().take(5).collect())
        .collect()
}

/// The help split by its "## " headings: (heading, body).
fn sections() -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    for part in AJUDA.split("\n## ").skip(1) {
        let (heading, body) = part.split_once('\n').unwrap_or((part, ""));
        out.push((heading.trim(), body.trim()));
    }
    out
}

/// The best `max` help sections for the question, by keyword overlap (a
/// word in the heading counts twice). Sections with fewer than two points
/// are left out: a weak match would only add noise.
pub fn relevant(message: &str, max: usize) -> Vec<(&'static str, &'static str)> {
    let query = stems(message);
    if query.is_empty() {
        return Vec::new();
    }
    let mut scored: Vec<(usize, usize, (&'static str, &'static str))> = sections()
        .into_iter()
        .enumerate()
        .map(|(i, (heading, body))| {
            let h = stems(heading);
            let b = stems(body);
            let score = query
                .iter()
                .map(|q| {
                    if h.contains(q) {
                        2
                    } else {
                        usize::from(b.contains(q))
                    }
                })
                .sum();
            (score, i, (heading, body))
        })
        .filter(|(score, _, _)| *score >= 2)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(max).map(|(_, _, s)| s).collect()
}

/// The help block for the system prompt, or empty when the message is not
/// about BURO or nothing in the help fits.
pub fn prompt_section(message: &str) -> String {
    if !asks_about_app(message) {
        return String::new();
    }
    let found = relevant(message, 3);
    if found.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\nTrechos da ajuda do BURO (a interface real; use o que responde à pergunta e cite só estes \
         menus):",
    );
    for (heading, body) in found {
        let text: Vec<&str> = body.lines().map(str::trim).collect();
        out.push_str(&format!("\n## {heading}\n{}", text.join(" ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS_TSX: &str = include_str!("../../src/components/Settings.tsx");

    /// The labels of `SECTIONS` in Settings.tsx, in order.
    fn tsx_labels() -> Vec<String> {
        let start = SETTINGS_TSX
            .find("const SECTIONS")
            .expect("SECTIONS in Settings.tsx");
        let rest = &SETTINGS_TSX[start..];
        let end = rest.find("];").expect("end of SECTIONS");
        rest[..end]
            .split("label: '")
            .skip(1)
            .filter_map(|p| p.split('\'').next())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn menu_lists_every_settings_section() {
        let labels = tsx_labels();
        assert!(labels.len() >= 10, "{labels:?}");
        let ours: Vec<String> = SETTINGS_SECTIONS
            .iter()
            .map(|(l, _)| l.to_string())
            .collect();
        assert_eq!(ours, labels);
        let menu = settings_menu();
        for l in &labels {
            assert!(menu.contains(l.as_str()), "{l}");
        }
    }

    #[test]
    fn help_has_a_section_for_every_settings_section() {
        let headings: Vec<&str> = sections().iter().map(|(h, _)| *h).collect();
        for l in tsx_labels() {
            assert!(
                headings.contains(&format!("Configurações → {l}").as_str()),
                "{l}"
            );
        }
    }

    #[test]
    fn help_uses_the_cloud_provider_labels_on_screen() {
        let tsx = include_str!("../../src/components/CloudSettings.tsx");
        let start = tsx.find("const PROVIDER_SHORT").expect("PROVIDER_SHORT");
        let rest = &tsx[start..];
        let block = &rest[..rest.find("};").expect("end of PROVIDER_SHORT")];
        let labels: Vec<&str> = block
            .split(": '")
            .skip(1)
            .filter_map(|p| p.split('\'').next())
            .collect();
        assert!(labels.len() >= 5, "{labels:?}");
        for l in labels {
            assert!(AJUDA.contains(l), "{l}");
        }
        assert!(!AJUDA.contains("Outro provedor"));
    }

    #[test]
    fn api_key_question_finds_cloud() {
        let found = relevant("onde coloco a chave da API do Claude?", 3);
        assert!(
            found.iter().any(|(h, _)| *h == "Configurações → Nuvem"),
            "{found:?}"
        );
        let block = prompt_section("onde coloco a chave da API do Claude?");
        assert!(block.contains("Configurações → Nuvem"));
    }

    #[test]
    fn other_questions_find_their_sections() {
        // The two best are about connections.
        let telegram = relevant("como conecto o telegram?", 3);
        assert!(telegram.len() >= 2);
        assert!(
            telegram
                .iter()
                .take(2)
                .all(|(h, _)| h.contains("Conexões") || h.contains("Telegram")),
            "{telegram:?}"
        );
        assert!(relevant("como instalo um modelo novo?", 3)
            .iter()
            .any(|(h, _)| h.contains("Modelos") || h.contains("instalar")));
        assert!(relevant("onde fica o servidor local da api?", 3)
            .iter()
            .any(|(h, _)| h.contains("Servidor local")));
    }

    #[test]
    fn unrelated_messages_get_no_help() {
        assert!(!asks_about_app("qual a capital da França?"));
        assert!(!asks_about_app("me explique o que é rapidez"));
        assert_eq!(prompt_section("qual a capital da França?"), "");
        assert!(asks_about_app("Onde fica a configuração da internet?"));
        assert!(asks_about_app("qual endpoint do servidor local do BURO?"));
        assert!(asks_about_app("onde vejo a API do BURO?"));
    }

    #[test]
    fn coding_questions_about_other_apis_get_no_help() {
        let stripe = "como faço um POST no endpoint da API do Stripe em Python?";
        assert!(!asks_about_app(stripe));
        assert_eq!(prompt_section(stripe), "");
        assert!(!asks_about_app("explique o que é uma API REST"));
        // The menu rule is about BURO's own interface only.
        assert!(MENU_RULE.contains("do BURO"));
    }
}
