//! Provider-aware AI model listing. Returns the models for whichever provider
//! the current user has selected in Assistant settings (Ollama or an
//! OpenAI-compatible endpoint), so the settings page can populate the right
//! model picker.

use axum::extract::{Extension, State};
use axum::Json;
use serde::Serialize;

use crate::api::AppState;
use crate::errors::AppError;
use crate::models::Traveler;

#[derive(Serialize)]
pub struct AiModelsResponse {
    pub success: bool,
    pub data: AiModelsData,
}

#[derive(Serialize)]
pub struct AiModelsData {
    pub provider: String,
    pub models: Vec<String>,
    pub default: String,
    pub available: bool,
}

#[derive(Serialize)]
pub struct AiThinkingResponse {
    pub success: bool,
    pub data: AiThinkingData,
}

#[derive(Serialize)]
pub struct AiThinkingData {
    pub provider: String,
    /// The model this answer refers to: the user's choice when set, else the
    /// provider default.
    pub model: String,
    /// True when the model can emit a separate reasoning trace (`think`).
    pub supported: bool,
}

pub async fn list_models(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
) -> Result<Json<AiModelsResponse>, AppError> {
    let ai = state.resolve_ai(&traveler.id).await;
    let provider = if ai.client.is_openai() {
        "openai"
    } else {
        "ollama"
    };
    let default = ai.client.default_model().to_string();
    let available = ai.client.is_available().await;
    let models = if available {
        ai.client.list_models().await.unwrap_or_default()
    } else {
        Vec::new()
    };

    Ok(Json(AiModelsResponse {
        success: true,
        data: AiModelsData {
            provider: provider.to_string(),
            models,
            default,
            available,
        },
    }))
}

/// DELETE /api/ai/ollama/models/:name — remove a model from the local
/// Ollama server to free disk space (unloaded first).
pub async fn delete_ollama_model(
    State(state): State<AppState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    let name = name.trim().to_string();
    if name.is_empty() || name.len() > 200 || name.chars().any(|c| c.is_control()) {
        return Err(AppError::BadRequest("invalid model name".into()));
    }
    let base = state.config.ollama_url.trim_end_matches('/').to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let _ = client
        .post(format!("{base}/api/generate"))
        .json(&serde_json::json!({ "model": name, "keep_alive": 0 }))
        .send()
        .await;
    let res = client
        .delete(format!("{base}/api/delete"))
        .json(&serde_json::json!({ "model": name }))
        .send()
        .await
        .map_err(|e| AppError::Internal(format!("Ollama did not answer: {e}")))?;
    match res.status() {
        s if s.is_success() => Ok(Json(serde_json::json!({ "success": true, "data": { "deleted": name } }))),
        reqwest::StatusCode::NOT_FOUND => Err(AppError::NotFound("model not found".into())),
        s => Err(AppError::Internal(format!("Ollama refused the delete ({s})"))),
    }
}

/// Whether the resolved provider + model can emit a reasoning trace. Gates the
/// brain toggle in the chat and the voice-bar menu; the agent re-checks the
/// same capability before every turn, so the UI is never the only guard.
pub async fn thinking(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
) -> Result<Json<AiThinkingResponse>, AppError> {
    let ai = state.resolve_ai(&traveler.id).await;
    let provider = if ai.client.is_openai() {
        "openai"
    } else {
        "ollama"
    };
    let model = ai
        .model
        .clone()
        .unwrap_or_else(|| ai.client.default_model().to_string());
    let supported = ai.client.thinking_support(ai.model.as_deref()).await.supported;

    Ok(Json(AiThinkingResponse {
        success: true,
        data: AiThinkingData {
            provider: provider.to_string(),
            model,
            supported,
        },
    }))
}

#[derive(serde::Deserialize)]
pub struct SaveProfile {
    #[serde(default)]
    pub name: String,
}

/// GET /api/ai/profiles — the user's saved AI setups (no keys) and the name
/// offered for saving the current one.
pub async fn list_profiles(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (profiles, suggested) = crate::services::ai_profiles::list(&state.pool, &traveler.id).await?;
    Ok(Json(serde_json::json!({
        "success": true,
        "data": { "profiles": profiles, "suggested_name": suggested },
    })))
}

/// POST /api/ai/profiles `{name}` — save the current setup under that name.
pub async fn save_profile(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(body): Json<SaveProfile>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = crate::services::ai_profiles::save_current(&state.pool, &traveler.id, &body.name).await?;
    Ok(Json(serde_json::json!({ "success": true, "data": { "id": id } })))
}

