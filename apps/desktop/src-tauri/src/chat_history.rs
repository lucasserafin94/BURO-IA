//! The person's other conversations, for the agent: `chat_search` finds
//! them and `chat_read` reads one in pages.
//!
//! - Reading them asks (`Permission::ChatHistoryRead`), once per
//!   conversation, and what is read is data: another conversation can hold a
//!   web page's or a contact's text.
//! - A WhatsApp contact's conversation never has these tools.
//! - A "Só local" conversation is only shown to another "Só local" one: any
//!   other can go on with a cloud model, with what was read in its history.

use crate::commands::chat::strip_thinking;
use crate::error::CmdResult;
use crate::state::AppState;
use buro_agent::{Intent, Tool, ToolContext, ToolOutput};
use buro_conversations::{Conversation, Message, Role, SnippetPart, Store};
use buro_permissions::Permission;
use chrono::{DateTime, Local, Utc};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

/// Family of both tools, for `buro_capability_router::tools`.
const GROUP: &str = "history";
/// Conversations a search lists.
const MAX_FOUND: usize = 8;
const PAGE_CHARS: usize = 8_000;
/// Characters of an id shown to the model: a small one miscopies 36.
const SHORT_ID: usize = 8;
const ORIGIN: &str = "outra conversa";
const NOT_FOUND: &str =
    "não há outra conversa com esse código; use chat_search para achar o código";

type Db = Arc<Mutex<Store>>;

/// Both tools, for a conversation that may have them.
pub fn agent_tools(state: &AppState, conversation_id: &str) -> Vec<Arc<dyn Tool>> {
    if crate::whatsapp::is_guest(state, conversation_id) {
        return Vec::new();
    }
    let chats = Chats {
        db: state.store_handle(),
        current: conversation_id.to_string(),
    };
    vec![
        Arc::new(ChatSearch(chats.clone())),
        Arc::new(ChatRead(chats)),
    ]
}

/// The conversations the current one may see.
#[derive(Clone)]
struct Chats {
    db: Db,
    current: String,
}

impl Chats {
    fn store(&self) -> Result<MutexGuard<'_, Store>, String> {
        self.db
            .lock()
            .map_err(|_| "o banco de dados não respondeu".to_string())
    }

    /// Read again at every call: "Só local" can change while the agent works.
    fn visible(&self, store: &Store, id: &str) -> CmdResult<bool> {
        Ok(id != self.current && (!store.local_only(id)? || store.local_only(&self.current)?))
    }

    /// The conversation whose id starts with `code`. One that may not be
    /// seen is answered like one that does not exist.
    fn find(&self, store: &Store, code: &str) -> Result<Conversation, String> {
        let code = code.trim().to_ascii_lowercase();
        if code.len() < SHORT_ID {
            return Err(NOT_FOUND.into());
        }
        let mut found = store
            .list_conversations()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|c| c.id.to_ascii_lowercase().starts_with(&code));
        let c = found.next().ok_or(NOT_FOUND)?;
        if found.next().is_some() || !self.visible(store, &c.id).map_err(|e| e.message)? {
            return Err(NOT_FOUND.into());
        }
        Ok(c)
    }
}

fn short(id: &str) -> &str {
    id.get(..SHORT_ID).unwrap_or(id)
}

fn day(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%d/%m/%Y").to_string()
}

fn who(role: Role) -> &'static str {
    match role {
        Role::User => "Pessoa",
        _ => "BURO",
    }
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("parâmetro obrigatório ausente: {key}"))
}

fn output(result: Result<(String, String), String>) -> ToolOutput {
    let (ok, summary, content) = match result {
        Ok((summary, content)) => (true, summary, content),
        Err(e) => (false, e.clone(), format!("ERRO: {e}")),
    };
    ToolOutput {
        ok,
        summary,
        content,
        images: Vec::new(),
        diff: None,
        exit_code: None,
        evidence: false,
        file: None,
    }
}

struct ChatSearch(Chats);

impl ChatSearch {
    fn search(&self, query: &str) -> Result<(String, String), String> {
        let store = self.0.store()?;
        let mut lines = Vec::new();
        let mut found = 0;
        for hit in store.search(query).map_err(|e| e.to_string())? {
            let c = &hit.conversation;
            if !self.0.visible(&store, &c.id).map_err(|e| e.message)? {
                continue;
            }
            found += 1;
            if found > MAX_FOUND {
                break;
            }
            lines.push(format!(
                "Conversa {} — \"{}\" (última atividade: {})",
                short(&c.id),
                c.title,
                day(c.updated_at)
            ));
            for m in &hit.messages {
                let text: String = m.snippet.iter().map(|p: &SnippetPart| &*p.text).collect();
                lines.push(format!(
                    "  - mensagem {} ({}): {}",
                    short(&m.message_id),
                    who(m.role),
                    text.split_whitespace().collect::<Vec<_>>().join(" ")
                ));
            }
        }
        Ok(match found {
            0 => (
                "Nenhuma conversa encontrada".into(),
                "Nenhuma outra conversa tem todas essas palavras. Tente menos palavras, ou \
                 outras. As conversas marcadas \"Só local\" ficam fora desta busca, a menos que \
                 esta conversa também seja."
                    .into(),
            ),
            n => {
                if n > MAX_FOUND {
                    lines.push("Há mais conversas: use palavras mais específicas.".into());
                }
                let shown = n.min(MAX_FOUND);
                let s = if shown == 1 { "" } else { "s" };
                (
                    format!("{shown} conversa{s} encontrada{s}"),
                    lines.join("\n"),
                )
            }
        })
    }
}

