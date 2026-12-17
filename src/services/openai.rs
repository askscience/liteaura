//! OpenAI-compatible chat client.
//!
//! Speaks the standard `/v1/chat/completions` and `/v1/models` protocol, so it
//! works against OpenAI, OpenRouter, Groq, LM Studio, vLLM, Ollama's OpenAI
//! compatibility layer, and any other server exposing that surface.

use serde::{Deserialize, Serialize};

use crate::errors::AppError;

#[derive(Debug, Clone, Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    stream: bool,
    /// `"none"` turns reasoning off on servers that read it (Strata, vLLM,
    /// llama.cpp, OpenAI's reasoning models). Omitted otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    /// The same switch for servers that pass it to a Qwen-style chat template.
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessageResponse,
}

#[derive(Debug, Deserialize)]
struct ChatMessageResponse {
    #[serde(default)]
    content: Option<String>,
    /// The reasoning trace, under the name DeepSeek and vLLM use…
    #[serde(default)]
    reasoning_content: Option<String>,
    /// …or the one llama.cpp, OpenRouter and Strata use.
    #[serde(default)]
    reasoning: Option<String>,
}

/// How one chat call is asked for.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatOptions {
    /// `Some(false)`: no reasoning. `Some(true)` and `None`: the model's own
    /// default (servers that reason do so unless told not to).
    pub think: Option<bool>,
    /// With reasoning on, how much: `"low"`, `"medium"` or `"high"`, sent as
    /// `reasoning_effort`. `None` leaves the model's own default.
    pub effort: Option<&'static str>,
    pub max_tokens: Option<u32>,
}

/// Endpoints that refused the reasoning switch: they get plain requests from
/// then on, for the rest of the process.
static NO_REASONING_FIELDS: std::sync::LazyLock<std::sync::RwLock<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

#[derive(Clone)]
pub struct OpenAiClient {
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

impl OpenAiClient {
    pub fn new(base_url: String, api_key: String, model: String) -> Self {
        Self {
            client: reqwest::Client::builder()
                // Never let a slow/hostile endpoint pin a request forever.
                .connect_timeout(std::time::Duration::from_secs(10))
                // The local model may load first (a minute or two from disk).
                .timeout(std::time::Duration::from_secs(
                    if crate::services::local_launch::local_key(&base_url).is_some() { 900 } else { 120 },
                ))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base_url: normalize_base_url(&base_url),
            api_key,
            model,
        }
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    /// Validate a user-configured endpoint before the server sends it a
    /// request (and the account's API key).
    ///
    /// Loopback and RFC1918 addresses stay allowed on purpose: a local
    /// vLLM/Ollama endpoint is exactly what this setting is for. What is
    /// refused is the cloud-metadata class — link-local `169.254.0.0/16`,
    /// unspecified, multicast, documentation ranges — plus non-http(s)
    /// schemes. Combined with the response body no longer being echoed back,
    /// an `ai.openai_base_url` preference can no longer be used as an
    /// arbitrary internal-read primitive.
    pub fn is_safe_base_url(url: &str) -> bool {
        let Ok(parsed) = reqwest::Url::parse(url.trim()) else {
            return false;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return false;
        }
        let Some(host) = parsed.host_str() else {
            return false;
        };
        let literal = host.trim_start_matches('[').trim_end_matches(']');
        match literal.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(v4)) => {
                let o = v4.octets();
                !(v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || v4.is_documentation()
                    || o[0] == 0
                    || (o[0] == 169 && o[1] == 254))
            }
            Ok(std::net::IpAddr::V6(v6)) => {
                !(v6.is_unspecified()
                    || v6.is_multicast()
                    || (v6.segments()[0] & 0xffc0) == 0xfe80)
            }
            // A hostname: resolved by the client at request time; allowed.
            Err(_) => true,
        }
    }

