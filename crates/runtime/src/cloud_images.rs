//! Single-image generation/edit transport; never downloads URLs from responses.
use crate::{RuntimeError, RuntimeResult};
use base64::Engine;
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

pub struct OpenAiImages {
    client: reqwest::Client,
    endpoint: String,
}
impl OpenAiImages {
    pub fn new() -> RuntimeResult<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(180))
                .build()?,
            endpoint: "https://api.openai.com/v1".into(),
        })
    }

    /// reference: original image bytes and verified MIME, not a text description.
    pub async fn generate(
        &self,
        key: &str,
        model: &str,
        prompt: &str,
        reference: Option<(Vec<u8>, &str)>,
        cancel: CancellationToken,
    ) -> RuntimeResult<Vec<u8>> {
        let request = if let Some((bytes, mime)) = reference {
            let image = reqwest::multipart::Part::bytes(bytes).file_name("reference").mime_str(mime)?;
            self.client.post(format!("{}/images/edits", self.endpoint)).multipart(reqwest::multipart::Form::new().text("model", model.to_string()).text("prompt", prompt.to_string()).text("n", "1").text("size", "1024x1024").text("output_format", "png").part("image", image))
        } else {
            self.client.post(format!("{}/images/generations", self.endpoint)).json(&json!({"model":model,"prompt":prompt,"n":1,"size":"1024x1024","output_format":"png"}))
        }.bearer_auth(key);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(RuntimeError::Cancelled),
            result = self.receive(request) => result,
        }
    }

    async fn receive(&self, request: reqwest::RequestBuilder) -> RuntimeResult<Vec<u8>> {
        let response = request.send().await?;
        if !response.status().is_success() {
            // Provider messages may echo credentials or user content. Keep only status.
            return Err(RuntimeError::Remote(format!(
                "OpenAI Images: HTTP {}. Verifique acesso ao modelo, saldo e o pedido no provedor.",
                response.status()
            )));
        }
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if body.len() + chunk.len() > 44 * 1024 * 1024 {
                return Err(RuntimeError::Protocol(
                    "Resposta de imagem excede o limite de tamanho.".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
        decode_image(&body)
    }
}

fn decode_image(body: &[u8]) -> RuntimeResult<Vec<u8>> {
    let json: Value = serde_json::from_slice(body)
        .map_err(|_| RuntimeError::Protocol("Resposta de imagem inválida.".into()))?;
    let encoded = json["data"][0]["b64_json"].as_str().ok_or_else(|| {
        RuntimeError::Protocol("O provedor não retornou uma imagem em base64.".into())
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| RuntimeError::Protocol("Imagem base64 inválida.".into()))?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(RuntimeError::Protocol(
            "O provedor não retornou PNG.".into(),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        matchers::{body_string_contains, header, method, path},
        Mock, MockServer, ResponseTemplate,
    };

    #[tokio::test]
    async fn edit_sends_original_image_as_multipart() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/images/edits"))
            .and(header("authorization", "Bearer test-key"))
            .and(body_string_contains("ORIGINAL-PHOTO"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data":[{"b64_json":"iVBORw0KGgo="}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let mut client = OpenAiImages::new().unwrap();
        client.endpoint = server.uri();
        let bytes = client
            .generate(
                "test-key",
                "test-image-model",
                "Retrato",
                Some((b"ORIGINAL-PHOTO".to_vec(), "image/png")),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));
    }

    #[tokio::test]
    async fn generation_and_cancellation_use_the_correct_path() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/images/generations"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"data":[{"b64_json":"iVBORw0KGgo="}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let mut client = OpenAiImages::new().unwrap();
        client.endpoint = server.uri();
        assert!(client
            .generate("test", "model", "foto", None, CancellationToken::new())
            .await
            .is_ok());
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            client.generate("test", "model", "foto", None, cancel).await,
            Err(RuntimeError::Cancelled)
        ));
    }

    #[test]
    fn rejects_missing_or_non_image_results() {
        assert!(decode_image(br#"{"data":[{"url":"https://example.com/x"}]}"#).is_err());
        assert!(decode_image(br#"{"data":[{"b64_json":"dGV4dA=="}]}"#).is_err());
    }
}
