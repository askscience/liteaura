//! How many tokens a model reads, and keeping each request inside it.
//!
//! The limit comes from the server when it says (`/v1/models` on Strata,
//! vLLM and OpenRouter, `/props` on llama.cpp, LM Studio's `/api/v0/models`,
//! Ollama's `/api/ps` and `/api/show`), else from a short table of known
//! model families, else a cautious default. A saved setup can fix it by hand
//! (`ai_profiles.context_tokens`), which wins over everything.
//!
//! Every request is fitted before it is sent ([`fit`]): the system prompt
//! and the newest message stay whole, older tool results are shortened to
//! their head and tail, then the oldest messages go. Long chats are folded
//! into a summary between turns (`services::chat_summary`), so what goes is
//! normally already summarized.
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Used when nothing says better: small enough for most local servers.
pub const DEFAULT_LIMIT: usize = 32_768;

/// The share of the window the prompt may fill; the rest is the answer's.
const PROMPT_SHARE: f64 = 0.80;

/// Above this share of the window, a chat is folded into a summary.
pub const SUMMARY_AT: f64 = 0.60;
/// Past this many tokens a chat is summarized whatever the window: models
/// sold with a million-token window recall less well long before its end
/// (DeepSeek V4's 8-needle MRCR holds above 0.82 up to 256K, then falls),
/// and every turn re-sends the whole history.
pub const SUMMARY_CAP: usize = 128_000;

/// The size the chat's gauge measures against: the window, or for a huge
/// window the size whose summary point is [`SUMMARY_CAP`].
pub fn gauge_scale(limit: usize) -> usize {
    limit.min((SUMMARY_CAP as f64 / SUMMARY_AT) as usize)
}

/// The prompt size at which a chat with this window is summarized.
pub fn summary_threshold(limit: usize) -> usize {
    ((limit as f64 * SUMMARY_AT) as usize).min(SUMMARY_CAP)
}

/// A rough token count. Tokenizers differ, so this leans high: about three
/// characters per token for prose, fewer for JSON and code, which is what
/// tool results mostly are.
pub fn estimate_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    let punct = text.chars().filter(|c| "{}[]\":,<>/\\=_".contains(*c)).count();
    (chars + punct) / 3 + 4
}

pub fn estimate_messages(messages: &[(String, String)]) -> usize {
    messages.iter().map(|(_, c)| estimate_tokens(c) + 4).sum()
}

/// What a prompt may use under `limit`.
pub fn prompt_budget(limit: usize) -> usize {
    ((limit as f64) * PROMPT_SHARE) as usize
}

/// Fit `messages` under `limit`: the first (system) and last message stay
/// whole; earlier long messages are shortened to head and tail, newest
/// last; then the oldest go, in pairs so roles keep alternating. Returns the
/// messages and their estimated size.
/// How the summary of a chat's earlier part opens; [`fit`] never drops it.
pub const SUMMARY_NOTE: &str = "Notes on the earlier part of this chat (summarized):";

pub fn fit(mut messages: Vec<(String, String)>, limit: usize) -> (Vec<(String, String)>, usize) {
    let budget = prompt_budget(limit);
    let mut used = estimate_messages(&messages);
    if used <= budget || messages.len() <= 2 {
        return (messages, used);
    }
    // The summary right after the system prompt stands for everything older:
    // it stays, and the messages after it give way first.
    let first = if messages.get(1).is_some_and(|(_, c)| c.contains(SUMMARY_NOTE)) { 2 } else { 1 };
    // Shorten the middle messages, oldest first, to 1,200 characters each.
    let last = messages.len() - 1;
    for i in first..last {
        if used <= budget {
            break;
        }
        let content = &messages[i].1;
        if content.chars().count() > 1_600 {
            let before = estimate_tokens(content);
            let short = head_tail(content, 800, 400);
            used = used - before + estimate_tokens(&short);
            messages[i].1 = short;
        }
    }
    // Then drop the oldest middle messages.
    while used > budget && messages.len() > first + 1 {
        let gone = messages.remove(first);
        used -= estimate_tokens(&gone.1) + 4;
        // Never leave the history opening with an assistant turn.
        if messages.len() > first + 1 && messages[first].0 == "assistant" {
            let gone = messages.remove(first);
            used -= estimate_tokens(&gone.1) + 4;
        }
    }
    (messages, used)
}

