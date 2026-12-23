//! The HTTP side: BURO's local API and nothing else.

use crate::CliError;
use reqwest::{Method, Response};
use serde_json::Value;
use std::time::Duration;

pub(crate) struct Client {
    http: reqwest::Client,
    base: String,
    key: Option<String>,
}

/// A streamed answer, one JSON per line.
pub(crate) struct Lines {
    resp: Response,
    buf: Vec<u8>,
    ended: bool,
}

impl Lines {
    /// The next line, as it came and read. `None` at the end. Safe to drop
    /// while it waits: nothing read is lost.
    pub async fn next(&mut self) -> Result<Option<(String, Value)>, CliError> {
        loop {
            if let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line).trim().to_string();
                if line.is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line).map_err(|_| CliError::Cut)?;
                if let Some(e) = error_of(&value) {
                    return Err(CliError::Api(e));
                }
                return Ok(Some((line, value)));
            }
            if self.ended {
                return Ok(None);
            }
            match self.resp.chunk().await {
                Ok(Some(bytes)) => self.buf.extend_from_slice(&bytes),
                Ok(None) => {
                    self.ended = true;
                    self.buf.push(b'\n');
                }
                Err(_) => return Err(CliError::Cut),
            }
        }
    }
}

/// `{"error": "…"}`, or OpenAI's `{"error": {"message": "…"}}`.
fn error_of(v: &Value) -> Option<String> {
    let e = v.get("error")?;
    e.as_str()
        .or_else(|| e.get("message").and_then(Value::as_str))
        .map(str::to_string)
}

impl Client {
    pub fn new(base: String, key: Option<String>) -> Result<Self, CliError> {
        // Models load for minutes: only connecting has a limit. A proxy set
        // for the internet must not see the local server's requests.
        let http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| CliError::Api(e.to_string()))?;
        Ok(Self { http, base, key })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Whether BURO answers here. Asked without the key: on this port there
    /// may be another program, usually Ollama, and the key is not for it.
    pub async fn find_buro(&self) -> Result<(), CliError> {
        let asked = self
            .http
            .get(format!("{}/", self.base))
            .timeout(Duration::from_secs(10))
            .send()
            .await;
        let said = match asked {
            Ok(r) => r.text().await.unwrap_or_default(),
            Err(_) => return Err(CliError::Off(self.base.clone())),
        };
        if said.contains("BURO") {
            Ok(())
        } else {
            Err(CliError::NotBuro(self.base.clone()))
        }
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Response, CliError> {
        let mut req = self.http.request(method, format!("{}{path}", self.base));
        if let Some(k) = &self.key {
            req = req.bearer_auth(k);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|e| {
            if e.is_connect() {
                CliError::Off(self.base.clone())
            } else {
                CliError::Cut
            }
        })?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let text = resp.text().await.unwrap_or_default();
        let said = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| error_of(&v))
            .unwrap_or_else(|| format!("o BURO respondeu com o erro {}", status.as_u16()));
        Err(if status.as_u16() == 401 {
            CliError::Api(format!(
                "{said}\nA chave está no BURO, em Configurações → Servidor local (API). Ponha-a na \
                 variável BURO_API_KEY ou use --key."
            ))
        } else {
            CliError::Api(said)
        })
    }

    pub async fn json(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, CliError> {
        let resp = self.send(method, path, body).await?;
        resp.json().await.map_err(|_| CliError::Cut)
    }

    pub async fn lines(&self, path: &str, body: &Value) -> Result<Lines, CliError> {
        Ok(Lines {
            resp: self.send(Method::POST, path, Some(body)).await?,
            buf: Vec::new(),
            ended: false,
        })
    }
}
