//! Try the chat summary on a real conversation, read-only:
//! `cargo run --release --example summary_try -- <db> <conversation-id> <ollama-model> [keep]`
//! Prints how long it took, the notes, and how many tokens they save.
use shiny::services::ai::{AiClient, ResolvedAi};
use shiny::services::{ai_context, chat_summary};
use shiny::services::ollama::OllamaClient;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::SqlitePool;
use std::str::FromStr;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (db, conv, model) = (&a[1], &a[2], &a[3]);
    let keep: usize = a.get(4).and_then(|k| k.parse().ok()).unwrap_or(6);
    let url = std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    let pool = SqlitePool::connect_with(SqliteConnectOptions::from_str(&format!("sqlite://{db}")).unwrap().read_only(true))
        .await
        .unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT role, content FROM chat_messages WHERE conversation_id = ?1 AND role IN ('user','assistant')
         ORDER BY timestamp ASC, rowid ASC",
    )
    .bind(conv)
    .fetch_all(&pool)
    .await
    .unwrap();
    let fold = &rows[..rows.len().saturating_sub(keep)];
    let parts = chat_summary::parts("", fold);
    let text: String = parts.concat();
    let ai = ResolvedAi { client: AiClient::Ollama(OllamaClient::new(url.clone(), model.clone())), model: Some(model.clone()) };
    let t = std::time::Instant::now();
    let notes = chat_summary::summarize_chat(&ai, &url, "", fold).await;
    let secs = t.elapsed().as_secs_f32();
    println!("messages folded: {} of {}", fold.len(), rows.len());
    println!("input: {} chars, ~{} tokens, {} parts", text.chars().count(), ai_context::estimate_tokens(&text), parts.len());
    match notes {
        Ok(n) => {
            println!("time: {secs:.1} s");
            println!("notes: {} words, ~{} tokens\n---\n{n}\n---", n.split_whitespace().count(), ai_context::estimate_tokens(&n));
        }
        Err(e) => println!("failed after {secs:.1} s: {e}"),
    }
}
