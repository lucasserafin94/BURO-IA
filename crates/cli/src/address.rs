//! Where BURO's server is and its key: the options, then the environment,
//! then the note BURO leaves in its data folder while the server is on.

use crate::CliError;
use std::collections::HashMap;
use std::path::PathBuf;

const DEFAULT: &str = "http://127.0.0.1:11434";
/// BURO's identifier: the name of its data folder.
const APP_ID: &str = "ai.buro.desktop";
/// Written by the app (`apps/desktop/src-tauri/src/api_server.rs`). It has
/// the address and never the key.
const ADDRESS_FILE: &str = "api-server.json";

/// The environment variables, passed in so tests choose them.
#[derive(Debug, Clone, Default)]
pub struct Env(pub HashMap<String, String>);

impl Env {
    pub fn from_process() -> Self {
        Self(
            std::env::vars_os()
                .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
                .collect(),
        )
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
    }

    /// `BURO_API_KEY`. The key is in the system's vault, which this program
    /// does not open.
    pub(crate) fn key(&self) -> Option<String> {
        self.get("BURO_API_KEY").map(str::to_string)
    }

    /// The app's data folder, as Tauri names it on each system.
    fn data_dir(&self) -> Option<PathBuf> {
        if let Some(d) = self.get("BURO_DATA_DIR") {
            return Some(d.into());
        }
        let home = || self.get("HOME").map(PathBuf::from);
        let base = if cfg!(windows) {
            self.get("APPDATA").map(PathBuf::from)
        } else if cfg!(target_os = "macos") {
            home().map(|h| h.join("Library").join("Application Support"))
        } else {
            self.get("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| home().map(|h| h.join(".local").join("share")))
        };
        base.map(|b| b.join(APP_ID))
    }

    fn noted(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.data_dir()?.join(ADDRESS_FILE)).ok()?;
        let note: serde_json::Value = serde_json::from_str(&text).ok()?;
        base_url(note.get("url")?.as_str()?)
    }

    pub(crate) fn address(&self, option: Option<&str>) -> Result<String, CliError> {
        let given = option
            .map(|v| ("--host", v))
            .or_else(|| self.get("BURO_HOST").map(|v| ("BURO_HOST", v)))
            .or_else(|| self.get("OLLAMA_HOST").map(|v| ("OLLAMA_HOST", v)));
        match given {
            Some((from, v)) => base_url(v).ok_or_else(|| {
                CliError::Usage(format!(
                    "o endereço em {from} não serve: \"{v}\" (exemplo: 127.0.0.1:11434)"
                ))
            }),
            None => Ok(self.noted().unwrap_or_else(|| DEFAULT.into())),
        }
    }
}

/// An address as Ollama's program reads `OLLAMA_HOST`: `pc`, `pc:8080`,
/// `:8080`, `http://pc`, `[::1]:8080`. "Every interface" is where a server
/// listens; a client goes to this computer.
fn base_url(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches(['"', '\'']);
    let (scheme, rest, default_port) = match raw.split_once("://") {
        None => ("http", raw, 11434),
        Some((s, rest)) if s.eq_ignore_ascii_case("http") => ("http", rest, 80),
        Some((s, rest)) if s.eq_ignore_ascii_case("https") => ("https", rest, 443),
        Some(_) => return None,
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains(['@', '?', '#', ' ']) {
        return None;
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        (format!("[{h}]"), after.strip_prefix(':'))
    } else if authority.matches(':').count() > 1 {
        (format!("[{authority}]"), None)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (authority.to_string(), None),
        }
    };
    let port: u16 = match port {
        None | Some("") => default_port,
        Some(p) => p.parse().ok()?,
    };
    let host = match host.as_str() {
        "" | "0.0.0.0" | "[::]" => "127.0.0.1",
        h => h,
    };
    let url = format!("{scheme}://{host}:{port}");
    reqwest::Url::parse(&url).ok().map(|_| url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_as_ollama_does() {
        for (given, url) in [
            ("127.0.0.1", "http://127.0.0.1:11434"),
            ("pc:8080", "http://pc:8080"),
            (":8080", "http://127.0.0.1:8080"),
            ("0.0.0.0", "http://127.0.0.1:11434"),
            ("0.0.0.0:11500", "http://127.0.0.1:11500"),
            ("http://pc", "http://pc:80"),
            ("https://pc/", "https://pc:443"),
            ("http://pc:11434/", "http://pc:11434"),
            ("[::1]:9", "http://[::1]:9"),
            ("::1", "http://[::1]:11434"),
            ("\"pc:1\"", "http://pc:1"),
        ] {
            assert_eq!(base_url(given).as_deref(), Some(url), "{given}");
        }
        for bad in ["ftp://pc", "pc:porta", "pc:70000", "eu:senha@pc", "a b"] {
            assert_eq!(base_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_option_wins_then_the_environment_then_buros_note() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = Env::default();
        let set = |env: &mut Env, k: &str, v: &str| {
            env.0.insert(k.into(), v.into());
        };
        set(&mut env, "BURO_DATA_DIR", &dir.path().to_string_lossy());
        assert_eq!(env.address(None).unwrap(), DEFAULT);
        let note = dir.path().join(ADDRESS_FILE);
        std::fs::write(&note, "{\"url\":\"http://127.0.0.1:11500\"}").unwrap();
        assert_eq!(env.address(None).unwrap(), "http://127.0.0.1:11500");
        set(&mut env, "OLLAMA_HOST", "pc:1");
        assert_eq!(env.address(None).unwrap(), "http://pc:1");
        set(&mut env, "BURO_HOST", "pc:2");
        assert_eq!(env.address(None).unwrap(), "http://pc:2");
        assert_eq!(env.address(Some("pc:3")).unwrap(), "http://pc:3");
        assert!(matches!(
            env.address(Some("ftp://x")),
            Err(CliError::Usage(_))
        ));
    }
}