/// POST /api/ai/profiles/:id/apply — make a saved setup the current one.
pub async fn apply_profile(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    crate::services::ai_profiles::apply(&state.pool, &traveler.id, &id).await?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// DELETE /api/ai/profiles/:id — forget a saved setup.
pub async fn delete_profile(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    crate::services::ai_profiles::delete(&state.pool, &traveler.id, &id).await?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct ProfileExtras {
    pub context_tokens: Option<i64>,
    pub start_command: Option<String>,
    pub stop_command: Option<String>,
}

/// PUT /api/ai/profiles/:id `{context_tokens?, start_command?, stop_command?}`
/// — the window fixed by hand (0 = ask the server) and, for a server on this
/// machine, the commands that start and stop it.
pub async fn update_profile(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<ProfileExtras>,
) -> Result<Json<serde_json::Value>, AppError> {
    crate::services::ai_profiles::update_extras(
        &state.pool,
        &traveler.id,
        &id,
        body.context_tokens,
        body.start_command.as_deref(),
        body.stop_command.as_deref(),
    )
    .await?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// GET /api/ai/choices — every saved setup with the models its server
/// offers, for the chat's model selector. A local server that is stopped is
/// not started for this: it lists the model it was saved with.
pub async fn choices(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    let (profiles, _) = crate::services::ai_profiles::list(&state.pool, &traveler.id).await?;
    let lists = futures::future::join_all(profiles.iter().map(|p| {
        let state = state.clone();
        let user = traveler.id.clone();
        let id = p.id.clone();
        let saved = p.model.clone();
        async move {
            let Some(ai) = crate::services::ai::resolve_choice(&state.pool, &state.ollama, &user, &id, "").await else {
                return (Vec::new(), false);
            };
            let fetched = tokio::time::timeout(std::time::Duration::from_secs(5), ai.client.list_models()).await;
            let mut models = match fetched {
                Ok(Ok(m)) => m,
                _ => Vec::new(),
            };
            let reachable = !models.is_empty();
            if !saved.is_empty() && !models.contains(&saved) {
                models.insert(0, saved);
            }
            (models, reachable)
        }
    }))
    .await;
    let out: Vec<serde_json::Value> = profiles
        .iter()
        .zip(lists)
        .map(|(p, (models, reachable))| {
            serde_json::json!({
                "id": p.id, "name": p.name, "provider": p.provider, "host": p.host,
                "model": p.model, "active": p.active, "local": p.local,
                "models": models, "reachable": reachable,
            })
        })
        .collect();
    Ok(Json(serde_json::json!({ "success": true, "data": { "profiles": out } })))
}

#[derive(serde::Deserialize)]
pub struct ContextQuery {
    pub conversation_id: String,
}

/// GET /api/ai/context?conversation_id= — the chat's model choice and what
/// its last request used of the model's window.
pub async fn context(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    axum::extract::Query(q): axum::extract::Query<ContextQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let row: Option<(String, String, i64, i64, String)> = sqlx::query_as(
        "SELECT ai_profile_id, ai_model, context_tokens, context_limit, summary
         FROM chat_conversations WHERE id = ? AND traveler_id = ?",
    )
    .bind(&q.conversation_id)
    .bind(&traveler.id)
    .fetch_optional(&state.pool)
    .await?;
    let Some((profile, model, used, limit, summary)) = row else {
        return Err(AppError::NotFound("conversation not found".into()));
    };
    let gauge = crate::api::agent::ContextUse::new(used.max(0) as usize, limit.max(0) as usize);
    Ok(Json(serde_json::json!({ "success": true, "data": {
        "ai_profile": profile, "ai_model": model,
        "context": gauge, "summarized": !summary.is_empty(),
    } })))
}

/* ── the local model (Strata on an RDNA1 Radeon) ────────────────── */

use crate::services::local_ai;

/// GET /api/ai/local — hardware, package, model, download and server state.
pub async fn local_status() -> Result<Json<serde_json::Value>, AppError> {
    let ctx = local_ai::Ctx::from_env();
    let st = local_ai::status(&ctx).await;
    Ok(Json(serde_json::json!({ "success": true, "data": st })))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct LocalInstall {
    /// The administrator password, needed only when the engine package is
    /// missing. Piped to `sudo -S`, never stored.
    pub password: Option<String>,
}

/// POST /api/ai/local/install — install the engine package if needed, then
/// download and convert the model. When it is ready, a "Qwen4 · local"
/// setup is saved for this user and made current.
pub async fn local_install(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(body): Json<LocalInstall>,
) -> Result<Json<serde_json::Value>, AppError> {
    let pool = state.pool.clone();
    let user = traveler.id.clone();
    let started = local_ai::start_install(body.password.filter(|p| !p.is_empty()), move || async move {
        if let Err(e) = crate::services::ai_profiles::save_endpoint_and_apply(
            &pool,
            &user,
            local_ai::PROFILE_NAME,
            &local_ai::base_url(),
            local_ai::MODEL_NAME,
        )
        .await
        {
            tracing::warn!("local model: could not save its AI setup: {e}");
        }
    });
    if !started {
        return Err(AppError::BadRequest("an installation is already running".into()));
    }
    Ok(Json(serde_json::json!({ "success": true, "data": local_ai::job() })))
}

/// POST /api/ai/local/cancel — stop the download or conversion (a download
/// resumes where it stopped next time).
pub async fn local_cancel() -> Result<Json<serde_json::Value>, AppError> {
    local_ai::cancel();
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// POST /api/ai/local/start — start the server now (the model loads with
/// the first request).
pub async fn local_start() -> Result<Json<serde_json::Value>, AppError> {
    local_ai::start(&local_ai::Ctx::from_env()).await.map_err(AppError::BadRequest)?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// POST /api/ai/local/stop — stop the server and free its memory.
pub async fn local_stop() -> Result<Json<serde_json::Value>, AppError> {
    local_ai::stop().await;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// PUT /api/ai/local/settings `{idle_minutes}`.
pub async fn local_settings(
    Json(body): Json<local_ai::Settings>,
) -> Result<Json<serde_json::Value>, AppError> {
    local_ai::set_settings(&local_ai::Ctx::from_env(), body).await.map_err(AppError::BadRequest)?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}

/// DELETE /api/ai/local — delete the model's files (the engine stays).
pub async fn local_remove() -> Result<Json<serde_json::Value>, AppError> {
    local_ai::remove(&local_ai::Ctx::from_env()).await.map_err(AppError::BadRequest)?;
    Ok(Json(serde_json::json!({ "success": true, "data": null })))
}
