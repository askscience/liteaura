//! The exact conversation the agent last sent for a chat, kept in the
//! database so the next turn can send the same messages again with the new
//! one appended, also after a restart.
//!
//! A server with a prompt cache (Strata, llama.cpp, vLLM, DeepSeek's API) reads
//! only what follows the part it has already seen. The history rebuilt from
//! `chat_messages` is not that part: the stored user message has no context
//! section and the tool calls and their `[Done]` notes are not stored, so every
//! turn differed from the one before right after the system prompt and was
//! read again from there (on the Radeon 5500M 15 to 35 s a turn).
//!
//! The transcript is only taken back when it is still true: the system prompt
//! is the same (no plugin was switched on or off, no setting changed) and the
//! chat's last two rows are the message and reply it ended with. Anything else
//! drops the row and falls back to the history window.

use sha2::Digest;
use sqlx::SqlitePool;

/// A transcript past this size is not kept: the history window starts the
/// chat afresh, smaller (tool notes such as search results add up).
const MAX_CHARS: usize = 32_000;

fn system_hash(system: &str) -> String {
    hex::encode(sha2::Sha256::digest(system.as_bytes()))
}

/// Keep what this turn sent (`sent`, system prompt first, as it went out) and
/// the model's last answer. Failures are logged: the next turn then simply
/// reads the conversation again.
pub async fn save(
    pool: &SqlitePool,
    conversation_id: &str,
    traveler_id: &str,
    sent: &[(String, String)],
    answer: &str,
    message: &str,
    reply: &str,
) {
    let Some(((role, system), rest)) = sent.split_first() else { return };
    if role != "system" || answer.trim().is_empty() {
        return;
    }
    let mut messages = rest.to_vec();
    messages.push(("assistant".to_string(), answer.to_string()));
    let size: usize = messages.iter().map(|(_, c)| c.len()).sum();
    let result = if size > MAX_CHARS {
        forget(pool, conversation_id, traveler_id).await
    } else {
        let json = serde_json::to_string(&messages).unwrap_or_default();
        sqlx::query(
            "INSERT INTO agent_transcripts (conversation_id, traveler_id, system_hash, messages, message, reply, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'))
             ON CONFLICT(conversation_id) DO UPDATE SET
               traveler_id = excluded.traveler_id, system_hash = excluded.system_hash,
               messages = excluded.messages, message = excluded.message,
               reply = excluded.reply, updated_at = excluded.updated_at",
        )
        .bind(conversation_id)
        .bind(traveler_id)
        .bind(system_hash(system))
        .bind(json)
        .bind(message.trim())
        .bind(reply.trim())
        .execute(pool)
        .await
        .map(|_| ())
    };
    if let Err(e) = result {
        tracing::warn!("agent transcript not saved: {e}");
    }
}

/// The messages to send before this turn's one, when the kept transcript is
/// still this chat's last exchange under the same system prompt.
pub async fn resume(
    pool: &SqlitePool,
    conversation_id: &str,
    traveler_id: &str,
    system: &str,
    history: &[(String, String)],
) -> Option<Vec<(String, String)>> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT system_hash, messages, message, reply FROM agent_transcripts
         WHERE conversation_id = ?1 AND traveler_id = ?2",
    )
    .bind(conversation_id)
    .bind(traveler_id)
    .fetch_optional(pool)
    .await
    .ok()?;
    let (hash, messages, message, reply) = row?;
    let n = history.len();
    let last_two_match = n >= 2
        && history[n - 2].0 == "user"
        && history[n - 2].1.trim() == message
        && history[n - 1].0 == "assistant"
        && history[n - 1].1.trim() == reply;
    let messages: Option<Vec<(String, String)>> = serde_json::from_str(&messages).ok();
    match messages {
        Some(m) if hash == system_hash(system) && last_two_match => Some(m),
        _ => {
            let _ = forget(pool, conversation_id, traveler_id).await;
            None
        }
    }
}

/// Drop a chat's transcript (the chat was deleted, or it went stale).
pub async fn forget(pool: &SqlitePool, conversation_id: &str, traveler_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM agent_transcripts WHERE conversation_id = ?1 AND traveler_id = ?2")
        .bind(conversation_id)
        .bind(traveler_id)
        .execute(pool)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One connection: an in-memory database lives and dies with it.
    async fn pool() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        crate::db::run_migrations(&mut conn).await.unwrap();
        drop(conn);
        pool
    }

    fn sent() -> Vec<(String, String)> {
        vec![
            ("system".into(), "S".into()),
            ("user".into(), "## Context\nnow\n\n## The user's message\nFai la nota".into()),
            ("assistant".into(), "{\"action\":\"notes_create\"}".into()),
            ("user".into(), "[Done] notes_create".into()),
        ]
    }

    fn history() -> Vec<(String, String)> {
        vec![("user".into(), "Fai la nota".into()), ("assistant".into(), "Fatto.".into())]
    }

    #[tokio::test]
    async fn a_turn_is_taken_back_word_for_word() {
        let p = pool().await;
        save(&p, "c1", "t1", &sent(), "Fatto.", "Fai la nota", "Fatto.").await;
        let back = resume(&p, "c1", "t1", "S", &history()).await.unwrap();
        assert_eq!(back.len(), 4);
        assert_eq!(back[0].1, sent()[1].1);
        assert_eq!(back[3], ("assistant".to_string(), "Fatto.".to_string()));
        // Another user never gets it.
        assert!(resume(&p, "c1", "t2", "S", &history()).await.is_none());
    }

    #[tokio::test]
    async fn a_changed_system_prompt_or_history_drops_it() {
        let p = pool().await;
        save(&p, "c2", "t1", &sent(), "Fatto.", "Fai la nota", "Fatto.").await;
        assert!(resume(&p, "c2", "t1", "S2", &history()).await.is_none());
        save(&p, "c3", "t1", &sent(), "Fatto.", "Fai la nota", "Fatto.").await;
        let other = vec![("user".into(), "Altro".into()), ("assistant".into(), "Ok".into())];
        assert!(resume(&p, "c3", "t1", "S", &other).await.is_none());
        // Dropped, not kept for later.
        assert!(resume(&p, "c3", "t1", "S", &history()).await.is_none());
    }

    #[tokio::test]
    async fn a_large_transcript_is_not_kept() {
        let p = pool().await;
        save(&p, "c4", "t1", &sent(), "Fatto.", "Fai la nota", "Fatto.").await;
        let mut big = sent();
        big.push(("user".into(), "x".repeat(MAX_CHARS)));
        save(&p, "c4", "t1", &big, "Fatto.", "Fai la nota", "Fatto.").await;
        assert!(resume(&p, "c4", "t1", "S", &history()).await.is_none());
    }
}
