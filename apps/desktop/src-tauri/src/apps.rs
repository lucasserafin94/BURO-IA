//! Installed programs, opened by name from the Start menu ("abra o app
//! NVIDIA"). The list comes from the system (`Get-StartApps`) and an app is
//! launched through its Start menu entry, so no command text from the user
//! or the model ever reaches a shell.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct StartApp {
    #[serde(rename = "Name")]
    pub name: String,
    /// Read only where programs are opened (Windows).
    #[serde(rename = "AppID")]
    #[cfg_attr(not(windows), allow(dead_code))]
    pub id: String,
}

/// What happened when the user asked to open a program.
pub enum OpenOutcome {
    Opened { name: String, others: Vec<String> },
    NotFound,
    Failed(String),
}

const CACHE_TTL: Duration = Duration::from_secs(300);
const EMPTY_CACHE_TTL: Duration = Duration::from_secs(60);
static CACHE: Mutex<Option<(Instant, Vec<StartApp>)>> = Mutex::new(None);

/// Programs in the Start menu (cached for a few minutes; listing takes
/// about a second). Empty on other systems or on failure.
pub async fn start_apps() -> Vec<StartApp> {
    if let Ok(g) = CACHE.lock() {
        if let Some((at, apps)) = g.as_ref() {
            if at.elapsed() < cache_ttl(apps) {
                return apps.clone();
            }
        }
    }
    let apps = list().await;
    if let Ok(mut g) = CACHE.lock() {
        *g = Some((Instant::now(), apps.clone()));
    }
    apps
}

/// A failed listing is kept a short while too, so every chat turn does
/// not wait for it again.
fn cache_ttl(apps: &[StartApp]) -> Duration {
    if apps.is_empty() {
        EMPTY_CACHE_TTL
    } else {
        CACHE_TTL
    }
}

#[cfg(windows)]
async fn list() -> Vec<StartApp> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = tokio::process::Command::new("powershell");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | Select-Object Name,AppID | ConvertTo-Json -Compress",
    ])
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true)
    .creation_flags(CREATE_NO_WINDOW);
    let out = match tokio::time::timeout(Duration::from_secs(20), c.output()).await {
        Ok(Ok(o)) if o.status.success() => o.stdout,
        _ => return Vec::new(),
    };
    let text = String::from_utf8_lossy(&out);
    let text = text.trim().trim_start_matches('\u{feff}');
    // One app comes back as an object, several as an array.
    serde_json::from_str::<Vec<StartApp>>(text)
        .or_else(|_| serde_json::from_str::<StartApp>(text).map(|a| vec![a]))
        .unwrap_or_default()
}

#[cfg(not(windows))]
async fn list() -> Vec<StartApp> {
    Vec::new()
}

