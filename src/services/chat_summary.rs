//! Folding the earlier part of a long chat into a short summary.
//!
//! After a turn whose prompt reached [`ai_context::summary_threshold`] of
//! the model's window, everything but the newest messages is rewritten as
//! terse notes (`chat_conversations.summary`), and the history the next
//! turn sends starts with those notes instead of the messages they cover.
//!
//! The notes are written by the model chosen for summaries in Settings ›
//! Assistant (`ai.summary_profile` / `ai.summary_model`), or by the chat's
//! own model when none is chosen. They follow fixed headings ([`HEADINGS`]):
//! the goal, the user's open requests in their own words, rules, decisions,
//! what is done, under way and blocked, the next moves, the files and the
//! facts the work depends on. A model that picks up the chat needs to know
//! where the work stands, not only what was said. Under each heading the
//! lines are telegraphic: names, numbers, paths, almost no verbs or
//! articles. The reader is another model, and every word kept is a token
//! the next turns pay for. They are always in English: the reader
//! understands it whatever the chat's language, and English costs the
//! fewest tokens.
//!
//! A second summary updates the first rather than adding notes after it:
//! finished work moves to DONE, solved blockers and answered requests go.
//! A long stretch is read in parts, each one updating the notes the part
//! before left. What is read is shortened only as far as needed
//! ([`parts`]): long messages to their head and tail, then the assistant's
//! answers to a line, so most chats go in one part.
//!
//! The newest messages stay word for word, about [`KEEP_TOKENS`] of them.
//! A chat is summarized when its prompt passes
//! [`ai_context::summary_threshold`], or when it has more messages than the
//! history window sends, so nothing falls out unsummarized.
//!
//! A reply in which the model summarized the conversation by itself
//! (`<analysis>`/`<summary>` blocks, see [`is_self_summary`]) is neither
//! summarized nor sent back to the model: copied forward, such a reply
//! invites another one, turn after turn.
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

/// The newest messages kept word for word after the summary, in tokens (at
/// most 15% of a small window, and at most [`KEEP_MAX_MESSAGES`] messages).
pub const KEEP_TOKENS: usize = 15_000;
const KEEP_MAX_MESSAGES: usize = 20;

/// A chat with more messages than this since its summary is summarized: the
/// history window sends no more (`api::agent` asks for 40).
const FOLD_AT_MESSAGES: usize = 40;

/// A ceiling on the notes, in tokens, only against a model that loops.
const NOTES_MAX_TOKENS: usize = 1_800;
/// Extra room for a model that always reasons before it writes.
const THINK_TOKENS: usize = 3_000;

/// A model on the local Ollama reads the chat in parts of about this many
/// tokens: a small model keeps every topic of a short part, where on a long
/// text it mostly keeps the last one.
const SMALL_PART_TOKENS: usize = 1_800;
/// Other summarizers read up to this much at once.
const PART_TOKENS: usize = 24_000;

/// The headings of the notes, in order.
pub const HEADINGS: &[&str] = &["GOAL", "USER ASKED", "RULES", "DECIDED", "DONE", "DOING", "BLOCKED", "NEXT", "FILES", "FACTS"];

const PROMPT: &str = "You keep the working notes of a chat between a user and an AI assistant. \
Another AI will read only these notes and the newest messages, then carry on the work.\n\
Write the notes under these headings, in this order, each heading alone on its line, then short lines starting with \"- \":\n\
GOAL: what the user is after, one or two lines\n\
USER ASKED: requests not yet done or answered, in the user's exact words\n\
RULES: preferences, limits and corrections the user gave\n\
DECIDED: choices made, with the reason in a few words\n\
DONE: finished work\n\
DOING: work under way\n\
BLOCKED: what stops progress, and why\n\
NEXT: the next actions, numbered\n\
FILES: at most 12 paths, commands or URLs the work depends on, most important first, a few words each\n\
FACTS: anything else the next AI needs and could not find again by itself\n\
Under an empty heading write \"- none\".\n\
Style: caveman telegraph. No articles, no politeness, almost no verbs, fragments, arrows (→). Each fact once.\n\
Keep exact: names, numbers, dates, paths, commands, error text, URLs, and whether work is saved, committed or published.\n\
TOOL lines are the calls the assistant made, with their real parameters. Paths, commands and URLs: only as written in the messages \
or TOOL lines, never guessed or completed; when one is not there, write just the file's name.\n\
Leave out: greetings, chit-chat, the assistant's reasoning, long tool output, what the files themselves say.\n\
English only, whatever language the chat uses. Do not call tools, do not answer the user, do not mention these notes. Output only the notes.";

