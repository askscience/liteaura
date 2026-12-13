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
