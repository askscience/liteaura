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

/// A ceiling on one part's notes, in tokens, only against a model that loops.
const NOTES_MAX_TOKENS: usize = 1_200;
/// Extra room for a model that always reasons before it writes.
const THINK_TOKENS: usize = 3_000;

/// The chat is summarized in parts of about this many tokens: a small model
/// keeps every topic of a short part, where on a long text it mostly keeps
/// the last one.
const PART_TOKENS: usize = 1_800;

/// Earlier notes up to this size are kept as they are; longer ones are
/// summarized again with the rest.
const OLD_KEEP_TOKENS: usize = 1_500;

const PROMPT: &str = "Compress the conversation below into notes another AI will read to continue it.\n\
Style: caveman telegraph. No articles, no politeness, almost no verbs, fragments, arrows (→), short labels.\n\
Cover every topic of the conversation, in order. For each: what user asked, what was done, results, decisions, open tasks.\n\
Keep exact: names, numbers, dates, file paths, URLs, commands, user preferences and corrections.\n\
Drop: greetings, chit-chat, repeated content, reasoning, tool output already summarized by a result.\n\
This is one part of a longer conversation. About {words} words: everything important, nothing else.\n\
Write in English, whatever language the conversation uses. Output only the notes.";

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

    // The model for summaries, else the chat's own.
    let profile = pref(pool, user_id, PREF_SUMMARY_PROFILE).await;
    let model = pref(pool, user_id, PREF_SUMMARY_MODEL).await;
    let chosen = if profile.is_empty() {
        None
    } else {
        crate::services::ai::resolve_choice(pool, ollama, user_id, &profile, &model).await
    };
    let ai = chosen.as_ref().unwrap_or(chat);
    let notes = match summarize_chat(ai, ollama_url, &old, &fold_text).await {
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

/// The parts the summarizer reads, in order: earlier notes too long to keep
/// as they are, then the messages, grouped up to [`PART_TOKENS`].
pub fn parts(old: &str, messages: &[(String, String)]) -> Vec<String> {
    let mut parts = Vec::new();
    if ai_context::estimate_tokens(old) > OLD_KEEP_TOKENS {
        parts.push(format!("EARLIER NOTES:\n{}\n", old.trim()));
    }
    let mut part = String::new();
    for (role, content) in messages {
        // A long tool dump says little a summary needs; its head does.
        let content: String = content.chars().take(4_000).collect();
        let line = format!("{}{}\n", if role == "user" { "USER: " } else { "AI: " }, content.trim());
        if !part.is_empty()
            && ai_context::estimate_tokens(&part) + ai_context::estimate_tokens(&line) > PART_TOKENS
        {
            parts.push(std::mem::take(&mut part));
        }
        part.push_str(&line);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

/// Notes for the earlier notes `old` and `messages`, part by part, each
/// asked for about a fifth of its length.
pub async fn summarize_chat(
    ai: &ResolvedAi,
    ollama_url: &str,
    old: &str,
    messages: &[(String, String)],
) -> Result<String, String> {
    let mut notes = Vec::new();
    if !old.trim().is_empty() && ai_context::estimate_tokens(old) <= OLD_KEEP_TOKENS {
        notes.push(old.trim().to_string());
    }
    let parts = parts(old, messages);
    let last = parts.len().saturating_sub(1);
    for (i, part) in parts.into_iter().enumerate() {
        let words = (ai_context::estimate_tokens(&part) / 5).clamp(30, 400);
        notes.push(summarize(ai, ollama_url, part, words, i == last).await?);
    }
    Ok(notes.join("\n"))
}

/// Notes for one part, in about `words` words (`last`: the summarizer may
/// be unloaded after it).
pub async fn summarize(
    ai: &ResolvedAi,
    ollama_url: &str,
    mut text: String,
    words: usize,
    last: bool,
) -> Result<String, String> {
    let limit = ai_context::limit_for(&ai.client, ai.model.as_deref(), ollama_url, 0).await;
    let room = ai_context::prompt_budget(limit).saturating_sub(800);
    if ai_context::estimate_tokens(&text) > room {
        let keep = room * 3;
        let chars: Vec<char> = text.chars().collect();
        text = chars[chars.len().saturating_sub(keep)..].iter().collect();
    }
    let system = PROMPT.replace("{words}", &words.to_string());
    let tail = format!("{text}\n\n---\nNow the notes for this part, in English, telegraph style, each fact once:");
    let notes = match &ai.client {
        crate::services::ai::AiClient::Ollama(c) => {
            let model = ai.model.clone().unwrap_or_else(|| c.default_model().to_string());
            let thinks = ollama_thinks(ollama_url, &model).await;
            let out = NOTES_MAX_TOKENS + if thinks { THINK_TOKENS } else { 0 };
            let needed = ai_context::estimate_tokens(&system) + ai_context::estimate_tokens(&tail) + out;
            ollama_notes(ollama_url, &model, &system, &tail, needed.min(limit.max(2048)), out, thinks, last).await?
        }
        crate::services::ai::AiClient::OpenAi(_) => ai
            .client
            .chat_quick(
                vec![("system".to_string(), system), ("user".to_string(), tail)],
                ai.model.as_deref(),
                NOTES_MAX_TOKENS as u32,
            )
            .await
            .map_err(|e| e.to_string())?,
    };
    let notes = strip_thinking(&notes);
    if notes.is_empty() {
        return Err("the model wrote no notes".into());
    }
    Ok(notes)
}

/// One summary on the local Ollama: on the CPU (`num_gpu` 0), with a window
/// just large enough (`num_ctx`), unloaded after the last part (`keep_alive`
/// 0; a minute between parts).
/// Whether an Ollama model reasons (`capabilities` holds "thinking"). Such
/// a model may reason even when asked not to; with `think` on, Ollama keeps
/// the reasoning out of the answer.
async fn ollama_thinks(base: &str, model: &str) -> bool {
    let res = reqwest::Client::new()
        .post(format!("{}/api/show", base.trim_end_matches('/')))
        .timeout(std::time::Duration::from_secs(10))
        .json(&serde_json::json!({ "model": model }))
        .send()
        .await;
    let Ok(res) = res else { return false };
    let v: serde_json::Value = res.json().await.unwrap_or_default();
    v["capabilities"].as_array().is_some_and(|c| c.iter().any(|x| x == "thinking"))
}

/// The notes without any reasoning a model left in its answer
/// (`<think>…</think>`; an unclosed one runs to the end).
pub fn strip_thinking(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("<think>") {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find("</think>") {
            Some(j) => &rest[i + j + "</think>".len()..],
            None => "",
        };
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[allow(clippy::too_many_arguments)]
async fn ollama_notes(
    base: &str,
    model: &str,
    system: &str,
    text: &str,
    ctx: usize,
    out: usize,
    thinks: bool,
    last: bool,
) -> Result<String, String> {
    let num_ctx = ctx.div_ceil(1024) * 1024;
    let body = serde_json::json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": text },
        ],
        "stream": false,
        "think": thinks,
        "keep_alive": if last { serde_json::json!(0) } else { serde_json::json!("1m") },
        "options": { "num_ctx": num_ctx, "num_gpu": 0, "num_predict": out, "temperature": 0.2, "repeat_penalty": 1.15 },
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

#[cfg(test)]
mod tests {
    use super::strip_thinking;

    #[test]
    fn reasoning_left_in_the_answer_is_dropped() {
        assert_eq!(strip_thinking("<think>\nplan\n</think>\n- user: asks X"), "- user: asks X");
        assert_eq!(strip_thinking("- a\n<think>more"), "- a");
        assert_eq!(strip_thinking("<think>only reasoning, cut off"), "");
        assert_eq!(strip_thinking("- a <think>x</think> - b"), "- a  - b");
        assert_eq!(strip_thinking("  - plain notes  "), "- plain notes");
    }
}
