//! Provider-agnostic AI client.
//!
//! The assistant can be backed either by a local Ollama server (the default)
//! or by a per-user OpenAI-compatible endpoint configured in Assistant
//! settings. Every chat/generate call site goes through `AiClient` so the
//! choice of provider is transparent to the rest of the core.

use std::collections::HashMap;

use shiny_plugin_sdk::services::{ChatOutcome, ThinkingSupport};
use sqlx::SqlitePool;

use crate::errors::AppError;
use crate::services::ollama::OllamaClient;
use crate::services::openai::OpenAiClient;

/// Provider preference keys (stored in `user_preferences`).
pub const PREF_PROVIDER: &str = "ai.provider";
pub const PREF_OPENAI_BASE_URL: &str = "ai.openai_base_url";
pub const PREF_OPENAI_API_KEY: &str = "ai.openai_api_key";
pub const PREF_OPENAI_MODEL: &str = "ai.openai_model";
pub const PREF_OLLAMA_MODEL: &str = "ai.ollama_model";

#[derive(Clone)]
pub enum AiClient {
    Ollama(OllamaClient),
    OpenAi(OpenAiClient),
}

impl AiClient {
    pub async fn chat(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
    ) -> Result<String, AppError> {
        match self {
            AiClient::Ollama(c) => c.chat(messages, model).await,
            AiClient::OpenAi(c) => c.chat(messages, model).await,
        }
    }

    /// Chat, returning the answer plus the model's reasoning trace. Only
    /// Ollama thinking models produce a trace, and only when `think` is on.
    pub async fn chat_ex(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        think: Option<bool>,
        effort: Option<&'static str>,
    ) -> Result<ChatOutcome, AppError> {
        match self {
            AiClient::Ollama(c) => {
                // Enforced here, not only in the UI: a model without thinking
                // metadata may reject `think: true` outright, so an explicit
                // request for it is downgraded to the model default instead of
                // failing the turn.
                let think = match think {
                    Some(true) if !c.thinking_support(model).await.supported => {
                        tracing::warn!(
                            "thinking was requested but the selected model does not support it; \
                             continuing without"
                        );
                        None
                    }
                    other => other,
                };
                c.chat_ex(messages, model, think).await
            }
            AiClient::OpenAi(c) => {
                c.chat_opts(messages, model, crate::services::openai::ChatOptions { think, effort, max_tokens: None })
                    .await
            }
        }
    }

    /// [`Self::chat_ex`], with the answer streamed into `live` where the
    /// provider can stream it (OpenAI-compatible servers). Ollama answers in
    /// one piece, as before.
    pub async fn chat_live(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        think: Option<bool>,
        effort: Option<&'static str>,
        live: &crate::services::live_text::LiveText,
    ) -> Result<ChatOutcome, AppError> {
        match self {
            AiClient::OpenAi(c) => {
                c.chat_live(messages, model, crate::services::openai::ChatOptions { think, effort, max_tokens: None }, live)
                    .await
            }
            AiClient::Ollama(_) => self.chat_ex(messages, model, think, effort).await,
        }
    }

    /// A short side call (a title, a label): no reasoning, at most
    /// `max_tokens` tokens where the provider takes a limit. Reasoning there
    /// cost a 3-word title 10 to 25 s on a local model, holding the GPU while
    /// the user typed the next message.
    pub async fn chat_quick(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        max_tokens: u32,
    ) -> Result<String, AppError> {
        match self {
            AiClient::Ollama(c) => {
                let think = if c.thinking_support(model).await.supported { Some(false) } else { None };
                Ok(c.chat_ex(messages, model, think).await?.content)
            }
            AiClient::OpenAi(c) => Ok(c
                .chat_opts(
                    messages,
                    model,
                    crate::services::openai::ChatOptions { think: Some(false), effort: None, max_tokens: Some(max_tokens) },
                )
                .await?
                .content),
        }
    }

    /// Whether the resolved provider/model can emit a reasoning trace.
    pub async fn thinking_support(&self, model: Option<&str>) -> ThinkingSupport {
        match self {
            AiClient::Ollama(c) => c.thinking_support(model).await,
            // Any OpenAI-compatible model can be asked not to reason; one
            // that never reasons simply ignores the switch (or refuses it
            // once, and then gets plain requests).
            AiClient::OpenAi(_) => ThinkingSupport { supported: true },
        }
    }

    pub async fn generate(
        &self,
        prompt: &str,
        system: Option<&str>,
        model: Option<&str>,
    ) -> Result<String, AppError> {
        match self {
            AiClient::Ollama(c) => c.generate(prompt, system, model).await,
            AiClient::OpenAi(c) => c.generate(prompt, system, model).await,
        }
    }

    pub fn default_model(&self) -> &str {
        match self {
            AiClient::Ollama(c) => c.default_model(),
            AiClient::OpenAi(c) => c.default_model(),
        }
    }

    pub async fn list_models(&self) -> Result<Vec<String>, AppError> {
        match self {
            AiClient::Ollama(c) => c.list_models().await,
            AiClient::OpenAi(c) => c.list_models().await,
        }
    }

    pub async fn is_available(&self) -> bool {
        match self {
            AiClient::Ollama(c) => c.is_available().await,
            AiClient::OpenAi(c) => c.is_available().await,
        }
    }