fn head_tail(text: &str, head: usize, tail: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= head + tail {
        return text.to_string();
    }
    let h: String = chars[..head].iter().collect();
    let t: String = chars[chars.len() - tail..].iter().collect();
    format!("{h}\n[… {} characters left out to fit the model's context …]\n{t}", chars.len() - head - tail)
}

/// The window of well-known model families, by a lower-case substring of
/// the model's name. Only used when the server does not say.
fn known(model: &str) -> Option<usize> {
    let m = model.to_ascii_lowercase();
    const TABLE: &[(&str, usize)] = &[
        ("gpt-4.1", 1_000_000),
        ("gpt-5", 400_000),
        ("gpt-4o", 128_000),
        ("o3", 200_000),
        ("o4", 200_000),
        ("claude", 200_000),
        ("gemini", 1_000_000),
        ("deepseek", 1_000_000),
        ("mistral-large", 128_000),
        ("llama-3", 128_000),
        ("llama3", 128_000),
        ("kimi", 128_000),
        ("glm", 128_000),
    ];
    TABLE.iter().find(|(k, _)| m.contains(k)).map(|(_, v)| *v)
}

static CACHE: LazyLock<Mutex<HashMap<String, (usize, Instant)>>> = LazyLock::new(Default::default);
const CACHE_TTL: Duration = Duration::from_secs(600);

fn first_number(v: &serde_json::Value, keys: &[&str]) -> Option<usize> {
    keys.iter()
        .find_map(|k| v.get(*k).and_then(|n| n.as_u64()))
        .filter(|n| *n >= 512)
        .map(|n| n as usize)
}

const CONTEXT_KEYS: &[&str] = &[
    "context_length",
    "max_model_len",
    "context_window",
    "max_context_length",
    "loaded_context_length",
    "n_ctx",
];

/// Ask an OpenAI-compatible server how long `model`'s window is.
async fn probe_openai(base_url: &str, api_key: &str, model: &str) -> Option<usize> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(4)).build().ok()?;
    let base = base_url.trim_end_matches('/');
    let get = |url: String| {
        let mut req = client.get(url);
        if !api_key.is_empty() {
            req = req.bearer_auth(api_key);
        }
        req
    };
    // `/v1/models`: Strata, vLLM, OpenRouter (and more) list it per model.
    if let Ok(resp) = get(format!("{base}/models")).send().await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(list) = json.get("data").and_then(|d| d.as_array()) {
                let entry = list
                    .iter()
                    .find(|e| e.get("id").and_then(|i| i.as_str()) == Some(model))
                    .or_else(|| (list.len() == 1).then(|| &list[0]));
                if let Some(n) = entry.and_then(|e| {
                    first_number(e, CONTEXT_KEYS)
                        .or_else(|| e.get("meta").and_then(|m| first_number(m, &["n_ctx_train", "n_ctx"])))
                }) {
                    return Some(n);
                }
            }
        }
    }
    let root = base.strip_suffix("/v1").unwrap_or(base);
    // llama.cpp: the slot size it was started with.
    if let Ok(resp) = get(format!("{root}/props")).send().await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(n) = json
                .get("default_generation_settings")
                .and_then(|g| first_number(g, &["n_ctx"]))
                .or_else(|| first_number(&json, &["n_ctx"]))
            {
                return Some(n);
            }
        }
    }
    // LM Studio: the context it loaded the model with.
    if let Ok(resp) = get(format!("{root}/api/v0/models/{model}")).send().await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(n) = first_number(&json, &["loaded_context_length", "max_context_length"]) {
                return Some(n);
            }
        }
    }
    None
}

/// Ask Ollama: the loaded model's context (`/api/ps`), else what the model
/// was trained for (`/api/show`), capped by Ollama's own default window.
async fn probe_ollama(ollama_url: &str, model: &str) -> Option<usize> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(4)).build().ok()?;
    let base = ollama_url.trim_end_matches('/');
    if let Ok(resp) = client.get(format!("{base}/api/ps")).send().await {
        if let Ok(json) = resp.json::<serde_json::Value>().await {
            if let Some(n) = json
                .get("models")
                .and_then(|m| m.as_array())
                .and_then(|list| list.iter().find(|e| e.get("name").and_then(|n| n.as_str()) == Some(model)))
                .and_then(|e| first_number(e, &["context_length"]))
            {
                return Some(n);
            }
        }
    }
    let resp = client
        .post(format!("{base}/api/show"))
        .json(&serde_json::json!({ "model": model }))
        .send()
        .await
        .ok()?;
    let json: serde_json::Value = resp.json().await.ok()?;
    let trained = json.get("model_info").and_then(|info| {
        info.as_object()?
            .iter()
            .find(|(k, _)| k.ends_with(".context_length"))
            .and_then(|(_, v)| v.as_u64())
    })? as usize;
    // Without `num_ctx` Ollama runs a smaller window than the model's own.
    let default = std::env::var("OLLAMA_CONTEXT_LENGTH")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(8_192);
    Some(trained.min(default))
}

