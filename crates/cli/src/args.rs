//! The command line, read by hand: a dozen words need no parser crate.

use crate::CliError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Help,
    Version,
    List,
    Ps,
    Status,
    Show(String),
    Run {
        model: String,
        prompt: Option<String>,
    },
    Stop(Vec<String>),
    Pull(String),
    Rm(Vec<String>),
    Embed {
        model: String,
        text: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Args {
    pub command: Command,
    pub json: bool,
    pub host: Option<String>,
    pub key: Option<String>,
}

fn usage(message: impl Into<String>) -> CliError {
    CliError::Usage(message.into())
}

/// Options are taken anywhere, up to a `--`: what follows is text.
pub(crate) fn parse(args: &[String]) -> Result<Args, CliError> {
    let (mut json, mut help, mut version) = (false, false, false);
    let (mut host, mut key) = (None, None);
    let mut words: Vec<String> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        match name {
            "--" => {
                words.extend(rest.by_ref().cloned());
            }
            "--json" => json = true,
            "-h" | "--help" => help = true,
            "-V" | "--version" => version = true,
            "--host" | "--key" => {
                let value = inline
                    .or_else(|| rest.next().cloned())
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| usage(format!("{name} precisa de um valor")))?;
                if name == "--host" {
                    host = Some(value);
                } else {
                    key = Some(value);
                }
            }
            _ if arg.len() > 1 && arg.starts_with('-') => {
                return Err(usage(format!(
                    "não conheço a opção {arg} (se faz parte do texto, escreva -- antes dele)"
                )));
            }
            _ => words.push(arg.clone()),
        }
    }
    let command = if help {
        Command::Help
    } else if version {
        Command::Version
    } else {
        command(words)?
    };
    Ok(Args {
        command,
        json,
        host,
        key,
    })
}

fn command(words: Vec<String>) -> Result<Command, CliError> {
    let mut words = words.into_iter();
    let Some(name) = words.next() else {
        return Ok(Command::Help);
    };
    let rest: Vec<String> = words.collect();
    let none = |c: Command| {
        if rest.is_empty() {
            Ok(c)
        } else {
            Err(usage(format!("\"buro {name}\" não recebe mais nada")))
        }
    };
    let models = || -> Result<Vec<String>, CliError> {
        if rest.is_empty() {
            Err(usage(format!(
                "diga o modelo: buro {name} <modelo> (veja os nomes com \"buro list\")"
            )))
        } else {
            Ok(rest.clone())
        }
    };
    let one = || -> Result<String, CliError> {
        match models()?.as_slice() {
            [m] => Ok(m.clone()),
            _ => Err(usage(format!("\"buro {name}\" recebe um modelo só"))),
        }
    };
    let model_and_text = || -> Result<(String, Option<String>), CliError> {
        let mut all = models()?;
        let model = all.remove(0);
        Ok((model, (!all.is_empty()).then(|| all.join(" "))))
    };
    match name.as_str() {
        "help" | "ajuda" => Ok(Command::Help),
        "version" => none(Command::Version),
        "list" | "ls" => none(Command::List),
        "ps" => none(Command::Ps),
        "status" => none(Command::Status),
        "show" => one().map(Command::Show),
        "pull" => one().map(Command::Pull),
        "stop" => models().map(Command::Stop),
        "rm" => models().map(Command::Rm),
        "run" => model_and_text().map(|(model, prompt)| Command::Run { model, prompt }),
        "embed" => model_and_text().map(|(model, text)| Command::Embed { model, text }),
        _ => Err(usage(format!("não conheço o comando \"{name}\""))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &[&str]) -> Result<Args, CliError> {
        parse(&line.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn options_are_taken_anywhere_and_text_is_joined() {
        let a = read(&["run", "--json", "m", "que", "horas", "--host=pc:1", "são?"]).unwrap();
        assert!(a.json);
        assert_eq!(a.host.as_deref(), Some("pc:1"));
        let prompt = Some("que horas são?".to_string());
        let model = "m".to_string();
        assert_eq!(a.command, Command::Run { model, prompt });
        let a = read(&["--key", "k", "run", "m", "--", "--json", "-5"]).unwrap();
        assert!(!a.json);
        assert_eq!(a.key.as_deref(), Some("k"));
        assert!(matches!(a.command, Command::Run { prompt: Some(p), .. } if p == "--json -5"));
    }

    #[test]
    fn mistakes_are_explained_and_nothing_is_guessed() {
        for line in [
            &["apagar"][..],
            &["rm"],
            &["show", "a", "b"],
            &["list", "x"],
            &["run", "m", "--temperatura"],
            &["--host"],
            &["list", "--key="],
        ] {
            assert!(matches!(read(line), Err(CliError::Usage(_))), "{line:?}");
        }
        for line in [&[][..], &["ajuda"], &["rm", "--help"]] {
            assert_eq!(read(line).unwrap().command, Command::Help, "{line:?}");
        }
        assert_eq!(read(&["ls"]).unwrap().command, Command::List);
    }
}