/// The request for notes on `part`, updating `old` when there are notes.
fn request(old: &str, part: &str) -> String {
    if old.trim().is_empty() {
        format!("MESSAGES:\n{part}\n---\nNow the notes, under the headings, in English, telegraph style.")
    } else {
        format!(
            "CURRENT NOTES:\n{}\n\nNEWER MESSAGES:\n{part}\n---\nNow the notes again, with the newer messages folded in. \
Newer messages win: move finished work from DOING to DONE, drop solved blockers and answered requests, \
keep what is still true. Same headings, in English, telegraph style.",
            old.trim()
        )
    }
}

const NUDGE: &str = "Those notes do not follow the headings. Write them again: each heading \
(GOAL, USER ASKED, RULES, DECIDED, DONE, DOING, BLOCKED, NEXT, FILES, FACTS) alone on its line, \
short \"- \" lines under it. No tools, nothing else.";

/// Whether `notes` follow [`HEADINGS`]: most of them, GOAL and NEXT among them.
pub fn well_formed(notes: &str) -> bool {
    let has = |h: &str| {
        notes.lines().any(|l| {
            let l = l.trim().trim_start_matches('#').trim().trim_matches('*').trim();
            l.strip_prefix(h).is_some_and(|rest| rest.trim_start().starts_with(':') || rest.trim().is_empty())
        })
    };
    has("GOAL") && has("NEXT") && HEADINGS.iter().filter(|h| has(h)).count() >= 7
}

/// Whether a reply is the model summarizing the conversation by itself
/// instead of answering: an `<analysis>` block, or a `<summary>` block laid
/// out as a hand-over ("Primary Request", "Pending Tasks", "Next Step"…).
pub fn is_self_summary(reply: &str) -> bool {
    let t = reply.trim_start();
    if t.starts_with("<analysis>") {
        return true;
    }
    if !reply.contains("<summary>") {
        return false;
    }
    const MARKS: &[&str] = &[
        "Primary Request",
        "Key Technical Concepts",
        "Files and Code Sections",
        "Pending Tasks",
        "Current Work",
        "Next Step",
        "Errors and fixes",
        "All user messages",
        "Problem Solving",
    ];
    MARKS.iter().filter(|m| reply.contains(*m)).count() >= 2
}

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
    if limit == 0 {
        return;
    }
    let (old, upto) = current(pool, conversation_id).await.unwrap_or_default();
    let rows: Vec<(i64, String, String)> = match sqlx::query_as(
        "SELECT rowid, role, content FROM chat_messages
         WHERE conversation_id = ?1 AND rowid > ?2 AND role IN ('user', 'assistant', 'tool')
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
    let messages = rows.iter().filter(|r| r.1 != "tool").count();
    if used < ai_context::summary_threshold(limit) && messages <= FOLD_AT_MESSAGES {
        return;
    }
    let Some((fold_text, new_upto)) = fold(&rows, limit) else { return };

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
        fold_text.len(),
        notes.split_whitespace().count()
    );
}

