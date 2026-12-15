//! Settings › System › "Count this computer": the anonymous weekly count
//! (`services::countme`). Off unless turned on here.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::services::countme;

fn view(state: &countme::State) -> serde_json::Value {
    json!({ "success": true, "data": { "enabled": state.enabled, "last_week": state.last_week } })
}

/// `GET /api/system/countme`: whether the count is on, and the last week counted.
pub async fn get() -> Response {
    Json(view(&countme::state())).into_response()
}

#[derive(Deserialize)]
pub struct Body {
    pub enabled: bool,
}

/// `PUT /api/system/countme` `{ "enabled": bool }`.
pub async fn put(Json(body): Json<Body>) -> Response {
    match countme::set_enabled(body.enabled) {
        Ok(state) => Json(view(&state)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "data": null, "error": format!("could not save the setting: {e}") })),
        )
            .into_response(),
    }
}