#[async_trait::async_trait]
impl Tool for ChatSearch {
    fn name(&self) -> &str {
        "chat_search"
    }
    fn spec(&self) -> buro_runtime::ToolSpec {
        buro_runtime::ToolSpec {
            name: "chat_search".into(),
            description: "Procura nas outras conversas da pessoa com o BURO, pelo título e pelo \
                          texto das mensagens. Use quando ela falar de algo tratado em outra \
                          conversa. Devolve o código de cada conversa, para chat_read."
                .into(),
            parameters: json!({"type":"object","properties":{
                "query":{"type":"string","description":"Poucas palavras que devem aparecer, sem frases inteiras"}
            },"required":["query"]}),
        }
    }
    fn group(&self) -> String {
        GROUP.into()
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(ORIGIN.into())
    }
    fn intent(&self, args: &Value, _ctx: &ToolContext) -> Result<Intent, String> {
        let query = text_arg(args, "query")?;
        Ok(Intent {
            permission: Permission::ChatHistoryRead,
            // Goes to the audit log: never the words searched for.
            target: "outras conversas".into(),
            summary: format!("Procurar \"{query}\" nas suas outras conversas"),
        })
    }
    async fn run(&self, args: &Value, _ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        output(text_arg(args, "query").and_then(|q| self.search(q)))
    }
}

struct ChatRead(Chats);

/// What was said in a message, without cards, notices and reasoning.
fn said(m: &Message) -> Option<String> {
    if !matches!(m.role, Role::User | Role::Assistant) {
        return None;
    }
    let text = strip_thinking(&m.content);
    let text = text.trim();
    (!text.is_empty()).then(|| {
        format!(
            "[{}, {}]\n{text}\n\n",
            who(m.role),
            m.created_at.with_timezone(&Local).format("%d/%m/%Y %H:%M")
        )
    })
}

impl ChatRead {
    fn read(&self, args: &Value) -> Result<(String, String), String> {
        let store = self.0.store()?;
        let c = self.0.find(&store, text_arg(args, "conversation")?)?;
        let messages = store.list_messages(&c.id).map_err(|e| e.to_string())?;
        drop(store);
        let wanted = args
            .get("message")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.len() >= SHORT_ID);
        let mut text: Vec<char> = Vec::new();
        let mut start = None;
        for m in &messages {
            let Some(block) = said(m) else { continue };
            if start.is_none() && wanted.as_ref().is_some_and(|w| m.id.starts_with(w)) {
                start = Some(text.len());
            }
            text.extend(block.chars());
        }
        let pages = text.len().div_ceil(PAGE_CHARS).max(1);
        let asked = args
            .get("page")
            .and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim().parse().ok()))
            .and_then(|n| usize::try_from(n).ok());
        let page = match (asked, start) {
            (Some(p), _) => p.max(1),
            (None, Some(at)) => at / PAGE_CHARS + 1,
            (None, None) if wanted.is_some() => {
                return Err("não há uma mensagem com esse código nessa conversa".into())
            }
            (None, None) => 1,
        };
        if page > pages {
            return Err(format!("não existe a página {page}; são {pages}"));
        }
        let part: String = text
            .iter()
            .skip((page - 1) * PAGE_CHARS)
            .take(PAGE_CHARS)
            .collect();
        let next = if page < pages {
            format!("; para continuar, chame chat_read com page {}", page + 1)
        } else {
            String::new()
        };
        Ok((
            format!("Leu a conversa \"{}\" (página {page} de {pages})", c.title),
            format!(
                "Conversa \"{}\", página {page} de {pages}{next}\n\n{}",
                c.title,
                part.trim_end()
            ),
        ))
    }
}

