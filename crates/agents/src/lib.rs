//! Agents: a goal, the tools it may use, when it runs (a schedule, a folder
//! that changes, or on request), how much it may do without asking, and
//! where it reports (the app, the phone, Telegram, WhatsApp). They are
//! created from a sentence in the chat ("crie um agente que todo dia às 8h
//! veja a pasta Downloads e me avise no celular") and controlled from any
//! channel ("pare o agente Downloads", "o que o agente Downloads fez?").
//!
//! Everything here is parsed by rules, so it works with any model; the
//! model only carries out each run, through the same agent loop and
//! PermissionsEngine as a chat request.

use buro_capability_router::normalize;
use buro_tasks::{Parsed, Schedule};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

/// Longest goal kept (it goes into every run's prompt).
pub const MAX_GOAL: usize = 2000;
/// Longest name shown in lists and commands.
pub const MAX_NAME: usize = 40;
/// Default limits of one run.
pub const DEFAULT_MAX_STEPS: u32 = 12;
pub const DEFAULT_MAX_MINUTES: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Trigger {
    /// Daily, weekly, every N minutes… (the same schedules as tasks).
    Schedule { schedule: Schedule },
    /// When a file in this folder is created or changed.
    Watch { path: String },
    /// Only when asked ("rode o agente X").
    Manual,
}

/// What the agent may use; each group is a set of agent tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolGroup {
    Files,
    Terminal,
    Web,
    Browser,
    Programs,
}

impl ToolGroup {
    /// Agent tool names in the group (see `crates/agent/src/tools.rs`).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            ToolGroup::Files => &[
                "fs_list",
                "fs_read",
                "fs_search",
                "fs_grep",
                "fs_write",
                "fs_edit",
                "fs_document",
                "fs_mkdir",
                "fs_move",
                "fs_copy",
                "fs_delete",
            ],
            ToolGroup::Terminal => &["shell_run"],
            ToolGroup::Web => &["web_search", "web_fetch"],
            ToolGroup::Browser => &[
                "browser_open",
                "browser_read",
                "browser_click",
                "browser_type",
                "browser_scroll",
            ],
            ToolGroup::Programs => &["app_search", "app_install"],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolGroup::Files => "Arquivos",
            ToolGroup::Terminal => "Terminal",
            ToolGroup::Web => "Internet",
            ToolGroup::Browser => "Navegador",
            ToolGroup::Programs => "Instalar programas",
        }
    }
}

/// All tool names of `groups`, without repeats.
pub fn tool_names(groups: &[ToolGroup]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for g in groups {
        for t in g.tools() {
            if !out.contains(t) {
                out.push(t);
            }
        }
    }
    out
}

/// How much the agent may do without asking. A ceiling: the global policy
/// (blocked folders, installing and paying always ask) still applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Ask,
    AllowEdits,
    AllowAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    App,
    Phone,
    Telegram,
    WhatsApp,
}

/// An agent as the person sees it before creating it (the chat card) and
/// as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSpec {
    pub name: String,
    /// What to do on each run, in the person's words.
    pub goal: String,
    pub trigger: Trigger,
    pub tools: Vec<ToolGroup>,
    pub mode: Mode,
    pub report_to: Vec<Channel>,
    /// Say nothing when a run finds nothing new ("me avise se houver…").
    pub quiet_ok: bool,
    pub max_steps: u32,
    pub max_minutes: u32,
}

const CREATE_MARKERS: &[&str] = &[
    "crie um agente",
    "cria um agente",
    "criar um agente",
    "quero um agente",
    "monte um agente",
    "faca um agente",
    "configure um agente",
    "crie uma agente",
    "create an agent",
];

/// Words that end the "que …" part before the goal starts.
const GOAL_LEADS: &[&str] = &["que ", "para ", "pra ", "chamado ", "to "];

fn cut_at_word(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let t: String = s.chars().take(max).collect();
    match t.rfind(' ') {
        Some(i) if i > max / 2 => format!("{}…", &t[..i]),
        _ => format!("{t}…"),
    }
}

/// Byte index in `text` where the normalized `needle` starts, when the
/// normalized text starts with the same characters (normalizing keeps
/// one character per character, so indexes line up by char count).
fn find_norm(text: &str, needle: &str) -> Option<usize> {
    let n = normalize(text);
    let at = n.find(needle)?;
    let chars = n[..at].chars().count();
    Some(
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(i, _)| i),
    )
}