    fn request(&self, method: &str, path: &str) -> reqwest::RequestBuilder {
        let url = self.endpoint(path);
        let builder = match method {
            "GET" => self.client.get(&url),
            "POST" => self.client.post(&url),
            _ => self.client.get(&url),
        };
        if self.api_key.trim().is_empty() {
            builder
        } else {
            builder.header("Authorization", format!("Bearer {}", self.api_key.trim()))
        }
    }

    pub async fn chat(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
    ) -> Result<String, AppError> {
        Ok(self.chat_opts(messages, model, ChatOptions::default()).await?.content)
    }

    /// Chat with a reasoning switch and a token limit, returning the reasoning
    /// trace too when the server sends one. An endpoint that rejects the
    /// reasoning fields (a 400 or 422, as OpenAI's non-reasoning models do) is
    /// asked again without them, and is not sent them again.
    pub async fn chat_opts(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        opts: ChatOptions,
    ) -> Result<shiny_plugin_sdk::services::ChatOutcome, AppError> {
        self.chat_inner(messages, model, opts, None).await
    }

    /// [`Self::chat_opts`] with the answer streamed: each piece of it goes to
    /// `live` as it arrives (the chat shows what is being written). A server
    /// that answers in one piece anyway is read the same as before.
    pub async fn chat_live(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        opts: ChatOptions,
        live: &crate::services::live_text::LiveText,
    ) -> Result<shiny_plugin_sdk::services::ChatOutcome, AppError> {
        self.chat_inner(messages, model, opts, Some(live)).await
    }