#[async_trait::async_trait]
impl Tool for ChatRead {
    fn name(&self) -> &str {
        "chat_read"
    }
    fn spec(&self) -> buro_runtime::ToolSpec {
        buro_runtime::ToolSpec {
            name: "chat_read".into(),
            description: "Lê outra conversa da pessoa com o BURO, em páginas. O código vem de \
                          chat_search."
                .into(),
            parameters: json!({"type":"object","properties":{
                "conversation":{"type":"string","description":"Código da conversa, de chat_search"},
                "message":{"type":"string","description":"Código de uma mensagem, para abrir a página onde ela está"},
                "page":{"type":"integer","description":"Página, a partir de 1"}
            },"required":["conversation"]}),
        }
    }
    fn group(&self) -> String {
        GROUP.into()
    }
    fn untrusted_origin(&self, _args: &Value) -> Option<String> {
        Some(ORIGIN.into())
    }
    /// The card has the title; a person who says no keeps it from the model.
    fn denial_label(&self, _args: &Value) -> Option<String> {
        Some("Ler outra conversa".into())
    }
    fn intent(&self, args: &Value, _ctx: &ToolContext) -> Result<Intent, String> {
        let store = self.0.store()?;
        let c = self.0.find(&store, text_arg(args, "conversation")?)?;
        Ok(Intent {
            permission: Permission::ChatHistoryRead,
            target: format!("conversa {}", short(&c.id)),
            summary: format!("Ler a conversa \"{}\"", c.title),
        })
    }
    async fn run(&self, args: &Value, _ctx: &ToolContext, _c: &CancellationToken) -> ToolOutput {
        output(self.read(args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use buro_conversations::MessageStatus;

    fn chats() -> (Chats, String) {
        let store = Store::open_in_memory().unwrap();
        let current = store.create_conversation("Agora").unwrap().id;
        let db = Arc::new(Mutex::new(store));
        (
            Chats {
                db,
                current: current.clone(),
            },
            current,
        )
    }

    fn add(c: &Chats, title: &str, said: &[(Role, &str)]) -> String {
        let s = c.db.lock().unwrap();
        let id = s.create_conversation(title).unwrap().id;
        for (role, text) in said {
            s.add_message(&id, *role, text, MessageStatus::Complete)
                .unwrap();
        }
        id
    }

    #[test]
    fn a_search_leads_to_the_page_of_the_message() {
        let (c, current) = chats();
        {
            let s = c.db.lock().unwrap();
            s.add_message(&current, Role::User, "girafa aqui", MessageStatus::Complete)
                .unwrap();
        }
        let long = "palavra ".repeat(1_500);
        let id = add(
            &c,
            "Zoológico",
            &[
                (Role::User, &long),
                (
                    Role::Assistant,
                    "<think>segredo</think>A girafa dorme pouco.",
                ),
            ],
        );
        let (summary, found) = ChatSearch(c.clone()).search("GIRAFA").unwrap();
        assert_eq!(summary, "1 conversa encontrada");
        assert!(
            found.contains(short(&id)) && found.contains("Zoológico"),
            "{found}"
        );
        assert!(!found.contains("aqui"), "the current one is left out");
        let message = c.db.lock().unwrap().list_messages(&id).unwrap()[1]
            .id
            .clone();
        let read = |args: Value| ChatRead(c.clone()).read(&args);
        let (_, page) =
            read(json!({"conversation": short(&id), "message": short(&message)})).unwrap();
        assert!(page.contains("página 2 de 2"), "{page}");
        assert!(page.contains("A girafa dorme pouco.") && !page.contains("segredo"));
        let (_, first) = read(json!({"conversation": id})).unwrap();
        assert!(first.contains("chat_read com page 2"));
        assert!(read(json!({"conversation": id, "page": 3})).is_err());
        assert!(read(json!({"conversation": id, "message": "00000000"})).is_err());
        assert!(read(json!({"conversation": short(&current)})).is_err());
        assert!(read(json!({"conversation": ""})).is_err());
    }

    #[test]
    fn a_local_only_conversation_never_reaches_one_that_can_use_the_cloud() {
        let (c, current) = chats();
        let id = add(&c, "Exames", &[(Role::User, "resultado da girafa")]);
        c.db.lock().unwrap().set_local_only(&id, true).unwrap();
        let (_, found) = ChatSearch(c.clone()).search("girafa").unwrap();
        assert!(
            !found.contains("Exames") && !found.contains(short(&id)),
            "{found}"
        );
        let args = json!({"conversation": id});
        let hidden = ChatRead(c.clone()).read(&args).unwrap_err();
        let missing = ChatRead(c.clone())
            .read(&json!({"conversation": "ffffffff"}))
            .unwrap_err();
        assert_eq!(hidden, missing, "it does not even say that it exists");
        // Two "Só local" conversations stay on this computer.
        c.db.lock().unwrap().set_local_only(&current, true).unwrap();
        assert!(ChatSearch(c.clone())
            .search("girafa")
            .unwrap()
            .1
            .contains("Exames"));
        assert!(ChatRead(c.clone()).read(&args).is_ok());
        // Turned off in the middle of the work: hidden from then on.
        c.db.lock()
            .unwrap()
            .set_local_only(&current, false)
            .unwrap();
        assert!(ChatRead(c).read(&args).is_err());
    }
}