/// The folder in "vigie / monitore / observe a pasta X".
fn watch_path(goal: &str) -> Option<String> {
    let n = normalize(goal);
    for lead in [
        "vigie a pasta ",
        "vigia a pasta ",
        "monitore a pasta ",
        "monitora a pasta ",
        "observe a pasta ",
        "acompanhe a pasta ",
        "quando chegar arquivo na pasta ",
        "quando aparecer arquivo na pasta ",
        "quando chegar um arquivo na pasta ",
        "quando aparecer um arquivo na pasta ",
        "watch the folder ",
    ] {
        if let Some(i) = n.find(lead) {
            let skip = n[..i + lead.len()].chars().count();
            let rest: String = goal.chars().skip(skip).collect();
            // The folder ends at " e " / "," / " para " / " me ".
            let end = [" e ", ",", " para ", " me ", " quando ", " e me"]
                .iter()
                .filter_map(|w| rest.find(w))
                .min()
                .unwrap_or(rest.len());
            let path = rest[..end]
                .trim()
                .trim_matches(['"', '\'', '.'])
                .to_string();
            if !path.is_empty() {
                return Some(path);
            }
        }
    }
    None
}

fn report_to(n: &str) -> Vec<Channel> {
    let mut out = vec![Channel::App];
    if n.contains("celular") || n.contains("telefone") || n.contains("phone") {
        out.push(Channel::Phone);
    }
    if n.contains("telegram") {
        out.push(Channel::Telegram);
    }
    if n.contains("whatsapp") || n.contains("zap") {
        out.push(Channel::WhatsApp);
    }
    out
}

fn tools_for(n: &str, watching: bool) -> Vec<ToolGroup> {
    let has = |ws: &[&str]| ws.iter().any(|w| n.contains(w));
    let mut out = Vec::new();
    if watching
        || has(&[
            "arquivo",
            "pasta",
            "planilha",
            "documento",
            "file",
            "folder",
            "pdf",
        ])
    {
        out.push(ToolGroup::Files);
    }
    if has(&[
        "terminal",
        "comando",
        "script",
        "rode ",
        "execute",
        "python",
        "powershell",
        "backup",
    ]) {
        out.push(ToolGroup::Files);
        out.push(ToolGroup::Terminal);
    }
    if has(&[
        "pesquis", "noticia", "internet", "web", "cotacao", "preco", "dolar", "clima", "previsao",
    ]) {
        out.push(ToolGroup::Web);
    }
    if has(&["site", "navegador", "pagina", "abra o", "youtube"]) {
        out.push(ToolGroup::Browser);
    }
    if has(&["instal", "atualize os programas", "atualizar os programas"]) {
        out.push(ToolGroup::Programs);
    }
    out.sort();
    out.dedup();
    out
}

