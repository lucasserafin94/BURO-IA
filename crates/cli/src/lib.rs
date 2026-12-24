//! `buro`: BURO's models in the terminal. It only talks HTTP to the local
//! server of the open BURO (Configurações → Servidor local): it starts no
//! engine, reads no database and has no key of its own.

mod address;
mod args;
mod client;
mod run;
mod show;

pub use address::Env;

use args::{Args, Command};
use client::Client;
use reqwest::Method;
use serde_json::{json, Value};
use std::io::{BufRead, IsTerminal, Write};
use tokio::sync::mpsc;

const HELP: &str = "\
buro: os modelos do BURO no terminal

Uso: buro <comando> [opções]

  list                     modelos instalados
  ps                       modelos na memória
  show <modelo>            detalhes de um modelo
  run <modelo>             conversa com o modelo
  run <modelo> <pergunta>  uma resposta só; aceita texto por | (pipe)
  stop <modelo>...         tira o modelo da memória
  pull <modelo>            instala um modelo do catálogo do BURO
  rm <modelo>...           apaga um modelo (o BURO pede a sua confirmação)
  embed <modelo> <texto>   o vetor de um texto (modelos de embeddings)
  status                   se o BURO está ligado e o que está carregado

Opções:
  --json                   resposta em JSON, para scripts
  --host <endereço>        outro endereço (também BURO_HOST ou OLLAMA_HOST)
  --key <chave>            a chave da API; prefira a variável BURO_API_KEY,
                           que não aparece na lista de programas abertos
  --version, --help

O BURO precisa estar aberto, com Configurações → Servidor local (API) ligado.
Para pull e rm, ligue também \"Permitir instalar e apagar modelos\".
Ctrl+C para a resposta. Saída: 0 certo, 1 erro, 2 comando errado,
3 BURO fechado ou servidor desligado, 130 interrompido.
";

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error("{0}\nVeja os comandos com: buro --help")]
    Usage(String),
    #[error(
        "o BURO não respondeu em {0}.\n  1. Abra o BURO.\n  2. Em Configurações → Servidor local \
         (API), ligue o servidor local.\nSe o endereço é outro, use --host."
    )]
    Off(String),
    #[error(
        "quem responde em {0} não é o BURO (talvez o Ollama).\nNo BURO, em Configurações → \
         Servidor local (API), veja o endereço e ligue o servidor; se for outro, use --host."
    )]
    NotBuro(String),
    /// What the server said.
    #[error("{0}")]
    Api(String),
    #[error("a conexão com o BURO caiu e a resposta ficou incompleta")]
    Cut,
    #[error("interrompido")]
    Interrupted,
    #[error("não consegui escrever a resposta: {0}")]
    Io(#[from] std::io::Error),
}

impl CliError {
    fn code(&self) -> i32 {
        match self {
            CliError::Usage(_) => 2,
            CliError::Off(_) | CliError::NotBuro(_) => 3,
            CliError::Interrupted => 130,
            CliError::Api(_) | CliError::Cut | CliError::Io(_) => 1,
        }
    }
}

/// Starts reading only when asked: a command that does not use the standard
/// input must leave it to the script that ran it.
pub type Feed<T> = Box<dyn FnOnce() -> mpsc::UnboundedReceiver<T>>;

/// The terminal, passed in so tests can be one.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    /// Lines typed or piped in.
    pub lines: Feed<String>,
    /// One item per Ctrl+C.
    pub interrupts: Feed<()>,
    /// A person types (not a file or another program).
    pub typed: bool,
    /// `err` is a screen: progress is drawn over itself.
    pub screen: bool,
}

/// What a terminal may show of a text that came from a model or a server:
/// control characters could move the cursor or change the window's title.
pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// Runs one command and returns the exit code.
pub async fn run(args: &[String], env: &Env, mut io: Io<'_>) -> i32 {
    match dispatch(args, env, &mut io).await {
        Ok(()) => 0,
        // The program reading this one had enough (`buro list | head`).
        Err(CliError::Io(e)) if e.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            let _ = writeln!(io.err, "{}", clean(&e.to_string()));
            e.code()
        }
    }
}