/// How many of the newest `rows` stay word for word: up to [`KEEP_TOKENS`]
/// (15% of a small window) and [`KEEP_MAX_MESSAGES`], from a user message
/// on, and never fewer than the last exchange. All of them when there is
/// nothing before the last exchange.
pub fn keep_count<T>(rows: &[(T, String, String)], limit: usize) -> usize {
    let budget = KEEP_TOKENS.min(limit * 15 / 100);
    let mut used = 0;
    let mut n = 0;
    for (_, _, content) in rows.iter().rev() {
        let t = ai_context::estimate_tokens(content);
        if n >= 2 && (used + t > budget || n >= KEEP_MAX_MESSAGES) {
            break;
        }
        used += t;
        n += 1;
    }
    let mut n = n.min(rows.len());
    // Start the kept part on a user message.
    while n < rows.len() && n > 0 && rows[rows.len() - n].1 != "user" {
        n += 1;
    }
    // Everything fits: fold all but the last exchange.
    if n >= rows.len() {
        if let Some(i) = rows.iter().rposition(|r| r.1 == "user").filter(|i| *i > 0) {
            n = rows.len() - i;
        }
    }
    n
}

/// The part of `rows` (rowid, role, content; user and assistant messages and
/// tool cards, oldest first) that goes into the notes, as the summarizer
/// reads it, and the last rowid it covers. `None` when there is nothing to
/// fold. The newest messages stay ([`keep_count`], tool cards not counted);
/// a tool card becomes one short line ([`tool_line`]); a reply that
/// summarized the chat by itself is left out.
pub fn fold(rows: &[(i64, String, String)], limit: usize) -> Option<(Vec<(String, String)>, i64)> {
    let talk: Vec<&(i64, String, String)> = rows.iter().filter(|r| r.1 != "tool").collect();
    let kept = keep_count(&talk.iter().map(|r| (r.0, r.1.clone(), r.2.clone())).collect::<Vec<_>>(), limit);
    if kept >= talk.len() {
        return None;
    }
    let first_kept = talk[talk.len() - kept].0;
    let end = rows.iter().position(|r| r.0 == first_kept)?;
    let folded = &rows[..end];
    let upto = folded.iter().map(|r| r.0).max()?;
    let text = folded
        .iter()
        .filter_map(|(_, role, content)| match role.as_str() {
            "tool" => tool_line(content).map(|l| ("tool".to_string(), l)),
            "assistant" if is_self_summary(content) => None,
            _ => Some((role.clone(), content.clone())),
        })
        .collect();
    Some((text, upto))
}

