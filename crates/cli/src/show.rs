//! The server's answers written for people.

use chrono::{DateTime, Utc};
use serde_json::Value;

/// `7,3 GB`, in the decimal units BURO's window uses.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && v < 100.0);
    format!("{v:.digits$} {}", UNITS[unit]).replace('.', ",")
}

/// Columns as wide as their longest cell; the last one is not padded.
fn table(head: &[&str], rows: Vec<Vec<String>>) -> String {
    let head: Vec<String> = head.iter().map(|h| h.to_string()).collect();
    let widths: Vec<usize> = (0..head.len())
        .map(|c| {
            std::iter::once(&head)
                .chain(&rows)
                .filter_map(|r| r.get(c))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in std::iter::once(&head).chain(&rows) {
        let mut line = String::new();
        for (cell, &width) in row.iter().zip(&widths) {
            line += &format!("{cell:<width$}   ");
        }
        out += line.trim_end();
        out.push('\n');
    }
    out
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn number(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn models(v: &Value) -> &[Value] {
    v.get("models")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(crate) fn list(v: &Value) -> String {
    let models = models(v);
    if models.is_empty() {
        return "Nenhum modelo instalado. No BURO: Configurações → Modelos.\n".into();
    }
    let rows = models
        .iter()
        .map(|m| {
            let day = text(m, "modified_at").get(..10).unwrap_or_default();
            vec![
                text(m, "name").to_string(),
                size(number(m, "size")),
                day.split('-').rev().collect::<Vec<_>>().join("/"),
            ]
        })
        .collect();
    table(&["NOME", "TAMANHO", "INSTALADO EM"], rows)
}

pub(crate) fn loaded(v: &Value) -> String {
    let models = models(v);
    if models.is_empty() {
        return "Nenhum modelo na memória.\n".into();
    }
    let rows = models
        .iter()
        .map(|m| {
            let (total, vram) = (number(m, "size"), number(m, "size_vram"));
            let place = if vram == 0 {
                "processador".to_string()
            } else if vram >= total {
                "placa de vídeo".to_string()
            } else {
                format!("{}% na placa", vram.saturating_mul(100) / total)
            };
            vec![
                text(m, "name").to_string(),
                size(total),
                place,
                number(m, "context_length").to_string(),
                leaves(text(m, "expires_at"), Utc::now()),
            ]
        })
        .collect();
    let head = ["NOME", "TAMANHO", "ONDE", "CONTEXTO", "SAI DA MEMÓRIA"];
    table(&head, rows)
}

/// When an unused model is freed. A date centuries away is Ollama's way of
/// saying never.
fn leaves(expires_at: &str, now: DateTime<Utc>) -> String {
    let Ok(at) = DateTime::parse_from_rfc3339(expires_at) else {
        return "—".into();
    };
    let seconds = at.signed_duration_since(now).num_seconds().max(0);
    let minutes = (seconds + 59) / 60;
    if minutes > 60 * 24 * 365 {
        "não sai sozinho".into()
    } else {
        format!("em {minutes} min, se parado")
    }
}

pub(crate) fn details(model: &str, v: &Value) -> String {
    let d = v.get("details").cloned().unwrap_or_default();
    let context = v
        .get("model_info")
        .and_then(Value::as_object)
        .and_then(|i| i.iter().find(|(k, _)| k.ends_with(".context_length")))
        .and_then(|(_, n)| n.as_u64())
        .map(|c| format!("até {c} tokens"))
        .unwrap_or_default();
    let can: Vec<&str> = v
        .get("capabilities")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|c| match c {
            "completion" => "conversa",
            "insert" => "completar no meio do texto",
            "vision" => "imagens",
            "tools" => "ferramentas",
            "thinking" => "raciocínio",
            other => other,
        })
        .collect();
    let can = can.join(", ");
    let mut out = String::new();
    for (label, value) in [
        ("Modelo", model),
        ("Família", text(&d, "family")),
        ("Parâmetros", text(&d, "parameter_size")),
        ("Quantização", text(&d, "quantization_level")),
        ("Contexto", context.as_str()),
        ("Serve para", can.as_str()),
    ] {
        if !value.is_empty() {
            out += &format!("{:<13}{value}\n", format!("{label}:"));
        }
    }
    out
}

/// A line of `/api/pull` for people. `None`: nothing worth saying.
pub(crate) fn progress(v: &Value) -> Option<String> {
    let total = number(v, "total");
    match text(v, "status") {
        "pulling manifest" => Some("Preparando…".into()),
        "verifying sha256 digest" => Some("Conferindo os arquivos…".into()),
        s if s.starts_with("pulling ") && total > 0 => {
            let done = number(v, "completed").min(total);
            let percent = u128::from(done) * 100 / u128::from(total);
            Some(format!(
                "Baixando {percent}%  {} de {}",
                size(done),
                size(total)
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sizes_and_columns() {
        assert_eq!(size(7_300_000_000), "7,3 GB");
        assert_eq!(size(274_290_560), "274 MB");
        assert_eq!(size(512), "512 B");
        let v = json!({ "models": [
            { "name": "a:q4", "size": 1_500_000_000u64, "modified_at": "2026-12-20T10:00:00Z" },
            { "name": "ação:q8", "size": 2_000_000_000u64 },
        ] });
        let lines = [
            "NOME      TAMANHO   INSTALADO EM",
            "a:q4      1,5 GB    20/12/2026",
            "ação:q8   2,0 GB",
        ];
        assert_eq!(list(&v).lines().collect::<Vec<_>>(), lines);
        assert!(list(&json!({ "models": [] })).starts_with("Nenhum"));
    }

    #[test]
    fn when_a_model_leaves_the_memory() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let at = (now + chrono::Duration::seconds(870)).to_rfc3339();
        assert_eq!(leaves(&at, now), "em 15 min, se parado");
        assert_eq!(leaves("2318-11-25T00:00:00Z", now), "não sai sozinho");
        assert_eq!(leaves("", now), "—");
    }

    #[test]
    fn a_download_in_words() {
        let line = json!({ "status": "pulling abc", "total": 1000, "completed": 255 });
        assert_eq!(progress(&line).unwrap(), "Baixando 25%  255 B de 1,0 KB");
        assert_eq!(progress(&json!({ "status": "success" })), None);
    }
}