    async fn chat_inner(
        &self,
        messages: Vec<(String, String)>,
        model: Option<&str>,
        opts: ChatOptions,
        live: Option<&crate::services::live_text::LiveText>,
    ) -> Result<shiny_plugin_sdk::services::ChatOutcome, AppError> {
        let msgs: Vec<ChatMessage> = messages
            .into_iter()
            .map(|(role, content)| ChatMessage { role, content })
            .collect();
        let refused = NO_REASONING_FIELDS
            .read()
            .map(|set| set.contains(&self.base_url))
            .unwrap_or(false);
        let effort = match opts.think {
            Some(false) => Some("none"),
            _ => opts.effort,
        };
        // The local model's server starts when it is first needed.
        let _busy = crate::services::local_launch::before_request(&self.base_url, self.resolve_model(model))
            .await
            .map_err(AppError::Internal)?;
        // The reasoning fields go out until the endpoint refuses them once.
        let mut send_reasoning = effort.is_some() && !refused;

        loop {
            let body = ChatRequest {
                model: self.resolve_model(model).to_string(),
                messages: msgs.clone(),
                stream: live.is_some(),
                reasoning_effort: if send_reasoning { effort } else { None },
                chat_template_kwargs: (send_reasoning && effort == Some("none"))
                    .then(|| serde_json::json!({ "enable_thinking": false })),
                max_tokens: opts.max_tokens,
            };

            let resp = self
                .request("POST", "/chat/completions")
                .json(&body)
                .send()
                .await
                .map_err(|e| self.map_request_error("chat", e))?;

            if !resp.status().is_success() {
                let status = resp.status();
                // Log the upstream body server-side; never echo it to the client
                // (it is attacker-influenced if the endpoint is compromised and it
                // would otherwise make the endpoint a read primitive).
                let detail = resp.text().await.unwrap_or_default();
                if send_reasoning && matches!(status.as_u16(), 400 | 422) {
                    tracing::info!(
                        "OpenAI-compatible endpoint refused the reasoning switch ({status}); asking without it"
                    );
                    if let Ok(mut set) = NO_REASONING_FIELDS.write() {
                        set.insert(self.base_url.clone());
                    }
                    send_reasoning = false;
                    continue;
                }
                tracing::warn!("OpenAI-compatible chat failed ({status}): {}", detail.trim());
                return Err(AppError::Internal(format!(
                    "OpenAI-compatible chat failed ({status})"
                )));
            }

            let streamed = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.contains("text/event-stream"));
            if let (Some(live), true) = (live, streamed) {
                return read_event_stream(resp, live).await;
            }

            let data: ChatResponse = resp.json().await.map_err(|e| {
                AppError::Internal(format!(
                    "Failed to parse OpenAI-compatible response: {}",
                    e
                ))
            })?;

            let message = data.choices.into_iter().next().map(|c| c.message);
            let (content, thinking) = match message {
                Some(m) => (
                    m.content.unwrap_or_default(),
                    m.reasoning_content.or(m.reasoning).filter(|t| !t.trim().is_empty()),
                ),
                None => (String::new(), None),
            };
            return Ok(shiny_plugin_sdk::services::ChatOutcome { content, thinking });
        }
    }

    pub async fn generate(
        &self,
        prompt: &str,
        system: Option<&str>,
        model: Option<&str>,
    ) -> Result<String, AppError> {
        let mut messages = Vec::new();
        if let Some(sys) = system {
            messages.push(("system".to_string(), sys.to_string()));
        }
        messages.push(("user".to_string(), prompt.to_string()));
        self.chat(messages, model).await
    }

    fn map_request_error(&self, op: &str, err: reqwest::Error) -> AppError {
        if err.is_connect() {
            AppError::Internal(format!(
                "AI unavailable — cannot reach OpenAI-compatible endpoint at {} for {}.",
                self.base_url, op
            ))
        } else if err.is_timeout() {
            AppError::Internal(format!(
                "AI request timed out during {}. Try again or use a smaller model.",
                op
            ))
        } else {
            AppError::Http(err)
        }
    }

    pub fn default_model(&self) -> &str {
        &self.model
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn api_key(&self) -> &str {
        &self.api_key
    }

    /// The same endpoint and key with another model.
    pub fn with_model(&self, model: &str) -> Self {
        Self { model: model.to_string(), ..self.clone() }
    }

    fn resolve_model<'a>(&'a self, override_model: Option<&'a str>) -> &'a str {
        override_model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or(&self.model)
    }

    pub async fn list_models(&self) -> Result<Vec<String>, AppError> {
        // A server that loads one of several models at a time offers them all.
        let choices = crate::services::local_launch::models(&self.base_url);
        if !choices.is_empty() {
            return Ok(choices);
        }
        // A local model's server starts on the first chat, not for a list.
        if crate::services::local_launch::is_down(&self.base_url).await {
            return Ok(vec![self.model.clone()]);
        }
        let resp = self
            .request("GET", "/models")
            .send()
            .await
            .map_err(|e| self.map_request_error("list models", e))?;

        if !resp.status().is_success() {
            return Err(AppError::Internal(format!(
                "OpenAI-compatible list models failed ({})",
                resp.status()
            )));
        }

        #[derive(Deserialize)]
        struct ModelsResponse {
            data: Vec<ModelData>,
        }

        #[derive(Deserialize)]
        struct ModelData {
            id: String,
        }

        let data: ModelsResponse = resp.json().await.map_err(|e| {
            AppError::Internal(format!(
                "Failed to parse OpenAI-compatible models: {}",
                e
            ))
        })?;

        let mut names: Vec<String> = data.data.into_iter().map(|m| m.id).collect();
        names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
        Ok(names)
    }

    pub async fn is_available(&self) -> bool {
        if crate::services::local_ai::is_local_endpoint(&self.base_url) {
            return crate::services::local_ai::Ctx::from_env().model_ready();
        }
        // A local server that starts on demand is available while stopped.
        if crate::services::local_launch::is_down(&self.base_url).await {
            return true;
        }
        self.request("GET", "/models")
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false)
    }
}

/// Accept both "https://api.openai.com" and "https://api.openai.com/v1".
fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{}/v1", trimmed)
    }
}

