//! Try the chat summary on a real conversation, read-only:
//! `[ALL=1] [SHOW_TOOLS=1] cargo run --release --example summary_try -- <db> <conversation-id> <ai> [old|update]`
//!
//! `<ai>` is a saved setup (`profile:<id>`, its default model) or a model on
//! the local Ollama. `old` runs the previous free-form telegraph notes for a
//! comparison; `update` summarizes the first half, then updates those notes
//! with the second half. Prints the time, the notes and their size.
use shiny::services::ai::{AiClient, ResolvedAi};
use shiny::services::ollama::OllamaClient;
use shiny::services::{ai_context, chat_summary};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::SqlitePool;
use std::str::FromStr;

const OLD_PROMPT: &str = "Compress the conversation below into notes another AI will read to continue it.\n\
Style: caveman telegraph. No articles, no politeness, almost no verbs, fragments, arrows (→), short labels.\n\
Cover every topic of the conversation, in order. For each: what user asked, what was done, results, decisions, open tasks.\n\
Keep exact: names, numbers, dates, file paths, URLs, commands, user preferences and corrections.\n\
Drop: greetings, chit-chat, repeated content, reasoning, tool output already summarized by a result.\n\
This is one part of a longer conversation. About {words} words: everything important, nothing else.\n\
Write in English, whatever language the conversation uses. Output only the notes.";

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (db, conv, spec) = (&a[1], &a[2], &a[3]);
    let mode = a.get(4).map(String::as_str).unwrap_or("new");
    let url = std::env::var("OLLAMA_URL").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    let pool = SqlitePool::connect_with(SqliteConnectOptions::from_str(&format!("sqlite://{db}")).unwrap().read_only(true))
        .await
        .unwrap();
    let user: String = sqlx::query_scalar("SELECT traveler_id FROM chat_conversations WHERE id = ?1")
        .bind(conv)
        .fetch_one(&pool)
        .await
        .unwrap();
    let ollama = OllamaClient::new(url.clone(), String::new());
    let ai = match spec.strip_prefix("profile:") {
        Some(id) => shiny::services::ai::resolve_choice(&pool, &ollama, &user, id, "").await.expect("setup"),
        None => ResolvedAi { client: AiClient::Ollama(OllamaClient::new(url.clone(), spec.clone())), model: Some(spec.clone()) },
    };
    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT rowid, role, content FROM chat_messages WHERE conversation_id = ?1 AND role IN ('user','assistant','tool')
         ORDER BY timestamp ASC, rowid ASC",
    )
    .bind(conv)
    .fetch_all(&pool)
    .await
    .unwrap();
    let limit = ai_context::limit_for(&ai.client, ai.model.as_deref(), &url, 0).await;
    // `ALL=1` folds everything but the last exchange (as a small window does).
    let limit_for_fold = if std::env::var("ALL").is_ok() { 4_000 } else { limit };
    let (fold, _) = chat_summary::fold(&rows, limit_for_fold).expect("nothing to fold");
    let tools = fold.iter().filter(|(r, _)| r == "tool").count();
    if std::env::var("SHOW_TOOLS").is_ok() {
        fold.iter().filter(|(r, _)| r == "tool").for_each(|(_, l)| println!("TOOL: {l}"));
    }
    println!("window {limit}; {} lines folded ({tools} tool lines) of {} rows", fold.len(), rows.len());
    let chars: usize = fold.iter().map(|(_, c)| c.chars().count()).sum();
    println!("input {chars} chars, ~{} tokens", chars / 3);

    let t = std::time::Instant::now();
    let notes = match mode {
        "old" => old_notes(&ai, &fold.iter().filter(|(r, _)| r != "tool").cloned().collect::<Vec<_>>()).await,
        "update" => {
            let half = fold.len() / 2;
            let first = chat_summary::summarize_chat(&ai, &url, "", &fold[..half]).await;
            match first {
                Ok(n) => {
                    println!("--- notes after the first half ({:.1} s) ---\n{n}\n", t.elapsed().as_secs_f32());
                    chat_summary::summarize_chat(&ai, &url, &n, &fold[half..]).await
                }
                Err(e) => Err(e),
            }
        }
        _ => {
            let budget = chat_summary::part_budget(&ai, &url).await;
            println!("parts: {} of up to {budget} tokens", chat_summary::parts(&fold, budget).len());
            chat_summary::summarize_chat(&ai, &url, "", &fold).await
        }
    };
    let secs = t.elapsed().as_secs_f32();
    match notes {
        Ok(n) => {
            println!(
                "time {secs:.1} s; notes {} words, ~{} tokens; headings ok: {}\n---\n{n}\n---",
                n.split_whitespace().count(),
                ai_context::estimate_tokens(&n),
                chat_summary::well_formed(&n)
            );
        }
        Err(e) => println!("failed after {secs:.1} s: {e}"),
    }
}

/// The previous way: free notes, in parts of 1,800 tokens, each asked for a
/// fifth of its length, joined.
async fn old_notes(ai: &ResolvedAi, fold: &[(String, String)]) -> Result<String, String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    for (role, content) in fold {
        let content: String = content.chars().take(4_000).collect();
        let line = format!("{}{}\n", if role == "user" { "USER: " } else { "AI: " }, content.trim());
        if !part.is_empty() && ai_context::estimate_tokens(&part) + ai_context::estimate_tokens(&line) > 1_800 {
            parts.push(std::mem::take(&mut part));
        }
        part.push_str(&line);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    let mut notes = Vec::new();
    for part in parts {
        let words = (ai_context::estimate_tokens(&part) / 5).clamp(30, 400);
        let system = OLD_PROMPT.replace("{words}", &words.to_string());
        let tail = format!("{part}\n\n---\nNow the notes for this part, in English, telegraph style, each fact once:");
        let n = ai
            .client
            .chat_quick(vec![("system".into(), system), ("user".into(), tail)], ai.model.as_deref(), 1_200)
            .await
            .map_err(|e| e.to_string())?;
        notes.push(chat_summary::strip_thinking(&n));
    }
    Ok(notes.join("\n"))
}