    pub fn is_openai(&self) -> bool {
        matches!(self, AiClient::OpenAi(_))
    }
}

/// A resolved AI target for one request: the client plus the per-user model
/// override. The override is only meaningful for Ollama (whose default model is
/// server-wide); the OpenAI client bakes its configured model in directly.
#[derive(Clone)]
pub struct ResolvedAi {
    pub client: AiClient,
    pub model: Option<String>,
}

/// Read the current user's assistant provider preferences and build the right
/// client. Defaults to the shared Ollama client when no OpenAI endpoint is
/// configured (or its base URL/model are blank).
pub async fn resolve_for_user(
    pool: &SqlitePool,
    ollama: &OllamaClient,
    traveler_id: &str,
) -> ResolvedAi {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM user_preferences WHERE user_id = ?1 AND key IN (?, ?, ?, ?, ?)",
    )
    .bind(traveler_id)
    .bind(PREF_PROVIDER)
    .bind(PREF_OPENAI_BASE_URL)
    .bind(PREF_OPENAI_API_KEY)
    .bind(PREF_OPENAI_MODEL)
    .bind(PREF_OLLAMA_MODEL)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let prefs: HashMap<&str, String> = rows
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();

    if prefs.get(PREF_PROVIDER).map(|s| s.as_str()) == Some("openai") {
        let base = prefs
            .get(PREF_OPENAI_BASE_URL)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        let model = prefs
            .get(PREF_OPENAI_MODEL)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty());
        if let (Some(base), Some(model)) = (base, model) {
            if !OpenAiClient::is_safe_base_url(base) {
                tracing::warn!(
                    "refusing unsafe ai.openai_base_url for user; using Ollama instead"
                );
            } else {
                let key = prefs
                    .get(PREF_OPENAI_API_KEY)
                    .cloned()
                    .unwrap_or_default();
                return ResolvedAi {
                    client: AiClient::OpenAi(OpenAiClient::new(
                        base.to_string(),
                        key,
                        model.to_string(),
                    )),
                    model: None,
                };
            }
        }
    }

    let model = prefs
        .get(PREF_OLLAMA_MODEL)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    ResolvedAi {
        client: AiClient::Ollama(ollama.clone()),
        model,
    }
}

/// The client for a saved setup and one of its models, as the chat's own
/// selector picks them; `None` when the setup is gone or unusable (the
/// caller then falls back to the Settings choice).
pub async fn resolve_choice(
    pool: &SqlitePool,
    ollama: &OllamaClient,
    traveler_id: &str,
    profile_id: &str,
    model: &str,
) -> Option<ResolvedAi> {
    let stored = crate::services::ai_profiles::load(pool, traveler_id, profile_id).await.ok()??;
    let model = match model.trim() {
        "" => stored.model.trim().to_string(),
        m => m.to_string(),
    };
    if stored.provider == "openai" {
        let base = stored.base_url.trim();
        if base.is_empty() || model.is_empty() || !OpenAiClient::is_safe_base_url(base) {
            return None;
        }
        return Some(ResolvedAi {
            client: AiClient::OpenAi(OpenAiClient::new(base.to_string(), stored.api_key, model)),
            model: None,
        });
    }
    Some(ResolvedAi {
        client: AiClient::Ollama(ollama.clone()),
        model: (!model.is_empty()).then_some(model),
    })
}

/// The reasoning a request asks for: a level from the settings, or the
/// on/off flag older clients send.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(untagged)]
pub enum ThinkChoice {
    Flag(bool),
    Level(String),
}

impl ThinkChoice {
    /// On, off, or `None` for the model's own default.
    pub fn think(&self) -> Option<bool> {
        match self {
            ThinkChoice::Flag(on) => Some(*on),
            ThinkChoice::Level(l) => match l.trim().to_ascii_lowercase().as_str() {
                "off" | "none" | "false" => Some(false),
                "low" | "medium" | "high" | "true" => Some(true),
                _ => None,
            },
        }
    }

    /// The level to ask for, when one was chosen.
    pub fn effort(&self) -> Option<&'static str> {
        match self {
            ThinkChoice::Level(l) => match l.trim().to_ascii_lowercase().as_str() {
                "low" => Some("low"),
                "medium" => Some("medium"),
                "high" => Some("high"),
                _ => None,
            },
            ThinkChoice::Flag(_) => None,
        }
    }
}

#[cfg(test)]
mod think_choice_tests {
    use super::ThinkChoice;

    fn parse(json: &str) -> ThinkChoice {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn levels_and_flags_are_read() {
        assert_eq!((parse("false").think(), parse("false").effort()), (Some(false), None));
        assert_eq!((parse("true").think(), parse("true").effort()), (Some(true), None));
        assert_eq!((parse("\"off\"").think(), parse("\"off\"").effort()), (Some(false), None));
        assert_eq!((parse("\"low\"").think(), parse("\"low\"").effort()), (Some(true), Some("low")));
        assert_eq!((parse("\"High\"").think(), parse("\"High\"").effort()), (Some(true), Some("high")));
        assert_eq!((parse("\"x\"").think(), parse("\"x\"").effort()), (None, None));
    }
}