#[cfg(test)]
mod reasoning_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A one-route server: records each request body, answers 400 to any body
    /// carrying `reasoning_effort` when `refuse` is set.
    async fn mock(refuse: bool) -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
        let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::default();
        let log = seen.clone();
        let app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                let log = log.clone();
                async move {
                    let has = body.get("reasoning_effort").is_some();
                    log.lock().unwrap().push(body);
                    if refuse && has {
                        return (axum::http::StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({"error": "unknown field"})));
                    }
                    (
                        axum::http::StatusCode::OK,
                        axum::Json(serde_json::json!({"choices": [{"message": {"content": "ok", "reasoning_content": "hmm"}}]})),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}/v1"), seen)
    }

    fn off() -> ChatOptions {
        ChatOptions { think: Some(false), effort: None, max_tokens: Some(16) }
    }

    #[tokio::test]
    async fn reasoning_off_is_asked_for_and_the_trace_is_read() {
        let (url, seen) = mock(false).await;
        let c = OpenAiClient::new(url, String::new(), "m".into());
        let out = c.chat_opts(vec![("user".into(), "hi".into())], None, off()).await.unwrap();
        assert_eq!(out.content, "ok");
        assert_eq!(out.thinking.as_deref(), Some("hmm"));
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["reasoning_effort"], "none");
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(body["max_tokens"], 16);
        // The default asks nothing extra.
        c.chat(vec![("user".into(), "hi".into())], None).await.unwrap();
        let plain = seen.lock().unwrap()[1].clone();
        assert!(plain.get("reasoning_effort").is_none() && plain.get("max_tokens").is_none());
    }

    #[tokio::test]
    async fn a_reasoning_level_is_sent_as_effort() {
        let (url, seen) = mock(false).await;
        let c = OpenAiClient::new(url, String::new(), "m".into());
        let opts = ChatOptions { think: Some(true), effort: Some("low"), max_tokens: None };
        c.chat_opts(vec![("user".into(), "hi".into())], None, opts).await.unwrap();
        let body = seen.lock().unwrap()[0].clone();
        assert_eq!(body["reasoning_effort"], "low");
        assert!(body.get("chat_template_kwargs").is_none());
    }

    #[tokio::test]
    async fn an_endpoint_that_refuses_the_switch_is_asked_again_without_it() {
        let (url, seen) = mock(true).await;
        let c = OpenAiClient::new(url, String::new(), "m".into());
        let out = c.chat_opts(vec![("user".into(), "hi".into())], None, off()).await.unwrap();
        assert_eq!(out.content, "ok");
        c.chat_opts(vec![("user".into(), "hi".into())], None, off()).await.unwrap();
        let bodies = seen.lock().unwrap();
        assert_eq!(bodies.len(), 3, "refused once, then plain requests only");
        assert!(bodies[0].get("reasoning_effort").is_some());
        assert!(bodies[1].get("reasoning_effort").is_none() && bodies[2].get("reasoning_effort").is_none());
    }
}

/// Read an OpenAI-style `text/event-stream` answer: `data: {choices:[{delta}]}`
/// lines up to `data: [DONE]`. The answer's pieces go to `live` as they come.
async fn read_event_stream(
    resp: reqwest::Response,
    live: &crate::services::live_text::LiveText,
) -> Result<shiny_plugin_sdk::services::ChatOutcome, AppError> {
    use futures::StreamExt;
    let mut stream = resp.bytes_stream();
    let mut pending: Vec<u8> = Vec::new();
    let (mut content, mut thinking) = (String::new(), String::new());
    'read: while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| AppError::Internal(format!("OpenAI-compatible stream broke: {e}")))?;
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else { continue };
            let data = data.trim();
            if data == "[DONE]" {
                break 'read;
            }
            let Ok(event) = serde_json::from_str::<serde_json::Value>(data) else { continue };
            let delta = &event["choices"][0]["delta"];
            if let Some(piece) = delta["content"].as_str() {
                content.push_str(piece);
                live.push(piece);
            }
            for key in ["reasoning_content", "reasoning"] {
                if let Some(piece) = delta[key].as_str() {
                    thinking.push_str(piece);
                }
            }
        }
    }
    Ok(shiny_plugin_sdk::services::ChatOutcome {
        content,
        thinking: Some(thinking).filter(|t| !t.trim().is_empty()),
    })
}
