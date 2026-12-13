//! The exact conversation the agent last sent for a chat, kept in memory so
//! the next turn can send the same messages again with the new one appended.
//!
//! A server with a prompt cache (Strata, llama.cpp, vLLM, DeepSeek's API) reads
//! only what follows the part it has already seen. The history rebuilt from
//! the database is not that part: the stored user message has no context
//! section and the tool calls and their `[Done]` notes are not stored, so every
//! turn differed from the one before right after the system prompt and was
//! read again from there (on the Radeon 5500M 15 to 35 s a turn).
//!
//! The transcript is only taken back when it is still true: the system prompt
//! is the same (no plugin was switched on or off, no setting changed) and the
//! database's last two rows are the message and reply it ended with. Anything
//! else falls back to the history window. It lives in memory: a restart loses
//! it and the next turn reads the conversation once again.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

/// Chats kept; the least recently used goes first.
const MAX_CHATS: usize = 64;
/// A transcript past this size is not resumed: the history window starts
/// the chat afresh, smaller (tool notes such as search results add up).
const MAX_CHARS: usize = 32_000;

struct Transcript {
    system: String,
    /// Every message after the system prompt, the final reply included.
    messages: Vec<(String, String)>,
    /// The user's message and the reply as the database stores them.
    message: String,
    reply: String,
    used: Instant,
}

static STORE: LazyLock<Mutex<HashMap<String, Transcript>>> = LazyLock::new(Default::default);

/// Keep what this turn sent (`sent`, system prompt first, as it went out) and
/// the model's last answer.
pub fn save(conversation_id: &str, sent: &[(String, String)], answer: &str, message: &str, reply: &str) {
    let Some(((role, system), rest)) = sent.split_first() else { return };
    if role != "system" || answer.trim().is_empty() {
        return;
    }
    let mut messages = rest.to_vec();
    messages.push(("assistant".to_string(), answer.to_string()));
    let size: usize = messages.iter().map(|(_, c)| c.len()).sum();
    let Ok(mut store) = STORE.lock() else { return };
    if size > MAX_CHARS {
        store.remove(conversation_id);
        return;
    }
    if store.len() >= MAX_CHATS && !store.contains_key(conversation_id) {
        if let Some(oldest) = store.iter().min_by_key(|(_, t)| t.used).map(|(k, _)| k.clone()) {
            store.remove(&oldest);
        }
    }
    store.insert(
        conversation_id.to_string(),
        Transcript {
            system: system.clone(),
            messages,
            message: message.trim().to_string(),
            reply: reply.trim().to_string(),
            used: Instant::now(),
        },
    );
}

/// The messages to send before this turn's one, when the kept transcript is
/// still this chat's last exchange under the same system prompt.
pub fn resume(conversation_id: &str, system: &str, history: &[(String, String)]) -> Option<Vec<(String, String)>> {
    let mut store = STORE.lock().ok()?;
    let t = store.get_mut(conversation_id)?;
    let n = history.len();
    let last_two_match = n >= 2
        && history[n - 2].0 == "user"
        && history[n - 2].1.trim() == t.message
        && history[n - 1].0 == "assistant"
        && history[n - 1].1.trim() == t.reply;
    if t.system != system || !last_two_match {
        store.remove(conversation_id);
        return None;
    }
    t.used = Instant::now();
    Some(t.messages.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_turn_is_taken_back_word_for_word() {
        save("c1", &sent(), "Fatto.", "Fai la nota", "Fatto.");
        let back = resume("c1", "S", &history()).unwrap();
        assert_eq!(back.len(), 4);
        assert_eq!(back[0].1, sent()[1].1);
        assert_eq!(back[3], ("assistant".to_string(), "Fatto.".to_string()));
    }

    #[test]
    fn a_changed_system_prompt_or_history_drops_it() {
        save("c2", &sent(), "Fatto.", "Fai la nota", "Fatto.");
        assert!(resume("c2", "S2", &history()).is_none());
        save("c3", &sent(), "Fatto.", "Fai la nota", "Fatto.");
        let other = vec![("user".into(), "Altro".into()), ("assistant".into(), "Ok".into())];
        assert!(resume("c3", "S", &other).is_none());
        // Dropped, not kept for later.
        assert!(resume("c3", "S", &history()).is_none());
    }
}
