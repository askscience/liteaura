//! Folding the earlier part of a long chat into a short summary.
//!
//! After a turn whose prompt reached [`ai_context::summary_threshold`] of
//! the model's window, everything but the newest messages is rewritten as
//! terse notes (`chat_conversations.summary`), and the history the next
//! turn sends starts with those notes instead of the messages they cover.
//!
//! The notes are written by the model chosen for summaries in Settings ›
//! Assistant (`ai.summary_profile` / `ai.summary_model`), or by the chat's
//! own model when none is chosen. They are telegraphic on purpose: names,
//! numbers, decisions and open tasks, almost no verbs or articles. The
//! reader is another model, and every word kept is a token the next turns
//! pay for. They are always in English: the reader understands it whatever
//! the chat's language, and English costs the fewest tokens.
//!
//! A summarizer on the local Ollama runs on the CPU with a window sized to
//! the text and is unloaded as soon as it answers: a local chat model (Strata
//! on the Radeon) keeps the GPU, and the memory goes back right away.
use sqlx::SqlitePool;

use crate::services::ai::ResolvedAi;
use crate::services::ai_context;
use crate::services::ollama::OllamaClient;

pub const PREF_SUMMARY_PROFILE: &str = "ai.summary_profile";
pub const PREF_SUMMARY_MODEL: &str = "ai.summary_model";

/// Messages kept word for word after the summary.
const KEEP_RECENT: usize = 6;

/// The longest summary asked for, in words.
const SUMMARY_WORDS: usize = 350;

const PROMPT: &str = "Compress the conversation below into notes another AI will read to continue it.\n\
Style: caveman telegraph. No articles, no politeness, almost no verbs, fragments, arrows (→), short labels.\n\
Keep: names, numbers, dates, file paths, URLs, commands, what user asked, what was done, results, decisions, open tasks, user preferences and corrections.\n\
Drop: greetings, chit-chat, repeated content, reasoning, tool output already summarized by a result.\n\
Write in English, whatever language the conversation uses. At most {words} words. Output only the notes.";

/// The summary the next turn starts from, if the chat has one.
pub async fn current(pool: &SqlitePool, conversation_id: &str) -> Option<(String, i64)> {
    sqlx::query_as::<_, (String, i64)>(
        "SELECT summary, summary_upto FROM chat_conversations WHERE id = ?1",
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .filter(|(s, _)| !s.trim().is_empty())
}

async fn pref(pool: &SqlitePool, user_id: &str, key: &str) -> String {
    sqlx::query_scalar::<_, String>("SELECT value FROM user_preferences WHERE user_id = ?1 AND key = ?2")
        .bind(user_id)
        .bind(key)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Rewrite the chat's earlier part as notes when its last prompt used more
/// than [`ai_context::summary_threshold`] of `limit`. Best effort: a failure keeps
/// the chat as it was, and [`ai_context::fit`] still keeps requests inside.
#[allow(clippy::too_many_arguments)]
pub async fn maybe_summarize(
    pool: &SqlitePool,
    ollama: &OllamaClient,
    ollama_url: &str,
    user_id: &str,
    conversation_id: &str,
    chat: &ResolvedAi,
    used: usize,
    limit: usize,
) {
    if limit == 0 || used < ai_context::summary_threshold(limit) {
        return;
    }
    let (old, upto) = current(pool, conversation_id).await.unwrap_or_default();
    let rows: Vec<(i64, String, String)> = match sqlx::query_as(
        "SELECT rowid, role, content FROM chat_messages
         WHERE conversation_id = ?1 AND rowid > ?2 AND role IN ('user', 'assistant')
         ORDER BY timestamp ASC, rowid ASC",
    )
    .bind(conversation_id)
    .bind(upto)
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("chat summary: {e}");
            return;
        }
    };
    if rows.len() <= KEEP_RECENT {
        return;
    }
    let fold = &rows[..rows.len() - KEEP_RECENT];
    let new_upto = fold.last().map(|r| r.0).unwrap_or(upto);

    let fold_text: Vec<(String, String)> = fold.iter().map(|(_, r, c)| (r.clone(), c.clone())).collect();
    let text = notes_input(&old, &fold_text);

    // The model for summaries, else the chat's own.
    let profile = pref(pool, user_id, PREF_SUMMARY_PROFILE).await;
    let model = pref(pool, user_id, PREF_SUMMARY_MODEL).await;
    let chosen = if profile.is_empty() {
        None
    } else {
        crate::services::ai::resolve_choice(pool, ollama, user_id, &profile, &model).await
    };
    let ai = chosen.as_ref().unwrap_or(chat);
    let notes = match summarize(ai, ollama_url, text).await {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!("chat summary failed: {e}");
            return;
        }
    };
    let saved = sqlx::query(
        "UPDATE chat_conversations SET summary = ?1, summary_upto = ?2 WHERE id = ?3 AND traveler_id = ?4",
    )
    .bind(&notes)
    .bind(new_upto)
    .bind(conversation_id)
    .bind(user_id)
    .execute(pool)
    .await;
    if let Err(e) = saved {
        tracing::warn!("chat summary not saved: {e}");
        return;
    }
    // The kept transcript replays the folded messages word for word: drop it,
    // so the next turn starts from the notes.
    let _ = crate::services::agent_transcript::forget(pool, conversation_id, user_id).await;
    tracing::info!(
        "chat {conversation_id}: {} messages folded into a {}-word summary",
        fold.len(),
        notes.split_whitespace().count()
    );
}