#[cfg(windows)]
fn launch(app: &StartApp) -> Result<(), String> {
    // The Start menu entry opens desktop and Store apps alike. explorer
    // exits with code 1 even on success, so only the spawn is checked.
    std::process::Command::new("explorer.exe")
        .arg(format!("shell:AppsFolder\\{}", app.id))
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn launch(_app: &StartApp) -> Result<(), String> {
    Err("abrir programas pelo nome ainda só funciona no Windows".into())
}

pub async fn open(query: &buro_skills::AppQuery) -> OpenOutcome {
    let apps = start_apps().await;
    let names: Vec<String> = apps.iter().map(|a| a.name.clone()).collect();
    let ranked = buro_skills::rank_apps(query, &names);
    let Some(&best) = ranked.first() else {
        return OpenOutcome::NotFound;
    };
    let app = &apps[best];
    match launch(app) {
        Ok(()) => OpenOutcome::Opened {
            name: app.name.clone(),
            others: ranked[1..]
                .iter()
                .take(4)
                .map(|&i| apps[i].name.clone())
                .collect(),
        },
        Err(e) => OpenOutcome::Failed(e),
    }
}

// ------------------------------------------------------------ agent tool

/// The agent's `app_open`: opens an installed program by its Start menu
/// name. It goes through the PermissionsEngine (`AppLaunch`) and the
/// audit log like every tool; only programs in the Start menu list can be
/// opened (no links, paths or command lines).
pub struct AppOpen {
    apps: Vec<StartApp>,
    launcher: fn(&StartApp) -> Result<(), String>,
}

impl AppOpen {
    pub fn new(apps: Vec<StartApp>) -> Self {
        Self {
            apps,
            launcher: launch,
        }
    }

    fn names(&self) -> Vec<String> {
        self.apps.iter().map(|a| a.name.clone()).collect()
    }

    /// The one program the name means, or what to tell the model.
    fn resolve(&self, args: &serde_json::Value) -> Result<&StartApp, String> {
        let name = args
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or("falta o argumento name")?;
        let query = buro_skills::app_name_query(name).ok_or(
            "app_open só abre programas instalados pelo nome (ex.: \"Spotify\"); \
             não abre links, caminhos nem comandos",
        )?;
        let names = self.names();
        match buro_skills::match_app(&query, &names) {
            buro_skills::AppMatch::One(i) => Ok(&self.apps[i]),
            buro_skills::AppMatch::Ambiguous(c) => Err(format!(
                "mais de um programa combina com \"{name}\": {}. Pergunte ao usuário qual \
                 ele quer, ou chame app_open de novo com o nome exato.",
                c.iter()
                    .map(|&i| names[i].as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
            buro_skills::AppMatch::None => Err(format!(
                "não encontrei \"{name}\" entre os programas do Menu Iniciar. Se ele não \
                 estiver instalado, ofereça instalar (app_search)."
            )),
        }
    }
}

/// The tool when the Start menu can be listed (Windows), `None` otherwise.
pub async fn agent_tool() -> Option<AppOpen> {
    let apps = start_apps().await;
    (!apps.is_empty()).then(|| AppOpen::new(apps))
}

#[async_trait::async_trait]
impl buro_agent::Tool for AppOpen {
    fn name(&self) -> &str {
        "app_open"
    }
    fn spec(&self) -> buro_runtime::ToolSpec {
        buro_runtime::ToolSpec {
            name: "app_open".into(),
            description: "Abre (inicia) um programa instalado no computador pelo nome, como \
                          aparece no Menu Iniciar (ex.: \"Spotify\", \"Bloco de Notas\", \
                          \"Calculadora\"). Se mais de um combinar, devolve os nomes para você \
                          perguntar qual. Não abre sites nem arquivos."
                .into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": { "name": { "type": "string", "description": "Nome do programa" } },
                "required": ["name"]
            }),
        }
    }
    fn group(&self) -> String {
        "apps".into()
    }
    fn intent(
        &self,
        args: &serde_json::Value,
        _ctx: &buro_agent::ToolContext,
    ) -> Result<buro_agent::Intent, String> {
        let app = self.resolve(args)?;
        Ok(buro_agent::Intent {
            permission: buro_permissions::Permission::AppLaunch,
            target: app.name.clone(),
            summary: format!("Abrir o programa {}", app.name),
        })
    }
    async fn run(
        &self,
        args: &serde_json::Value,
        _ctx: &buro_agent::ToolContext,
        _cancel: &tokio_util::sync::CancellationToken,
    ) -> buro_agent::ToolOutput {
        let out = |ok: bool, summary: String, content: String| buro_agent::ToolOutput {
            ok,
            summary,
            content,
            images: Vec::new(),
            diff: None,
            exit_code: None,
            evidence: false,
            file: None,
        };
        let app = match self.resolve(args) {
            Ok(a) => a,
            Err(e) => return out(false, e.clone(), format!("ERRO: {e}")),
        };
        match (self.launcher)(app) {
            Ok(()) => out(
                true,
                format!("Abriu {}", app.name),
                format!("ok: {} foi aberto", app.name),
            ),
            Err(e) => {
                let s = format!("o Windows não abriu {}: {e}", app.name);
                out(false, s.clone(), format!("ERRO: {s}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_agent::{ApprovalAnswer, ApprovalRequest, Approver, Tool};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LAUNCHED: AtomicUsize = AtomicUsize::new(0);

    /// A failed Start-menu listing is not retried on every turn.
    #[test]
    fn an_empty_listing_is_kept_a_short_while() {
        assert_eq!(cache_ttl(&[]), EMPTY_CACHE_TTL);
        let one = [StartApp {
            name: "Spotify".into(),
            id: "x".into(),
        }];
        assert_eq!(cache_ttl(&one), CACHE_TTL);
        assert!(EMPTY_CACHE_TTL < CACHE_TTL);
    }

    fn fake_launch(_app: &StartApp) -> Result<(), String> {
        LAUNCHED.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn tool() -> AppOpen {
        let app = |name: &str, id: &str| StartApp {
            name: name.into(),
            id: id.into(),
        };
        AppOpen {
            apps: vec![
                app("Spotify", "SpotifyAB.SpotifyMusic!Spotify"),
                app("Visual Studio Code", "Microsoft.VisualStudioCode"),
                app("Visual Studio 2022", "VisualStudio.17"),
            ],
            launcher: fake_launch,
        }
    }

    fn ctx() -> buro_agent::ToolContext {
        buro_agent::ToolContext {
            home: std::env::temp_dir(),
            internet: buro_agent::InternetLevel::Off,
            search: Vec::new(),
            use_trash: false,
            artifacts_dir: std::env::temp_dir(),
            vision: false,
            browser: None,
            project: None,
            files: Default::default(),
        }
    }

    #[test]
    fn app_open_needs_the_app_permission_and_names_the_program() {
        let t = tool();
        let i = t
            .intent(&serde_json::json!({"name": "spotify"}), &ctx())
            .unwrap();
        assert_eq!(i.permission, buro_permissions::Permission::AppLaunch);
        assert_eq!(i.target, "Spotify");
        // Ambiguous: the candidates go back to the model, nothing is asked.
        let e = t
            .intent(&serde_json::json!({"name": "visual studio"}), &ctx())
            .unwrap_err();
        assert!(
            e.contains("Visual Studio Code") && e.contains("Visual Studio 2022"),
            "{e}"
        );
        assert!(t
            .intent(&serde_json::json!({"name": "photoshop"}), &ctx())
            .is_err());
        for bad in [
            "https://evil.example",
            r"C:\Windows\System32\cmd.exe",
            "calc; rm",
        ] {
            assert!(
                t.intent(&serde_json::json!({ "name": bad }), &ctx())
                    .is_err(),
                "{bad}"
            );
        }
    }

    struct Answer(ApprovalAnswer, AtomicUsize);
    #[async_trait::async_trait]
    impl Approver for Answer {
        async fn approve(&self, r: ApprovalRequest) -> ApprovalAnswer {
            self.1.fetch_add(1, Ordering::SeqCst);
            assert_eq!(r.permission, "AppLaunch");
            self.0
        }
    }

    /// Calls app_open once, then answers.
    struct OneCall;
    #[async_trait::async_trait]
    impl buro_agent::Llm for OneCall {
        async fn step(
            &self,
            messages: &[buro_runtime::AgentMessage],
            _tools: &[buro_runtime::ToolSpec],
            _on_delta: &(dyn for<'a> Fn(&'a str) + Send + Sync),
            _cancel: tokio_util::sync::CancellationToken,
        ) -> buro_runtime::RuntimeResult<buro_runtime::ToolChatOutcome> {
            let first = messages.iter().all(|m| m.role != "tool");
            Ok(buro_runtime::ToolChatOutcome {
                content: if first {
                    String::new()
                } else {
                    "Pronto.".into()
                },
                tool_calls: if first {
                    vec![buro_runtime::ToolCall {
                        name: "app_open".into(),
                        arguments: serde_json::json!({"name": "Spotify"}),
                    }]
                } else {
                    Vec::new()
                },
                ..Default::default()
            })
        }
    }

    /// Through the agent: the card (or the mode) decides, the audit log
    /// records it, and nothing opens when the person says no.
    #[tokio::test]
    async fn app_open_asks_and_is_audited() {
        for (answer, opens, decision) in [
            (ApprovalAnswer::AllowOnce, true, "approved_by_user"),
            (ApprovalAnswer::AllowedByMode, true, "approved_by_mode"),
            (ApprovalAnswer::Deny, false, "denied_by_user"),
        ] {
            let mut reg = buro_agent::ToolRegistry::default();
            reg.register(std::sync::Arc::new(tool())).unwrap();
            let approver = Answer(answer, AtomicUsize::new(0));
            let audit = std::sync::Mutex::new(Vec::<(String, String, String)>::new());
            let on_audit = |p: &str, t: &str, d: &str| {
                if let Ok(mut a) = audit.lock() {
                    a.push((p.into(), t.into(), d.into()));
                }
            };
            let before = LAUNCHED.load(Ordering::SeqCst);
            let perms = std::sync::Mutex::new(buro_permissions::PermissionsEngine::new());
            let tool_ctx = ctx();
            let run = buro_agent::run_agent(
                &OneCall,
                buro_agent::AgentContext {
                    tools: &reg,
                    tool_ctx: &tool_ctx,
                    permissions: &perms,
                    conversation_id: "c",
                    approver: &approver,
                    on_event: &|_| {},
                    on_audit: &on_audit,
                    max_steps: 4,
                    untrusted_input: false,
                    outside_orders: false,
                    native_calls: false,
                    keep_working: false,
                },
                vec![buro_runtime::AgentMessage::new("user", "abra o spotify")],
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(approver.1.load(Ordering::SeqCst), 1, "the card was shown");
            assert_eq!(run.steps.len(), 1);
            assert_eq!(run.steps[0].ok, opens);
            assert_eq!(LAUNCHED.load(Ordering::SeqCst) - before, usize::from(opens));
            let a = audit.lock().unwrap();
            assert_eq!(
                a.last().unwrap(),
                &(
                    "AppLaunch".to_string(),
                    "Spotify".to_string(),
                    decision.to_string()
                )
            );
        }
    }

    /// Real Start menu of this machine: `cargo test -- --ignored start_menu`.
    #[tokio::test]
    #[ignore]
    async fn real_start_menu() {
        let apps = super::start_apps().await;
        assert!(apps.len() > 10, "listed {} apps", apps.len());
        let names: Vec<String> = apps.iter().map(|a| a.name.clone()).collect();
        let q = buro_skills::app_query("abra o app nvidia").unwrap();
        let r = buro_skills::rank_apps(&q, &names);
        println!(
            "{} apps; nvidia: {:?}",
            apps.len(),
            r.iter().map(|&i| &names[i]).collect::<Vec<_>>()
        );
    }
}
