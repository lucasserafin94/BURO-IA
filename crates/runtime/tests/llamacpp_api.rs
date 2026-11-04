//! llama.cpp embeddings go through the OpenAI-compatible endpoint.

use buro_runtime::*;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn embeddings_are_reordered_by_index() {
    let s = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                { "index": 1, "embedding": [0.0, 2.0] },
                { "index": 0, "embedding": [1.0, 0.0] }
            ]
        })))
        .mount(&s)
        .await;
    let vectors = LlamaCppAdapter::new(s.uri())
        .embed(
            "bge-m3",
            &["a".into(), "b".into()],
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(vectors, vec![vec![1.0, 0.0], vec![0.0, 2.0]]);
    assert!(LlamaCppAdapter::new(s.uri()).capabilities().can_embed);
}