/// "me avise só se houver…" / "se tiver novidade": a run with nothing new
/// stays quiet.
fn quiet(n: &str) -> bool {
    [
        "se houver",
        "se tiver",
        "se aparecer",
        "se chegar",
        "so me avise se",
        "somente se",
        "apenas se",
        "caso haja",
        "caso tenha",
        "quando tiver novidade",
        "if there is",
        "only if",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// A short name from the goal: "Pasta Downloads", "Notícias", or the first
/// words.
fn name_for(goal: &str, trigger: &Trigger) -> String {
    if let Some(i) = find_norm(goal, "chamado ") {
        let rest = goal[i..].split_whitespace().nth(1).unwrap_or("");
        let name = rest.trim_matches(|c: char| !c.is_alphanumeric());
        if !name.is_empty() {
            return cut_at_word(name, MAX_NAME);
        }
    }
    if let Trigger::Watch { path } = trigger {
        let last = path
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(path);
        return cut_at_word(&format!("Pasta {last}"), MAX_NAME);
    }
    let words: Vec<&str> = goal
        .split_whitespace()
        .filter(|w| w.chars().count() > 2)
        .take(4)
        .collect();
    let mut name = words.join(" ");
    if let Some(first) = name.get(..1) {
        name = first.to_uppercase() + &name[1..];
    }
    cut_at_word(name.trim_matches(|c: char| !c.is_alphanumeric()), MAX_NAME)
}

/// The agent a sentence asks to create, or `None` when it does not ask for
/// one. Nothing is created from this alone: the chat shows it as a card the
/// person confirms or edits.
pub fn parse_create(text: &str, now: DateTime<Local>) -> Option<AgentSpec> {
    let n = normalize(text);
    let marker = CREATE_MARKERS.iter().find(|m| n.contains(*m))?;
    let after = &n[n.find(marker)? + marker.len()..];
    let mut skip = n.len() - after.len();
    let after_trim = after.trim_start();
    skip += after.len() - after_trim.len();
    for lead in GOAL_LEADS {
        if after_trim.starts_with(lead) {
            skip += lead.len();
            break;
        }
    }
    let goal_chars = n[..skip].chars().count();
    let raw_goal: String = text.chars().skip(goal_chars).collect();
    let raw_goal = raw_goal.trim().trim_end_matches('.').to_string();
    if raw_goal.chars().count() < 4 {
        return None;
    }
    // The schedule, with the same rules as tasks ("todo dia às 8h…").
    let (schedule, goal) = match buro_tasks::parse(&format!("agende {raw_goal}"), now) {
        Some(Parsed::Task(d)) => (Some(d.schedule), d.body),
        _ => (None, raw_goal.clone()),
    };
    let goal = cut_at_word(goal.trim(), MAX_GOAL);
    let path = watch_path(&raw_goal);
    let trigger = match (schedule, path) {
        (Some(s), _) => Trigger::Schedule { schedule: s },
        (None, Some(p)) => Trigger::Watch { path: p },
        (None, None) => Trigger::Manual,
    };
    let gn = normalize(&raw_goal);
    Some(AgentSpec {
        name: name_for(&goal, &trigger),
        tools: tools_for(&gn, matches!(trigger, Trigger::Watch { .. })),
        report_to: report_to(&gn),
        quiet_ok: quiet(&gn),
        mode: Mode::Ask,
        max_steps: DEFAULT_MAX_STEPS,
        max_minutes: DEFAULT_MAX_MINUTES,
        goal,
        trigger,
    })
}

/// A command about existing agents, from the chat, the phone, Telegram or
/// WhatsApp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    List,
    Run(String),
    Pause(String),
    Resume(String),
    Stop(String),
    /// "o que o agente X fez?"
    Report(String),
}

/// The agent named in `rest` among `names` (case and accents ignored; a
/// unique prefix is enough: "pare o agente down" → "Pasta Downloads" when
/// it is the only match).
fn which(rest: &str, names: &[String]) -> Option<String> {
    let want = normalize(rest.trim().trim_matches(['?', '.', '!', '"']));
    let want = want.trim();
    if want.is_empty() {
        return None;
    }
    if let Some(n) = names.iter().find(|n| normalize(n) == want) {
        return Some(n.clone());
    }
    let hits: Vec<&String> = names
        .iter()
        .filter(|n| normalize(n).contains(want) || want.contains(&normalize(n)))
        .collect();
    match hits.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

pub fn parse_command(text: &str, names: &[String]) -> Option<Command> {
    let n = normalize(text.trim());
    let n = n.trim_start_matches('/').trim();
    if matches!(
        n,
        "agentes"
            | "meus agentes"
            | "liste os agentes"
            | "lista os agentes"
            | "quais agentes"
            | "agents"
    ) || n.starts_with("quais agentes")
    {
        return Some(Command::List);
    }
    for (verbs, make) in [
        (
            &[
                "rode o agente ",
                "roda o agente ",
                "execute o agente ",
                "rodar o agente ",
                "run agent ",
            ][..],
            Command::Run as fn(String) -> Command,
        ),
        (
            &[
                "pause o agente ",
                "pausa o agente ",
                "pausar o agente ",
                "desligue o agente ",
                "desliga o agente ",
            ][..],
            Command::Pause,
        ),
        (
            &[
                "retome o agente ",
                "retoma o agente ",
                "ligue o agente ",
                "liga o agente ",
                "reative o agente ",
            ][..],
            Command::Resume,
        ),
        (
            &[
                "pare o agente ",
                "para o agente ",
                "parar o agente ",
                "stop agent ",
            ][..],
            Command::Stop,
        ),
        (
            &[
                "o que o agente ",
                "o que a agente ",
                "status do agente ",
                "como esta o agente ",
                "relatorio do agente ",
            ][..],
            Command::Report,
        ),
    ] {
        for v in verbs {
            if let Some(i) = n.find(v) {
                let mut rest = n[i + v.len()..].to_string();
                for tail in [
                    " fez",
                    " esta fazendo",
                    " anda fazendo",
                    " fez hoje",
                    " agora",
                ] {
                    if let Some(j) = rest.find(tail) {
                        rest.truncate(j);
                    }
                }
                if let Some(name) = which(&rest, names) {
                    return Some(make(name));
                }
            }
        }
    }
    None
}

/// One line about the trigger, for the card and the lists.
pub fn describe_trigger(t: &Trigger) -> String {
    match t {
        Trigger::Schedule { schedule } => buro_tasks::describe(schedule),
        Trigger::Watch { path } => format!("quando um arquivo chegar ou mudar em {path}"),
        Trigger::Manual => "quando você pedir".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, 3, 10, 0, 0)
            .single()
            .unwrap_or_else(Local::now)
    }

    #[test]
    fn a_sentence_becomes_an_agent_card() {
        let a = parse_create(
            "crie um agente que todo dia às 8h veja a pasta Downloads e me avise no celular se tiver arquivo novo",
            now(),
        )
        .expect("agent");
        assert!(matches!(
            a.trigger,
            Trigger::Schedule {
                schedule: Schedule::Daily { hour: 8, minute: 0 }
            }
        ));
        assert!(a.tools.contains(&ToolGroup::Files));
        assert_eq!(a.report_to, vec![Channel::App, Channel::Phone]);
        assert!(a.quiet_ok);
        assert_eq!(a.mode, Mode::Ask, "never more than asking by default");
        assert!(!normalize(&a.goal).contains("todo dia"), "{}", a.goal);
    }

    #[test]
    fn watching_a_folder_and_intervals() {
        let w = parse_create(
            r"quero um agente que vigie a pasta C:\Users\ana\Downloads e me mande no telegram o nome de cada PDF novo",
            now(),
        )
        .expect("agent");
        assert_eq!(
            w.trigger,
            Trigger::Watch {
                path: r"C:\Users\ana\Downloads".into()
            }
        );
        assert_eq!(w.name, "Pasta Downloads");
        assert!(w.report_to.contains(&Channel::Telegram));
        let e = parse_create(
            "crie um agente que a cada 30 minutos pesquise a cotação do dólar",
            now(),
        )
        .expect("agent");
        assert!(matches!(
            e.trigger,
            Trigger::Schedule {
                schedule: Schedule::Every { minutes: 30 }
            }
        ));
        assert!(e.tools.contains(&ToolGroup::Web));
        let m = parse_create(
            "monte um agente para organizar minha pasta Documentos por tipo de arquivo",
            now(),
        )
        .expect("agent");
        assert_eq!(m.trigger, Trigger::Manual);
        let t = parse_create(
            "crie um agente que rode o script backup.py todo dia às 23h",
            now(),
        )
        .expect("agent");
        assert!(t.tools.contains(&ToolGroup::Terminal));
    }

    #[test]
    fn other_sentences_are_not_agents() {
        for s in [
            "me lembre amanhã às 9h",
            "o que é um agente de IA?",
            "crie um agente",
            "agente secreto",
        ] {
            assert!(parse_create(s, now()).is_none(), "{s}");
        }
    }

    #[test]
    fn commands_find_the_agent_by_name() {
        let names = vec!["Pasta Downloads".to_string(), "Notícias".to_string()];
        assert_eq!(parse_command("/agentes", &names), Some(Command::List));
        assert_eq!(
            parse_command("pare o agente pasta downloads", &names),
            Some(Command::Stop("Pasta Downloads".into()))
        );
        assert_eq!(
            parse_command("o que o agente noticias fez hoje?", &names),
            Some(Command::Report("Notícias".into()))
        );
        assert_eq!(
            parse_command("rode o agente Notícias agora", &names),
            Some(Command::Run("Notícias".into()))
        );
        assert_eq!(
            parse_command("pause o agente down", &names),
            Some(Command::Pause("Pasta Downloads".into()))
        );
        // Unknown or ambiguous names are not guessed.
        assert_eq!(parse_command("pare o agente xyz", &names), None);
        assert_eq!(parse_command("qual a capital da França?", &names), None);
    }

    #[test]
    fn tool_groups_map_to_agent_tools() {
        let t = tool_names(&[ToolGroup::Files, ToolGroup::Terminal, ToolGroup::Files]);
        assert!(t.contains(&"fs_list") && t.contains(&"shell_run"));
        assert_eq!(t.iter().filter(|x| **x == "fs_list").count(), 1);
        let json = serde_json::to_string(&Trigger::Watch { path: "x".into() }).unwrap_or_default();
        assert_eq!(json, r#"{"kind":"watch","path":"x"}"#);
    }
}
