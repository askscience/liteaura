//! `GET /api/settings/search?q=`: the settings whose name holds what was
//! typed, for the launcher's search (see `services::settings_search`).

use axum::extract::{Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::AppState;
use crate::models::Traveler;
use crate::services::settings_search::{self, CHILD_HIDDEN};

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
}

pub async fn search(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Query(query): Query<SearchQuery>,
) -> Json<Value> {
    let text: String = query.q.chars().take(100).collect();
    let locale = crate::i18n::current_locale();
    // A child's account does not get the system sections.
    let child = crate::services::family::global().rules().is_some();
    let hidden = |section: &str| child && CHILD_HIDDEN.contains(&section);
    let mut hits = settings_search::search(&locale, &text, &hidden);
    // Users is for administrators: asked only when it would show.
    if hits.iter().any(|h| h.section == "users") && !crate::api::users::is_account_admin(&state, &traveler).await {
        hits = settings_search::search(&locale, &text, &|s| s == "users" || hidden(s));
    }
    Json(json!({ "success": true, "data": { "hits": hits } }))
}
