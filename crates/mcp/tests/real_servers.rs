//! Real catalog servers: downloads the pinned bun/uv, installs the pinned
//! packages into a temporary BURO folder, starts each server and calls a
//! tool. Needs the internet, so it only runs on demand:
//!
//! ```text
//! cargo test -p buro-mcp --test real_servers -- --ignored --nocapture
//! ```
//! Set `BURO_MCP_TEST_DIR` to reuse a folder between runs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use buro_mcp::tool::classify_tools;
use buro_mcp::{Catalog, McpHost, ServerConfig, StartOptions};
use serde_json::json;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn root() -> (std::path::PathBuf, Option<tempfile::TempDir>) {
    match std::env::var("BURO_MCP_TEST_DIR") {
        Ok(d) => (std::path::PathBuf::from(d), None),
        Err(_) => {
            let t = tempfile::tempdir().unwrap();
            (t.path().to_path_buf(), Some(t))
        }
    }
}

fn text(r: &rmcp::model::CallToolResult) -> String {
    r.content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn start(host: &McpHost, id: &str, values: BTreeMap<String, String>) -> ServerConfig {
    let catalog = Catalog::bundled().unwrap();
    let entry = catalog.get(id).unwrap();
    let mut cfg = ServerConfig::from_catalog(entry, values);
    let t0 = std::time::Instant::now();
    host.install(&cfg, &CancellationToken::new()).await.unwrap();
    println!("{id}: installed in {:?}", t0.elapsed());
    let t0 = std::time::Instant::now();
    let defs = host
        .start(
            &cfg,
            StartOptions {
                login: None,
                internet_on: false,
                ..Default::default()
            },
        )
        .await
        .unwrap_or_else(|e| panic!("{id}: {e} / {:?}", host.status(id)));
    println!(
        "{id}: started in {:?}, tools: {:?}",
        t0.elapsed(),
        defs.iter().map(|d| d.name.to_string()).collect::<Vec<_>>()
    );
    cfg.update_tools(classify_tools(&defs, &entry.tool_risk));
    for (name, t) in &cfg.tools {
        println!("  {name}: {:?}", t.risk);
    }
    cfg
}

#[tokio::test]
#[ignore = "downloads runtimes and packages"]
async fn catalog_servers_install_start_and_answer() {
    let (root, _keep) = root();
    let host = McpHost::new(root.join("mcp"));
    let call = |id: &'static str, tool: &'static str, args: serde_json::Value| {
        let host = &host;
        async move {
            host.call(
                id,
                tool,
                &args,
                Duration::from_secs(60),
                &CancellationToken::new(),
            )
            .await
            .unwrap_or_else(|e| panic!("{id}/{tool}: {e}"))
        }
    };

    // SQLite (uv + Python in BURO's folder).
    let db = root.join("dados.db");
    let mut v = BTreeMap::new();
    v.insert("database".to_string(), db.display().to_string());
    start(&host, "sqlite", v).await;
    call(
        "sqlite",
        "write_query",
        json!({"query": "CREATE TABLE IF NOT EXISTS clientes (nome TEXT, cidade TEXT)"}),
    )
    .await;
    let r = call("sqlite", "list_tables", json!({})).await;
    assert!(text(&r).contains("clientes"), "{}", text(&r));

    // Files of one folder (bun).
    let folder = root.join("pasta");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("nota.txt"), "Reunião às 15h").unwrap();
    let mut v = BTreeMap::new();
    v.insert("folder".to_string(), folder.display().to_string());
    start(&host, "filesystem", v).await;
    let r = call(
        "filesystem",
        "list_directory",
        json!({"path": folder.display().to_string()}),
    )
    .await;
    assert!(text(&r).contains("nota.txt"), "{}", text(&r));

    // Time zones (uv).
    start(&host, "time", BTreeMap::new()).await;
    let r = call(
        "time",
        "get_current_time",
        json!({"timezone": "Asia/Tokyo"}),
    )
    .await;
    assert!(text(&r).contains("Asia/Tokyo"), "{}", text(&r));

    host.stop_all().await;
    for id in ["sqlite", "filesystem", "time"] {
        assert!(!host.is_running(id).await);
    }
}