/// A tool card (`{"action", "params", "result", …}`) as one line: the action,
/// its parameters, and "failed" when it did; never its output. The paths,
/// commands and URLs the work used are here, not in the chat's messages.
pub fn tool_line(card: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(card).ok()?;
    let action = v.get("action")?.as_str()?;
    let mut line = action.to_string();
    if let Some(params) = v.get("params").and_then(|p| p.as_object()) {
        for (k, val) in params {
            let val = match val {
                serde_json::Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let val = val.split_whitespace().collect::<Vec<_>>().join(" ");
            line.push_str(&format!(" {k}={val}"));
        }
    }
    if v.get("result").and_then(|r| r.as_str()).is_some_and(|r| r != "ok") {
        line.push_str(" → failed");
    }
    Some(clip(&line, TOOL_LINE, 0))
}

/// The longest a tool line gets.
const TOOL_LINE: usize = 240;

/// Characters a long message keeps when the text is shortened: its head and tail.
const CLIP_HEAD: usize = 1_400;
const CLIP_TAIL: usize = 600;
/// What an assistant answer keeps at the shortest level.
const ANSWER_LINE: usize = 300;

/// The messages as the summarizer reads them, shortened to `level`: 0 as
/// they are, 1 long messages cut to their head and tail, 2 the assistant's
/// answers cut to a line as well and the tool lines left out.
fn render(messages: &[(String, String)], level: u8) -> Vec<String> {
    messages
        .iter()
        .filter(|(role, _)| level < 2 || role != "tool")
        .map(|(role, content)| {
            let content = content.trim();
            let content = match (level, role.as_str()) {
                (0, _) => content.to_string(),
                (2, "assistant") => clip(content, ANSWER_LINE, 0),
                _ => clip(content, CLIP_HEAD, CLIP_TAIL),
            };
            let who = match role.as_str() {
                "user" => "USER: ",
                "tool" => "TOOL: ",
                _ => "AI: ",
            };
            format!("{who}{content}\n")
        })
        .collect()
}

fn clip(text: &str, head: usize, tail: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= head + tail + 40 {
        return text.to_string();
    }
    let h: String = chars[..head].iter().collect();
    let t: String = chars[chars.len() - tail..].iter().collect();
    format!("{h} […{} chars cut…] {t}", chars.len() - head - tail)
}

/// The parts the summarizer reads, in order. The text is shortened only as
/// far as it takes to fit in one part of `budget` tokens; when even the
/// shortest level does not fit, long messages are cut and the rest is split
/// into parts of `budget`.
pub fn parts(messages: &[(String, String)], budget: usize) -> Vec<String> {
    for level in 0..=2 {
        let lines = render(messages, level);
        let text: String = lines.concat();
        if ai_context::estimate_tokens(&text) <= budget {
            return if text.is_empty() { Vec::new() } else { vec![text] };
        }
    }
    let mut parts = Vec::new();
    let mut part = String::new();
    for line in render(messages, 1) {
        if !part.is_empty() && ai_context::estimate_tokens(&part) + ai_context::estimate_tokens(&line) > budget {
            parts.push(std::mem::take(&mut part));
        }
        part.push_str(&line);
    }
    if !part.is_empty() {
        parts.push(part);
    }
    parts
}

/// How much one part may hold for this summarizer: little for a small model
/// on the local Ollama, else what its window leaves after the notes, up to
/// [`PART_TOKENS`].
pub async fn part_budget(ai: &ResolvedAi, ollama_url: &str) -> usize {
    if matches!(ai.client, crate::services::ai::AiClient::Ollama(_)) {
        return SMALL_PART_TOKENS;
    }
    let limit = ai_context::limit_for(&ai.client, ai.model.as_deref(), ollama_url, 0).await;
    ai_context::prompt_budget(limit)
        .saturating_sub(2 * NOTES_MAX_TOKENS + 1_500)
        .clamp(SMALL_PART_TOKENS, PART_TOKENS)
}

/// The notes `old` brought up to date with `messages`, one part at a time,
/// each part updating the notes the part before left.
pub async fn summarize_chat(
    ai: &ResolvedAi,
    ollama_url: &str,
    old: &str,
    messages: &[(String, String)],
) -> Result<String, String> {
    let budget = part_budget(ai, ollama_url).await;
    let parts = parts(messages, budget);
    let last = parts.len().saturating_sub(1);
    let mut notes = old.trim().to_string();
    for (i, part) in parts.into_iter().enumerate() {
        notes = summarize(ai, ollama_url, &notes, &part, i == last).await?;
    }
    Ok(notes)
}

/// The notes `old` updated with one part (`last`: the summarizer may be
/// unloaded after it). Notes that ignore the headings are asked for once more.
pub async fn summarize(
    ai: &ResolvedAi,
    ollama_url: &str,
    old: &str,
    part: &str,
    last: bool,
) -> Result<String, String> {
    let limit = ai_context::limit_for(&ai.client, ai.model.as_deref(), ollama_url, 0).await;
    let room = ai_context::prompt_budget(limit).saturating_sub(2 * NOTES_MAX_TOKENS + 800);
    let mut part = part.to_string();
    if ai_context::estimate_tokens(&part) > room {
        let keep = room * 3;
        let chars: Vec<char> = part.chars().collect();
        part = chars[chars.len().saturating_sub(keep)..].iter().collect();
    }
    let mut messages = vec![("system".to_string(), PROMPT.to_string()), ("user".to_string(), request(old, &part))];
    let mut notes = notes_once(ai, ollama_url, &messages, limit, last).await?;
    if !well_formed(&notes) {
        tracing::info!("chat summary: notes without the headings, asking once more");
        messages.push(("assistant".to_string(), notes.clone()));
        messages.push(("user".to_string(), NUDGE.to_string()));
        let again = notes_once(ai, ollama_url, &messages, limit, last).await?;
        if !again.is_empty() {
            notes = again;
        }
    }
    if notes.is_empty() {
        return Err("the model wrote no notes".into());
    }
    Ok(notes)
}

async fn notes_once(
    ai: &ResolvedAi,
    ollama_url: &str,
    messages: &[(String, String)],
    limit: usize,
    last: bool,
) -> Result<String, String> {
    let notes = match &ai.client {
        crate::services::ai::AiClient::Ollama(c) => {
            let model = ai.model.clone().unwrap_or_else(|| c.default_model().to_string());
            let thinks = ollama_thinks(ollama_url, &model).await;
            let out = NOTES_MAX_TOKENS + if thinks { THINK_TOKENS } else { 0 };
            let needed = ai_context::estimate_messages(messages) + out;
            ollama_notes(ollama_url, &model, messages, needed.min(limit.max(2048)), out, thinks, last).await?
        }
        crate::services::ai::AiClient::OpenAi(_) => ai
            .client
            .chat_quick(messages.to_vec(), ai.model.as_deref(), NOTES_MAX_TOKENS as u32)
            .await
            .map_err(|e| e.to_string())?,
    };
    Ok(strip_thinking(&notes))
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
    messages: &[(String, String)],
    ctx: usize,
    out: usize,
    thinks: bool,
    last: bool,
) -> Result<String, String> {
    let num_ctx = ctx.div_ceil(1024) * 1024;
    let body = serde_json::json!({
        "model": model,
        "messages": messages
            .iter()
            .map(|(role, content)| serde_json::json!({ "role": role, "content": content }))
            .collect::<Vec<_>>(),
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
    use super::*;

    #[test]
    fn notes_follow_the_headings() {
        let good = "GOAL:\n- fix zip\nUSER ASKED:\n- none\nRULES:\n- none\nDECIDED:\n- none\nDONE:\n- a\nDOING:\n- b\nBLOCKED:\n- none\nNEXT:\n1. c\nFILES:\n- none\nFACTS:\n- none";
        assert!(well_formed(good));
        assert!(well_formed(&good.replace("GOAL:", "## GOAL").replace("NEXT:", "**NEXT:**")));
        assert!(!well_formed("- user asks zip → AI lists files → ok"));
        assert!(!well_formed(&good.replace("NEXT:", "LATER:")));
    }

    #[test]
    fn a_reply_that_summarizes_the_chat_is_recognized() {
        assert!(is_self_summary("<analysis>\nLet me reconstruct the conversation chronologically"));
        assert!(is_self_summary(
            "Here it is.\n<summary>\n1. Primary Request and Intent: ...\n7. Pending Tasks: ...\n</summary>"
        ));
        assert!(!is_self_summary("The <summary> tag in your HTML is fine."));
        assert!(!is_self_summary("I found three zip files in Downloads."));
    }

    fn rows(sizes: &[(&str, usize)]) -> Vec<(i64, String, String)> {
        sizes.iter().enumerate().map(|(i, (r, n))| (i as i64, r.to_string(), "x".repeat(*n))).collect()
    }

    #[test]
    fn the_newest_messages_are_kept_by_size() {
        // Forty short messages: twenty kept, from a user message on.
        let short: Vec<(&str, usize)> = (0..40).map(|i| (if i % 2 == 0 { "user" } else { "assistant" }, 30)).collect();
        assert_eq!(keep_count(&rows(&short), 1_000_000), 20);
        // Long answers: only what fits in 15% of a 32K window (~4,900 tokens).
        let long: Vec<(&str, usize)> = (0..10).map(|i| (if i % 2 == 0 { "user" } else { "assistant" }, 6_000)).collect();
        assert_eq!(keep_count(&rows(&long), 32_768), 2);
        // The kept part never opens with an answer.
        let mixed = rows(&[("user", 30), ("assistant", 30), ("user", 30), ("assistant", 30_000), ("assistant", 30)]);
        let n = keep_count(&mixed, 1_000_000);
        assert_eq!(mixed[mixed.len() - n].1, "user");
        // Everything fits: all but the last exchange is folded.
        let few = rows(&[("user", 30), ("assistant", 30), ("user", 30), ("assistant", 30)]);
        assert_eq!(keep_count(&few, 1_000_000), 2);
    }

    #[test]
    fn tool_calls_reach_the_summary_as_short_lines() {
        let card = r#"{"action":"terminal_exec","data":{"output":"secret listing"},"params":{"command":"cd ~/Downloads/archive\nls -la"},"result":"ok"}"#;
        assert_eq!(tool_line(card).unwrap(), "terminal_exec command=cd ~/Downloads/archive ls -la");
        let failed = r#"{"action":"file_read","params":{"path":"a.txt","max":5},"result":"error"}"#;
        assert_eq!(tool_line(failed).unwrap(), "file_read max=5 path=a.txt → failed");
        assert!(tool_line(&format!(r#"{{"action":"x","params":{{"p":"{}"}}}}"#, "y".repeat(1_000))).unwrap().len() < 300);
        assert!(tool_line("not json").is_none());

        let rows: Vec<(i64, String, String)> = vec![
            (1, "user".into(), "find the zip".into()),
            (2, "tool".into(), card.into()),
            (3, "assistant".into(), "<analysis>Let me reconstruct".into()),
            (4, "user".into(), "and now?".into()),
            (5, "tool".into(), card.into()),
            (6, "assistant".into(), "done".into()),
        ];
        let (text, upto) = fold(&rows, 1_000_000).unwrap();
        assert_eq!(upto, 3);
        assert_eq!(text.len(), 2);
        assert_eq!(text[1].0, "tool");
        assert!(!text.iter().any(|(_, c)| c.contains("secret listing")));
        // Tool lines go first when the text must be cut to its shortest.
        let p = parts(&text, 10_000);
        assert!(p[0].contains("TOOL: terminal_exec"));
        assert!(!render(&text, 2).concat().contains("TOOL:"));
    }

    #[test]
    fn the_text_is_shortened_only_as_far_as_it_must() {
        let msgs = vec![
            ("user".to_string(), "u".repeat(5_000)),
            ("assistant".to_string(), "a".repeat(9_000)),
        ];
        // Fits whole.
        let p = parts(&msgs, 10_000);
        assert_eq!(p.len(), 1);
        assert!(!p[0].contains("chars cut"));
        // Long messages cut to head and tail.
        let p = parts(&msgs, 1_500);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("chars cut"));
        // Answers down to a line.
        let p = parts(&msgs, 800);
        assert_eq!(p.len(), 1);
        assert!(p[0].lines().nth(1).unwrap().len() < 400);
        // Nothing fits: parts.
        let many: Vec<(String, String)> = (0..30).map(|_| ("user".to_string(), "w ".repeat(1_500))).collect();
        assert!(parts(&many, 1_800).len() > 1);
    }

    #[test]
    fn reasoning_left_in_the_answer_is_dropped() {
        assert_eq!(strip_thinking("<think>\nplan\n</think>\n- user: asks X"), "- user: asks X");
        assert_eq!(strip_thinking("- a\n<think>more"), "- a");
        assert_eq!(strip_thinking("<think>only reasoning, cut off"), "");
        assert_eq!(strip_thinking("- a <think>x</think> - b"), "- a  - b");
        assert_eq!(strip_thinking("  - plain notes  "), "- plain notes");
    }
}