async fn dispatch(args: &[String], env: &Env, io: &mut Io<'_>) -> Result<(), CliError> {
    let Args {
        command,
        json,
        host,
        key,
    } = args::parse(args)?;
    match command {
        Command::Help => {
            io.out.write_all(HELP.as_bytes())?;
            return Ok(());
        }
        Command::Version => {
            writeln!(io.out, "buro {}", env!("CARGO_PKG_VERSION"))?;
            return Ok(());
        }
        _ => {}
    }
    let client = Client::new(env.address(host.as_deref())?, key.or_else(|| env.key()))?;
    let found = client.find_buro().await;
    if let (Command::Status, true, Err(_)) = (&command, json, &found) {
        let v = json!({ "running": false, "address": client.base() });
        writeln!(io.out, "{v}")?;
    }
    found?;
    match command {
        Command::Help | Command::Version => Ok(()),
        Command::List => {
            let v = client.json(Method::GET, "/api/tags", None).await?;
            print(io, json, &v, show::list)
        }
        Command::Ps => {
            let v = client.json(Method::GET, "/api/ps", None).await?;
            print(io, json, &v, show::loaded)
        }
        Command::Show(model) => {
            let body = json!({ "model": model });
            let v = client.json(Method::POST, "/api/show", Some(&body)).await?;
            print(io, json, &v, |v| show::details(&model, v))
        }
        Command::Status => status(&client, io, json).await,
        Command::Run { model, prompt } => run::run(&client, io, &model, prompt, json).await,
        Command::Stop(models) => {
            for m in models {
                stop(&client, io, &m, json).await?;
            }
            Ok(())
        }
        Command::Pull(model) => pull(&client, io, &model, json).await,
        Command::Rm(models) => {
            for m in models {
                remove(&client, io, &m, json).await?;
            }
            Ok(())
        }
        Command::Embed { model, text } => embed(&client, io, &model, text, json).await,
    }
}

/// The server's JSON as it came, or the same for people.
fn print(
    io: &mut Io<'_>,
    json: bool,
    v: &Value,
    text: impl Fn(&Value) -> String,
) -> Result<(), CliError> {
    if json {
        writeln!(io.out, "{v}")?;
    } else {
        io.out.write_all(clean(&text(v)).as_bytes())?;
    }
    Ok(())
}

/// The names in a list of `/api/tags` or `/api/ps`.
fn names(v: &Value) -> Vec<String> {
    v.get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("name").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

async fn status(client: &Client, io: &mut Io<'_>, json: bool) -> Result<(), CliError> {
    let installed = names(&client.json(Method::GET, "/api/tags", None).await?).len();
    let loaded = names(&client.json(Method::GET, "/api/ps", None).await?);
    let v = json!({
        "running": true,
        "address": client.base(),
        "installed": installed,
        "loaded": loaded,
    });
    print(io, json, &v, |_| {
        let loaded = if loaded.is_empty() {
            "nenhum".to_string()
        } else {
            loaded.join(", ")
        };
        format!(
            "BURO ligado em {}\nModelos instalados: {installed}\nNa memória: {loaded}\n",
            client.base()
        )
    })
}

/// Whether the name a person wrote means the one the server shows.
fn same_model(asked: &str, shown: &str) -> bool {
    let plain = |s: &str| {
        let s = s.trim().to_ascii_lowercase().replace('/', ":");
        let s = s.strip_prefix("llamacpp:").unwrap_or(&s);
        s.strip_suffix(":latest").unwrap_or(s).to_string()
    };
    let (asked, shown) = (plain(asked), plain(shown));
    asked == shown || shown.split(':').next() == Some(asked.as_str())
}

async fn stop(client: &Client, io: &mut Io<'_>, model: &str, json: bool) -> Result<(), CliError> {
    let loaded = names(&client.json(Method::GET, "/api/ps", None).await?);
    // The one in memory, when only the family was written.
    let name = loaded.iter().find(|n| same_model(model, n));
    let wanted = name.map_or(model, String::as_str);
    let body = json!({ "model": wanted, "keep_alive": 0, "stream": false });
    let v = client
        .json(Method::POST, "/api/generate", Some(&body))
        .await?;
    let Some(name) = name else {
        return print(io, json, &v, |_| {
            format!("{model} não estava na memória.\n")
        });
    };
    // A model that is answering is not taken away.
    let now = names(&client.json(Method::GET, "/api/ps", None).await?);
    if now.contains(name) {
        return Err(CliError::Api(format!(
            "{name} está respondendo agora e continua na memória; tente de novo depois"
        )));
    }
    print(io, json, &v, |_| format!("{name} saiu da memória.\n"))
}

async fn pull(client: &Client, io: &mut Io<'_>, model: &str, json: bool) -> Result<(), CliError> {
    let body = json!({ "model": model });
    let mut lines = client.lines("/api/pull", &body).await?;
    let mut last = String::new();
    let mut done = false;
    let result = loop {
        let (raw, v) = match lines.next().await {
            Ok(Some(line)) => line,
            Ok(None) if done => break Ok(()),
            Ok(None) => break Err(CliError::Cut),
            Err(e) => break Err(e),
        };
        let status = v.get("status").and_then(Value::as_str).unwrap_or_default();
        done |= status == "success";
        if json {
            writeln!(io.out, "{raw}")?;
            io.out.flush()?;
            continue;
        }
        let Some(text) = show::progress(&v) else {
            continue;
        };
        if io.screen {
            // Written over the line before, which may have been longer.
            write!(io.err, "\r{text:<60}")?;
            io.err.flush()?;
        } else if status != last {
            writeln!(io.err, "{text}")?;
        }
        last = status.to_string();
    };
    if !last.is_empty() && io.screen {
        writeln!(io.err)?;
    }
    result?;
    if !json {
        writeln!(io.out, "{} instalado.", clean(model))?;
    }
    Ok(())
}

async fn remove(client: &Client, io: &mut Io<'_>, model: &str, json: bool) -> Result<(), CliError> {
    writeln!(
        io.err,
        "Pedindo para apagar {}. Confirme na janela do BURO em até 2 minutos.",
        clean(model)
    )?;
    let body = json!({ "model": model });
    client
        .send(Method::DELETE, "/api/delete", Some(&body))
        .await?;
    print(io, json, &json!({ "deleted": model }), |_| {
        format!("{model} apagado.\n")
    })
}

/// Starts a feed. A second time there is nothing more to read.
pub(crate) fn take<T: 'static>(feed: &mut Feed<T>) -> mpsc::UnboundedReceiver<T> {
    let feed = std::mem::replace(feed, Box::new(|| mpsc::unbounded_channel().1));
    feed()
}

