//! Live check of the search providers: `cargo run -p buro-web --example search -- "query"`

use buro_web::{SearchProvider, WikipediaProvider};

#[tokio::main]
async fn main() {
    let q = std::env::args().nth(1).unwrap_or_else(|| "RTX 5090".into());
    let w = WikipediaProvider::new(vec!["pt".into(), "en".into()]);
    match w.search(&q, 3).await {
        Ok(results) => {
            for r in results {
                println!(
                    "- {} | {} | {}",
                    r.title,
                    r.url,
                    r.snippet.chars().take(120).collect::<String>()
                );
            }
        }
        Err(e) => eprintln!("search failed: {e}"),
    }
}