/// What the summarizer reads: the earlier notes, then the messages.
pub fn notes_input(old: &str, messages: &[(String, String)]) -> String {
    let mut text = String::new();
    if !old.trim().is_empty() {
        text.push_str("EARLIER NOTES:\n");
        text.push_str(old.trim());
        text.push_str("\n\n");
    }
    for (role, content) in messages {
        // A long tool dump says little a summary needs; its head does.
        let content: String = content.chars().take(4_000).collect();
        text.push_str(if role == "user" { "USER: " } else { "AI: " });
        text.push_str(content.trim());
        text.push('\n');
    }
    text
}

/// Notes for `text` from `ai`: the newest part of it when it does not fit
/// the summarizer's window.
pub async fn summarize(ai: &ResolvedAi, ollama_url: &str, mut text: String) -> Result<String, String> {
    let limit = ai_context::limit_for(&ai.client, ai.model.as_deref(), ollama_url, 0).await;
    let room = ai_context::prompt_budget(limit).saturating_sub(800);
    if ai_context::estimate_tokens(&text) > room {
        let keep = room * 3;
        let chars: Vec<char> = text.chars().collect();
        text = chars[chars.len().saturating_sub(keep)..].iter().collect();
    }
    let system = PROMPT.replace("{words}", &SUMMARY_WORDS.to_string());
    let notes = match &ai.client {
        crate::services::ai::AiClient::Ollama(c) => {
            let model = ai.model.clone().unwrap_or_else(|| c.default_model().to_string());
            let needed = ai_context::estimate_tokens(&system) + ai_context::estimate_tokens(&text) + SUMMARY_WORDS * 3;
            ollama_notes(ollama_url, &model, &system, &text, needed.min(limit.max(2048))).await?
        }
        crate::services::ai::AiClient::OpenAi(_) => ai
            .client
            .chat_quick(
                vec![
                    ("system".to_string(), system),
                    ("user".to_string(), format!("{text}\n\n---\nNow the notes, in English, telegraph style, each fact once:")),
                ],
                ai.model.as_deref(),
                (SUMMARY_WORDS * 2) as u32,
            )
            .await
            .map_err(|e| e.to_string())?,
    };
    let notes = notes.trim().to_string();
    if notes.is_empty() {
        return Err("the model wrote no notes".into());
    }
    Ok(notes)
}

/// One summary on the local Ollama: on the CPU (`num_gpu` 0), with a window
/// just large enough (`num_ctx`), unloaded when done (`keep_alive` 0).
async fn ollama_notes(base: &str, model: &str, system: &str, text: &str, ctx: usize) -> Result<String, String> {
    let num_ctx = ctx.div_ceil(1024) * 1024;
    let body = serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": format!("{text}\n\n---\nNow the notes, in English, telegraph style, each fact once:") },
        ],
        "stream": false,
        "think": false,
        "keep_alive": 0,
        "options": { "num_ctx": num_ctx, "num_gpu": 0, "num_predict": SUMMARY_WORDS * 3, "temperature": 0.2, "repeat_penalty": 1.15 },
    });
    let res = reqwest::Client::new()
        .post(format!("{}/api/chat", base.trim_end_matches('/')))
        .timeout(std::time::Duration::from_secs(600))
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Ollama answered {}: {}", res.status(), res.text().await.unwrap_or_default()));
    }
    let v: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
    Ok(v["message"]["content"].as_str().unwrap_or_default().to_string())
}
