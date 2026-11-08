//! A shorter system prompt for small local models (under ~14B parameters).
//!
//! Small models lose the important rules in a long prompt: they answered in
//! a mix of Portuguese and Chinese and invented menus. The short prompt has
//! the same rules, in order of importance, and leaves the long capability
//! list out unless the person asks what BURO does. Cloud models always get
//! the full prompt. The choice depends only on the model, so it is stable
//! for the whole conversation.

use buro_core::RuntimeKind;

use crate::commands::chat::{date_fact, date_line};
use crate::settings::AppSettings;
use crate::state::AppState;
use buro_core::Capability;
use std::collections::BTreeSet;

/// Models below this many (active) parameters get the short prompt.
const SMALL_PARAMS: u64 = 14_000_000_000;
/// Bytes per parameter of a Q4 GGUF file, to estimate the size of a model
/// the catalog does not describe (an 8.4 GB file is about 14B).
const Q4_BYTES_PER_PARAM: f64 = 0.6;

/// Whether a model is small enough for the short prompt: the catalog's
/// (active) parameter count when known, otherwise an estimate from the file
/// size. Unknown size and cloud models keep the full prompt.
pub fn is_small(cloud: bool, params: Option<u64>, file_size: u64) -> bool {
    if cloud {
        return false;
    }
    match params {
        Some(p) if p > 0 => p < SMALL_PARAMS,
        _ if file_size > 0 => (file_size as f64 / Q4_BYTES_PER_PARAM) < SMALL_PARAMS as f64,
        _ => false,
    }
}

/// [`is_small`] for the model chosen for this answer.
pub fn uses_lite(state: &AppState, runtime: RuntimeKind, model: &str, file_size: u64) -> bool {
    let cloud = runtime == RuntimeKind::Cloud;
    let params = state.registry.read().ok().and_then(|r| {
        r.match_install_ref(model)
            .map(|(m, _)| m.active_parameters.unwrap_or(m.parameters))
    });
    is_small(cloud, params, file_size)
}

/// The short version of `system_prompt_for`.
pub fn system_prompt(internet: bool, uncensored: bool, message: &str) -> String {
    let about_buro = buro_capability_router::asks_about_assistant(message);
    let n = buro_capability_router::normalize(message);
    let mut out = String::from(
        "Você é o BURO, assistente de IA no computador do usuário. Regras, por importância:\n\
         1. Responda no idioma da conversa; em português, sem palavras de outros alfabetos.\n\
         2. Não invente fatos, menus, botões ou funções do BURO; se não souber, diga. Livro, filme, \
         pessoa, empresa, lei ou citação que você não reconhece pode não existir: diga que não conhece.\n\
         3. Você responde só com texto. Nunca diga que abriu, criou, executou ou instalou algo.\n\
         4. Em contas, uma operação por linha (ex.: 3847 × 29 = 111563), conferindo cada uma.\n\
         5. Claro e direto, em Markdown; código só quando pedirem.\n",
    );
    if uncensored {
        out.push_str("6. Fale de qualquer assunto de forma direta, sem sermões.\n");
    }
    let now = chrono::Local::now();
    out.push_str(&date_line(now));
    if let Some(fact) = date_fact(message, now.date_naive()) {
        out.push_str(&format!(
            "\n{fact} (calculado pelo computador; use esta data)."
        ));
    }
    if ["site", "pagina", "html", "landing", "website"]
        .iter()
        .any(|w| n.contains(w))
    {
        out.push_str(
            "\n- Pedido de site: o HTML completo num bloco ```html. Nunca invente links ou endereços.",
        );
    }
    if internet {
        out.push_str("\n- Cite fontes [1], [2] só quando houver resultados numerados na conversa.");
    }
    if about_buro {
        out.push_str(
            "\nO que você faz (cada item é um pedido no chat): cria e edita imagens, cria vídeos curtos, resume \
             vídeos do YouTube e páginas da web pelo link, abre e instala programas com autorização, cria \
             lembretes e tarefas, guarda memórias (\"lembre que…\"; nunca diga que esquece tudo), lê anexos \
             (texto, PDF, imagens) e, depois de uma instalação única do reconhecimento de voz, transcreve \
             voz e áudio. Arquivos de vídeo anexados ainda não são assistidos.",
        );
    }
    out
}

/// The short form of `crate::commands::chat::APP_HANDLED`: what BURO does
/// by rules, how to ask, and that the model must not fake it.
pub(crate) const APP_HANDLED: &str = "Lembretes, tarefas e configurações (só em mensagem sem \
     anexo), memória (\"lembre que…\"), imagens, vídeos, edição de fotos e resumo de vídeo do \
     YouTube o próprio BURO faz quando o usuário pede no chat (aparece um aviso ou cartão). Você \
     não tem ferramenta para isso: não finja que fez; diga como pedir numa mensagem própria, por \
     exemplo: Peça: \"me lembre amanhã às 9h de pagar a conta\".";

