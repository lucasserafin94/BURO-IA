//! `buro run`: one answer, or a conversation.

use crate::client::Client;
use crate::{clean, piped, take, CliError, Io};
use reqwest::Method;
use serde_json::{json, Value};
use std::io::Write;
use tokio::sync::mpsc::UnboundedReceiver;

type Interrupts = UnboundedReceiver<()>;

/// What the model said, and whether the person stopped it.
#[derive(Default)]
struct Answer {
    text: String,
    stopped: bool,
}

pub(crate) async fn run(
    client: &Client,
    io: &mut Io<'_>,
    model: &str,
    prompt: Option<String>,
    json: bool,
) -> Result<(), CliError> {
    if io.typed && prompt.is_none() {
        if json {
            return Err(CliError::Usage(
                "com --json, escreva a pergunta: buro run <modelo> <pergunta> --json".into(),
            ));
        }
        return talk(client, io, model).await;
    }
    // `cat nota.txt | buro run modelo resuma`: the text, then what to do.
    let given = piped(io).await;
    let question = [given, prompt.unwrap_or_default()]
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if question.is_empty() {
        return Err(CliError::Usage(format!(
            "falta a pergunta: buro run {model} <pergunta>"
        )));
    }
    let mut interrupts = take(&mut io.interrupts);
    let messages = json!([{ "role": "user", "content": question }]);
    let answer = ask(client, io, &mut interrupts, model, &messages, json).await?;
    if answer.stopped {
        return Err(CliError::Interrupted);
    }
    Ok(())
}

/// Sends the conversation and writes the answer as it comes. Ctrl+C drops
/// the connection, and BURO stops generating.
async fn ask(
    client: &Client,
    io: &mut Io<'_>,
    interrupts: &mut Interrupts,
    model: &str,
    messages: &Value,
    json: bool,
) -> Result<Answer, CliError> {
    let mut answer = Answer::default();
    let body = json!({ "model": model, "messages": messages });
    let mut lines = tokio::select! {
        l = client.lines("/api/chat", &body) => l?,
        Some(()) = interrupts.recv() => {
            answer.stopped = true;
            return Ok(answer);
        }
    };
    let mut thinking = false;
    // How it ended: whether the size limit cut it, or what went wrong.
    let end = loop {
        let next = tokio::select! {
            l = lines.next() => l,
            Some(()) = interrupts.recv() => {
                answer.stopped = true;
                break Ok(false);
            }
        };
        let (raw, v) = match next {
            Ok(Some(line)) => line,
            Ok(None) => break Err(CliError::Cut),
            Err(e) => break Err(e),
        };
        let said = |key: &str| {
            v.pointer(key)
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
        };
        if said("/message/thinking").is_some() && !thinking && !json {
            thinking = true;
            writeln!(io.err, "Pensando…")?;
        }
        let text = said("/message/content").unwrap_or_default();
        answer.text += text;
        if json {
            writeln!(io.out, "{raw}")?;
        } else {
            io.out.write_all(clean(text).as_bytes())?;
        }
        io.out.flush()?;
        if v.get("done").and_then(Value::as_bool) == Some(true) {
            break Ok(said("/done_reason") == Some("length"));
        }
    };
    if !json && !answer.text.is_empty() && !answer.text.ends_with('\n') {
        writeln!(io.out)?;
    }
    if end? && !json {
        writeln!(io.err, "(a resposta foi cortada pelo limite de tamanho)")?;
    }
    Ok(answer)
}

/// A conversation, until `/sair`, Ctrl+C while nothing is being answered or
/// the end of the input.
async fn talk(client: &Client, io: &mut Io<'_>, model: &str) -> Result<(), CliError> {
    let mut interrupts = take(&mut io.interrupts);
    writeln!(io.err, "Carregando {}…", clean(model))?;
    // An empty chat only loads the model: a wrong name is told before the
    // first question.
    let load = json!({ "model": model, "messages": [], "stream": false });
    tokio::select! {
        r = client.send(Method::POST, "/api/chat", Some(&load)) => {
            r?;
        }
        Some(()) = interrupts.recv() => return Err(CliError::Interrupted),
    }
    writeln!(
        io.err,
        "Pronto. Escreva e tecle Enter. Ctrl+C para a resposta; /limpar recomeça; /sair termina."
    )?;
    let mut lines = take(&mut io.lines);
    let mut messages: Vec<Value> = Vec::new();
    loop {
        write!(io.err, "> ")?;
        io.err.flush()?;
        let line = tokio::select! {
            l = lines.recv() => l,
            Some(()) = interrupts.recv() => None,
        };
        let Some(line) = line else {
            writeln!(io.err)?;
            return Ok(());
        };
        match line.trim() {
            "" => continue,
            "/sair" | "/bye" => return Ok(()),
            "/limpar" | "/clear" => {
                messages.clear();
                writeln!(io.err, "Conversa nova.")?;
                continue;
            }
            question => messages.push(json!({ "role": "user", "content": question })),
        }
        let sent = Value::Array(messages.clone());
        match ask(client, io, &mut interrupts, model, &sent, false).await {
            Ok(a) => {
                if a.stopped {
                    writeln!(io.err, "(parada)")?;
                }
                if a.text.is_empty() {
                    messages.pop();
                } else {
                    messages.push(json!({ "role": "assistant", "content": a.text }));
                }
            }
            // The conversation goes on without the question that failed.
            Err(e @ (CliError::Api(_) | CliError::Cut)) => {
                messages.pop();
                writeln!(io.err, "{}", clean(&e.to_string()))?;
            }
            Err(e) => return Err(e),
        }
    }
}
