use crate::{Conversation, Message, Role};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Markdown,
    Json,
    Html,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "md",
            ExportFormat::Json => "json",
            ExportFormat::Html => "html",
        }
    }
}

fn role_label(r: Role) -> &'static str {
    match r {
        Role::User => "Você",
        Role::Assistant => "BURO",
        Role::System => "Sistema",
        Role::Notice => "Aviso",
    }
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Removes `<think>…</think>` reasoning blocks from exported text.
fn strip_thinking(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("<think>") {
        out.push_str(&rest[..start]);
        match rest[start..].find("</think>") {
            Some(end) => rest = &rest[start + end + "</think>".len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsonExport<'a> {
    format: &'static str,
    version: u32,
    conversation: &'a Conversation,
    messages: &'a [Message],
}

pub fn export_conversation(
    conv: &Conversation,
    messages: &[Message],
    format: ExportFormat,
) -> Result<String, serde_json::Error> {
    let visible = messages.iter().filter(|m| m.role != Role::System);
    Ok(match format {
        ExportFormat::Json => serde_json::to_string_pretty(&JsonExport {
            format: "buro-conversation",
            version: 1,
            conversation: conv,
            messages,
        })?,
        ExportFormat::Markdown => {
            let mut s = format!(
                "# {}\n\n_{}_\n\n",
                conv.title,
                conv.created_at.format("%Y-%m-%d %H:%M UTC")
            );
            for m in visible {
                s.push_str(&format!(
                    "### {}\n\n{}\n\n",
                    role_label(m.role),
                    strip_thinking(&m.content)
                ));
            }
            s
        }
        ExportFormat::Html => {
            let mut body = String::new();
            for m in visible {
                body.push_str(&format!(
                    "<section class=\"msg {}\"><h3>{}</h3><pre>{}</pre></section>\n",
                    match m.role {
                        Role::User => "user",
                        _ => "assistant",
                    },
                    role_label(m.role),
                    html_escape(&strip_thinking(&m.content))
                ));
            }
            format!(
                "<!doctype html>\n<html lang=\"pt-BR\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{title}</title><style>body{{font-family:system-ui,sans-serif;max-width:760px;margin:2rem auto;padding:0 1rem;color:#1d1b18;background:#faf8f5}}\
h1{{font-size:1.4rem}}.msg{{margin:1.2rem 0}}.msg h3{{font-size:.8rem;text-transform:uppercase;letter-spacing:.06em;color:#7a7066;margin:0 0 .3rem}}\
pre{{white-space:pre-wrap;font:inherit;margin:0;line-height:1.55}}.user pre{{background:#efe9e1;padding:.7rem .9rem;border-radius:10px}}</style></head>\
<body><h1>{title}</h1>\n{body}</body></html>\n",
                title = html_escape(&conv.title),
                body = body
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MessageStatus;
    use chrono::Utc;

    fn sample() -> (Conversation, Vec<Message>) {
        let c = Conversation {
            id: "c".into(),
            title: "Teste <x>".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            parent_id: None,
        };
        let mk = |role, content: &str| Message {
            id: content.into(),
            conversation_id: "c".into(),
            role,
            content: content.into(),
            status: MessageStatus::Complete,
            created_at: Utc::now(),
            execution: None,
            meta: None,
        };
        (
            c,
            vec![
                mk(Role::User, "Olá <script>"),
                mk(Role::Assistant, "<think>hmm</think>Oi!"),
            ],
        )
    }

    #[test]
    fn markdown_strips_thinking() {
        let (c, m) = sample();
        let md = export_conversation(&c, &m, ExportFormat::Markdown).unwrap();
        assert!(md.starts_with("# Teste <x>"));
        assert!(md.contains("### BURO\n\nOi!"));
        assert!(!md.contains("hmm"));
    }

    #[test]
    fn html_escapes() {
        let (c, m) = sample();
        let html = export_conversation(&c, &m, ExportFormat::Html).unwrap();
        assert!(html.contains("Olá &lt;script&gt;"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("<title>Teste &lt;x&gt;</title>"));
    }

    #[test]
    fn json_is_complete() {
        let (c, m) = sample();
        let json = export_conversation(&c, &m, ExportFormat::Json).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["format"], "buro-conversation");
        assert_eq!(v["messages"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn unterminated_think_is_dropped() {
        assert_eq!(strip_thinking("a<think>b"), "a");
    }
}