/// The window of `client`'s model: `fixed` (a saved setup's own number)
/// when set, else what the server says, the table, or [`DEFAULT_LIMIT`].
/// A server that is not running is not started for this: the answer falls
/// back and is not cached.
pub async fn limit_for(
    client: &crate::services::ai::AiClient,
    model: Option<&str>,
    ollama_url: &str,
    fixed: usize,
) -> usize {
    if fixed >= 512 {
        return fixed;
    }
    let (key, base, api_key, model) = match client {
        crate::services::ai::AiClient::OpenAi(c) => {
            let model = model.map(str::to_string).unwrap_or_else(|| c.default_model().to_string());
            (format!("{}|{model}", c.base_url()), c.base_url().to_string(), c.api_key().to_string(), model)
        }
        crate::services::ai::AiClient::Ollama(c) => {
            let model = model.map(str::to_string).unwrap_or_else(|| c.default_model().to_string());
            (format!("ollama|{model}"), String::new(), String::new(), model)
        }
    };
    if let Some((n, at)) = CACHE.lock().get(&key).copied() {
        if at.elapsed() < CACHE_TTL {
            return n;
        }
    }
    let probed = if base.is_empty() {
        probe_ollama(ollama_url, &model).await
    } else if crate::services::local_launch::is_down(&base).await {
        None
    } else {
        probe_openai(&base, &api_key, &model).await
    };
    match probed {
        Some(n) => {
            CACHE.lock().insert(key, (n, Instant::now()));
            n
        }
        None => known(&model).unwrap_or(DEFAULT_LIMIT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(role: &str, text: &str) -> (String, String) {
        (role.to_string(), text.to_string())
    }

    #[test]
    fn a_prompt_that_fits_is_left_alone() {
        let msgs = vec![m("system", "s"), m("user", "hi"), m("assistant", "hello"), m("user", "again")];
        let (out, used) = fit(msgs.clone(), 32_768);
        assert_eq!(out, msgs);
        assert_eq!(used, estimate_messages(&msgs));
    }

    #[test]
    fn long_tool_results_are_shortened_before_anything_goes() {
        let big = "x".repeat(30_000);
        let msgs = vec![m("system", "s"), m("user", "q"), m("assistant", "{}"), m("user", &big), m("user", "last")];
        let (out, used) = fit(msgs, 8_192);
        assert_eq!(out.len(), 5);
        assert!(out[3].1.contains("left out"));
        assert!(used <= prompt_budget(8_192));
        assert_eq!(out.last().unwrap().1, "last");
    }

    #[test]
    fn the_oldest_messages_go_and_system_and_last_stay() {
        let mut msgs = vec![m("system", "rules")];
        for i in 0..200 {
            msgs.push(m(if i % 2 == 0 { "user" } else { "assistant" }, &"word ".repeat(200)));
        }
        msgs.push(m("user", "the question"));
        let (out, used) = fit(msgs, 16_384);
        assert_eq!(out[0].1, "rules");
        assert_eq!(out.last().unwrap().1, "the question");
        assert_eq!(out[1].0, "user");
        assert!(used <= prompt_budget(16_384));
    }

    #[test]
    fn a_huge_window_is_summarized_at_the_cap() {
        assert_eq!(summary_threshold(16_384), 9_830);
        assert_eq!(summary_threshold(1_000_000), SUMMARY_CAP);
    }

    #[test]
    fn the_summary_note_stays() {
        let long = "parola ".repeat(3000);
        let msgs = vec![
            ("system".to_string(), "sys".to_string()),
            ("user".to_string(), format!("[Note] {SUMMARY_NOTE}\nold things")),
            ("user".to_string(), long.clone()),
            ("assistant".to_string(), long.clone()),
            ("user".to_string(), "now".to_string()),
        ];
        let (out, _) = fit(msgs, 2048);
        assert!(out[1].1.contains(SUMMARY_NOTE));
        assert_eq!(out.last().unwrap().1, "now");
    }

    #[test]
    fn known_families() {
        assert_eq!(known("deepseek-flash"), Some(1_000_000));
        assert_eq!(known("qwen4-35b-a3b"), None);
    }
}