/// Everything on the standard input, when it is not a person.
pub(crate) async fn piped(io: &mut Io<'_>) -> String {
    if io.typed {
        return String::new();
    }
    let mut lines = take(&mut io.lines);
    let mut out = String::new();
    while let Some(l) = lines.recv().await {
        out += &l;
        out.push('\n');
    }
    out.trim().to_string()
}

async fn embed(
    client: &Client,
    io: &mut Io<'_>,
    model: &str,
    text: Option<String>,
    json: bool,
) -> Result<(), CliError> {
    let text = match text {
        Some(t) => t,
        None => piped(io).await,
    };
    if text.is_empty() {
        return Err(CliError::Usage(format!(
            "falta o texto: buro embed {model} <texto>"
        )));
    }
    let body = json!({ "model": model, "input": text });
    let v = client.json(Method::POST, "/api/embed", Some(&body)).await?;
    let vector = v
        .pointer("/embeddings/0")
        .filter(|e| e.is_array())
        .ok_or(CliError::Cut)?;
    print(io, json, &v, |_| format!("{vector}\n"))
}

/// The process: arguments, environment and terminal of this program. The
/// caller exits with the code at once: a thread may still wait for a line.
pub fn run_process() -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("o comando buro não iniciou: {e}");
            return 1;
        }
    };
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let io = Io {
        typed: std::io::stdin().is_terminal(),
        screen: std::io::stderr().is_terminal(),
        out: &mut out,
        err: &mut err,
        lines: Box::new(stdin_lines),
        interrupts: Box::new(ctrl_c),
    };
    let code = runtime.block_on(run(&args, &Env::from_process(), io));
    let _ = out.flush();
    code
}

fn stdin_lines() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            match input.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    let text = text
                        .trim_start_matches('\u{feff}')
                        .trim_end_matches(['\r', '\n']);
                    if tx.send(text.to_string()).is_err() {
                        return;
                    }
                }
            }
        }
    });
    rx
}

/// From here on Ctrl+C no longer ends the program: whoever asked decides.
fn ctrl_c() -> mpsc::UnboundedReceiver<()> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if tx.send(()).is_err() {
                return;
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_or_any_spelling_means_the_loaded_model() {
        for asked in [
            "gemma3-12b",
            "gemma3-12b/q4_k_m",
            "GEMMA3-12B:q4_k_m",
            "llamacpp:gemma3-12b/q4_k_m",
            "gemma3-12b:latest",
        ] {
            assert!(same_model(asked, "gemma3-12b:q4_k_m"), "{asked}");
        }
        assert!(!same_model("gemma3", "gemma3-12b:q4_k_m"));
        assert!(!same_model("gemma3-12b:q8_0", "gemma3-12b:q4_k_m"));
    }

    #[test]
    fn a_text_cannot_drive_the_terminal() {
        assert_eq!(clean("\u{1b}]0;x\u{7}olá\n\tção\r"), "]0;xolá\n\tção");
    }
}
