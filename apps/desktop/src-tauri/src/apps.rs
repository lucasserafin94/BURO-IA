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
    #[cfg(windows)]
    #[serde(rename = "AppID")]
    pub id: String,
}

/// What happened when the user asked to open a program.
pub enum OpenOutcome {
    Opened { name: String, others: Vec<String> },
    NotFound,
    Failed(String),
}

const CACHE_TTL: Duration = Duration::from_secs(300);
static CACHE: Mutex<Option<(Instant, Vec<StartApp>)>> = Mutex::new(None);

/// Programs in the Start menu (cached for a few minutes; listing takes
/// about a second). Empty on other systems or on failure.
pub async fn start_apps() -> Vec<StartApp> {
    if let Ok(g) = CACHE.lock() {
        if let Some((at, apps)) = g.as_ref() {
            if at.elapsed() < CACHE_TTL {
                return apps.clone();
            }
        }
    }
    let apps = list().await;
    if !apps.is_empty() {
        if let Ok(mut g) = CACHE.lock() {
            *g = Some((Instant::now(), apps.clone()));
        }
    }
    apps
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

#[cfg(test)]
mod tests {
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