/// The short version of `app_guide`.
pub fn app_guide(settings: &AppSettings, available: &BTreeSet<Capability>) -> String {
    use crate::settings::{AgentPermissions, InternetAccess};
    let internet = match settings.internet {
        InternetAccess::Off => "desligada",
        InternetAccess::Limited => "limitada",
        InternetAccess::Full => "total",
    };
    let perms = match settings.agent_permissions {
        AgentPermissions::Ask => "perguntar sempre",
        AgentPermissions::AllowEdits => "autorizar edições",
        AgentPermissions::AllowAll => "autorizar tudo",
    };
    format!(
        "\n\nSobre o app BURO:\n\
         - Configurações (rodapé da barra lateral): {}. {}\n\
         - Chaves de API ({}): Configurações → Nuvem. Instalar ou trocar \
         modelo local: Configurações → Modelos. Celular, Telegram, WhatsApp: Configurações → Conexões.\n\
         - Abaixo da caixa de mensagem: seletor de modelo, globo (internet), cadeado (permissões), clipe \
         (anexos), microfone.\n\
         - Código em bloco (```) fica em Saídas (painel à direita) para baixar: um bloco por arquivo, com o \
         nome antes.\n\
         - {APP_HANDLED}\n\
         - Para mudar uma configuração, peça que o usuário escreva o pedido (\"ative a internet\", \
         \"aumente o contexto\"); o BURO mostra um botão para confirmar. Nunca diga que já mudou algo.\n\
         - Estado agora: internet {internet}; ações no computador: {perms}; {}.{}",
        crate::help::settings_labels(),
        crate::help::MENU_RULE,
        crate::help::cloud_providers(),
        crate::commands::chat::voice_state(available),
        crate::commands::chat::missing_media(available),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_models_by_parameters_or_file_size() {
        // Catalog parameters win; MoE models count their active ones.
        assert!(is_small(false, Some(8_000_000_000), 50_000_000_000));
        assert!(!is_small(false, Some(32_000_000_000), 1_000));
        // Unknown to the catalog: a Q4 file under ~8.4 GB is under 14B.
        assert!(is_small(false, None, 5_000_000_000));
        assert!(!is_small(false, None, 9_000_000_000));
        assert!(!is_small(false, None, 0));
        // Cloud never.
        assert!(!is_small(true, Some(1_000_000_000), 1));
    }

    #[test]
    fn lite_prompt_is_shorter_and_keeps_the_rules_in_order() {
        let lite = system_prompt(false, false, "oi");
        let full = crate::commands::chat::system_prompt_for(false, false, "oi");
        assert!(lite.len() < full.len(), "{} vs {}", lite.len(), full.len());
        let lang = lite.find("idioma").unwrap_or(usize::MAX);
        let invent = lite.find("Não invente").unwrap_or(usize::MAX);
        assert!(lang < invent && invent < usize::MAX);
        assert!(!lite.contains("O que você faz"));
        let asked = system_prompt(false, false, "o que você consegue fazer?");
        let full_asked =
            crate::commands::chat::system_prompt_for(false, false, "o que você consegue fazer?");
        assert!(asked.contains("O que você faz"));
        assert!(asked.len() < full_asked.len());
    }

    #[test]
    fn lite_guide_names_the_real_menus() {
        let g = app_guide(&AppSettings::default(), &BTreeSet::new());
        assert!(g.contains("Nuvem") && g.contains("Servidor local (API)"));
        assert!(g.contains("nunca invente"));
        let full = crate::commands::chat::app_guide(
            &AppSettings::default(),
            &std::collections::BTreeSet::new(),
        );
        assert!(g.len() < full.len());
        // The same rules as the full guide, shorter.
        for rule in ["Saídas", "Nunca diga que já mudou algo", "ative a internet"] {
            assert!(full.contains(rule) && g.contains(rule), "{rule}");
        }
    }

    #[test]
    fn lite_prompt_keeps_every_rule_of_the_full_prompt() {
        // (full prompt phrase, lite prompt phrase) for the same rule.
        let rules = [
            ("idioma", "idioma"),
            ("operação por linha", "operação por linha"),
            ("pode não existir", "pode não existir"),
            ("só com texto", "só com texto"),
            ("Nunca diga que abriu", "Nunca diga que abriu"),
            ("Nunca invente links", "Nunca invente links"),
            ("nunca invente fontes", "Cite fontes"),
            ("sem sermões", "sem sermões"),
            ("nunca diga que esquece tudo", "nunca diga que esquece tudo"),
        ];
        let msg = "o que você consegue fazer? crie um site";
        let full = crate::commands::chat::system_prompt_for(true, true, msg);
        let lite = system_prompt(true, true, msg);
        for (f, l) in rules {
            assert!(full.contains(f), "full: {f}");
            assert!(lite.contains(l), "lite: {l}");
        }
    }

    #[test]
    fn both_prompts_share_date_providers_help_rule_and_install_state() {
        let msg = "o que você consegue fazer?";
        let none = BTreeSet::new();
        let all: BTreeSet<Capability> = [
            Capability::ImageGeneration,
            Capability::VideoGeneration,
            Capability::SpeechToText,
            Capability::TextToSpeech,
            Capability::Vision,
        ]
        .into_iter()
        .collect();
        let s = AppSettings::default();
        let full = crate::commands::chat::system_prompt_for(false, false, msg)
            + &crate::commands::chat::app_guide(&s, &none);
        let lite = system_prompt(false, false, msg) + &app_guide(&s, &none);
        for p in [&full, &lite] {
            // Date and time zone, once.
            assert_eq!(p.matches("Data de hoje").count(), 1);
            assert!(p.contains("Fuso horário"));
            // Every cloud provider of Configurações → Nuvem.
            for c in buro_runtime::CloudProvider::ALL {
                assert!(p.contains(c.label()), "{}", c.label());
            }
            // No voice promise without the one-time install, and the
            // state line says it is missing.
            assert!(p.contains("instalação única"));
            assert!(
                p.contains("reconhecimento de voz (microfone e áudios) não instalado"),
                "state line says it is missing"
            );
            // The help's rule comes with the turn's context, not here.
            assert!(!p.contains(crate::help::HELP_OPEN));
        }
        // Everything installed: the state line lists nothing missing.
        let lite_all = app_guide(&s, &all);
        assert!(!lite_all.contains("Ainda não instalado"));
        assert!(app_guide(&s, &none).contains("Ainda não instalado"));
    }
}
