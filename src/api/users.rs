//! Settings > Users: people's accounts on this computer.
//!
//! The work is done by the root helper `shiny-users-helper`
//! (`services::users_helper`); these routes only check that the signed-in
//! person is the account this server runs as (the helper knows the caller
//! by this process's uid, so anyone else must not borrow it) and translate
//! the helper's answers into HTTP. Administrators are the `sudo` group and
//! every change carries the person's own password (`auth`), which the helper
//! checks. Never 401 for a wrong password: that would sign the person out.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::AppState;
use crate::models::Traveler;
use crate::services::users_helper::{self, Answer};

fn reply(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    reply(status, json!({ "success": false, "data": null, "error": message, "code": code }))
}

fn answer(a: Answer) -> Response {
    if a.ok {
        return reply(StatusCode::OK, json!({ "success": true, "data": a.data }));
    }
    let status = match a.code.as_str() {
        "forbidden" | "denied" | "self" => StatusCode::FORBIDDEN,
        "last_admin" | "exists" => StatusCode::CONFLICT,
        "not_found" => StatusCode::NOT_FOUND,
        "rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        "not_child" => StatusCode::NOT_FOUND,
        "unavailable" | "busy" => StatusCode::SERVICE_UNAVAILABLE,
        "failed" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    };
    refuse(status, &a.code, &a.message)
}

/// The account this server runs as, when the signed-in person is that
/// account; `Err` with the response to send otherwise.
async fn session_account(state: &AppState, traveler: &Traveler) -> Result<(String, bool), Box<Response>> {
    if !state.config.linux_users {
        return Err(Box::new(refuse(StatusCode::NOT_FOUND, "unavailable", "accounts are not Linux accounts here")));
    }
    let me = users_helper::call(&state.config.users_sock, &json!({ "op": "whoami" })).await;
    if !me.ok {
        return Err(Box::new(answer(me)));
    }
    let name = me.data.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let admin = me.data.get("admin").and_then(Value::as_bool).unwrap_or(false);
    let signed_in = state.os_identity_for(traveler).map(|u| u.name);
    if signed_in.as_deref() != Some(name.as_str()) {
        return Err(Box::new(refuse(StatusCode::FORBIDDEN, "forbidden", "only from your own session")));
    }
    Ok((name, admin))
}

/// May this person manage accounts (what `GET /api/users/me` says as `admin`)?
pub async fn is_account_admin(state: &AppState, traveler: &Traveler) -> bool {
    session_account(state, traveler).await.map(|(_, admin)| admin).unwrap_or(false)
}

/// `GET /api/users/me`: may this person manage accounts? Never fails, so
/// Settings can decide whether to show the Users section.
pub async fn me(State(state): State<AppState>, Extension(traveler): Extension<Traveler>) -> Response {
    match session_account(&state, &traveler).await {
        Ok((name, admin)) => reply(StatusCode::OK, json!({
            "success": true,
            "data": { "available": true, "name": name, "admin": admin },
        })),
        Err(_) => reply(StatusCode::OK, json!({
            "success": true,
            "data": { "available": false, "admin": false },
        })),
    }
}

/// `GET /api/users`: every person's account (administrators only).
pub async fn list(State(state): State<AppState>, Extension(traveler): Extension<Traveler>) -> Response {
    let (me, admin) = match session_account(&state, &traveler).await {
        Ok(v) => v,
        Err(r) => return *r,
    };
    if !admin {
        return refuse(StatusCode::FORBIDDEN, "forbidden", "only administrators can see the accounts");
    }
    let a = users_helper::call(&state.config.users_sock, &json!({ "op": "list" })).await;
    if !a.ok {
        return answer(a);
    }
    let users = a.data.get("users").cloned().unwrap_or_else(|| json!([]));
    reply(StatusCode::OK, json!({ "success": true, "data": { "me": me, "users": users } }))
}

#[derive(Deserialize)]
pub struct UnlockBody {
    #[serde(default)]
    pub auth: String,
}

/// `POST /api/users/unlock`: check an administrator's password when they
/// open the padlock. Nothing is kept here; every change sends it again.
pub async fn unlock(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(body): Json<UnlockBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "check", "auth": body.auth })).await)
}

#[derive(Deserialize)]
pub struct CreateBody {
    pub username: String,
    #[serde(default)]
    pub full_name: String,
    pub password: String,
    #[serde(default)]
    pub admin: bool,
    /// `standard`, `admin` or `child`.
    #[serde(default)]
    pub kind: Option<String>,
    /// A child: month and year of birth (`YYYY-MM`) and country (ISO code).
    #[serde(default)]
    pub born: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub auth: String,
}

/// `POST /api/users`: a new account. It appears on the login screen at once
/// (the greeter lists the system's accounts).
pub async fn create(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(body): Json<CreateBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "create",
        "user": body.username.trim(),
        "full_name": body.full_name.trim(),
        "password": body.password,
        "admin": body.admin,
        "kind": body.kind,
        "born": body.born,
        "country": body.country,
        "auth": body.auth,
    })).await)
}

/// `me` stands for the signed-in person's own account.
fn target(name: &str, me: &str) -> String {
    if name == "me" { me.to_string() } else { name.to_string() }
}

#[derive(Deserialize)]
pub struct PasswordBody {
    pub password: String,
    /// The caller's current password.
    #[serde(default)]
    pub auth: String,
}

/// `PUT /api/users/:name/password`: anyone for themselves (`me`), an
/// administrator for anyone.
pub async fn set_password(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<PasswordBody>,
) -> Response {
    let (me, _) = match session_account(&state, &traveler).await {
        Ok(v) => v,
        Err(r) => return *r,
    };
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "set-password",
        "user": target(&name, &me),
        "password": body.password,
        "auth": body.auth,
    })).await)
}

#[derive(Deserialize)]
pub struct AdminBody {
    pub admin: bool,
    #[serde(default)]
    pub auth: String,
}

/// `PUT /api/users/:name/admin`.
pub async fn set_admin(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<AdminBody>,
) -> Response {
    let (me, _) = match session_account(&state, &traveler).await {
        Ok(v) => v,
        Err(r) => return *r,
    };
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "set-admin",
        "user": target(&name, &me),
        "admin": body.admin,
        "auth": body.auth,
    })).await)
}

#[derive(Deserialize)]
pub struct NameBody {
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub auth: String,
}

/// `PUT /api/users/:name/name`: the full name on the login screen.
pub async fn set_name(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<NameBody>,
) -> Response {
    let (me, _) = match session_account(&state, &traveler).await {
        Ok(v) => v,
        Err(r) => return *r,
    };
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "set-name",
        "user": target(&name, &me),
        "full_name": body.full_name.trim(),
        "auth": body.auth,
    })).await)
}

#[derive(Deserialize)]
pub struct DeleteBody {
    #[serde(default)]
    pub remove_home: bool,
    #[serde(default)]
    pub auth: String,
}

/// `DELETE /api/users/:name` (JSON body): the account goes; its home folder
/// too when `remove_home`.
pub async fn remove(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<DeleteBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "delete",
        "user": name,
        "remove_home": body.remove_home,
        "auth": body.auth,
    })).await)
}


// ── Family (child accounts) ─────────────────────────────────────────────

/// `GET /api/users/:name/family`: a child's rules, age, band, today's
/// status and running exceptions (administrators).
pub async fn family_get(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    let mut a = users_helper::call(&state.config.users_sock, &json!({ "op": "family-get", "user": name })).await;
    if a.ok {
        // The apps installed here as the child's rules see them, and the
        // country's laws: the Family pane only draws.
        if let Some(rules) = a.data.get("rules").and_then(|r| serde_json::from_value(r.clone()).ok()) {
            let plugins: Vec<(String, String, Option<std::path::PathBuf>)> = state
                .plugins
                .list()
                .into_iter()
                .map(|m| {
                    let dir = state.plugins.plugin_dir_for(&m.name);
                    (m.name, m.description.unwrap_or_default(), dir)
                })
                .collect();
            let view = crate::services::family::global().view_for_parent(&rules, &plugins);
            if let (Some(data), Some(extra)) = (a.data.as_object_mut(), view.as_object()) {
                for (k, v) in extra {
                    data.insert(k.clone(), v.clone());
                }
            }
        }
    }
    answer(a)
}

#[derive(Deserialize)]
pub struct FamilySetBody {
    pub rules: Value,
    #[serde(default)]
    pub auth: String,
}

/// `PUT /api/users/:name/family`: the whole rules object.
pub async fn family_set(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<FamilySetBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "family-set", "user": name, "rules": body.rules, "auth": body.auth,
    })).await)
}

#[derive(Deserialize)]
pub struct ExceptionBody {
    /// `site`, `app`, `social`, `minutes` or `bedtime`.
    pub what: String,
    #[serde(default)]
    pub value: String,
    /// `hour`, `today` or `always` (allow only).
    #[serde(default)]
    pub duration: String,
    #[serde(default)]
    pub auth: String,
}

/// `POST /api/users/:name/family/allow`: an exception for an hour, today
/// or always.
pub async fn family_allow(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<ExceptionBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "family-allow", "user": name, "what": body.what, "value": body.value,
        "duration": body.duration, "auth": body.auth,
    })).await)
}

/// `POST /api/users/:name/family/revoke`: take an exception back.
pub async fn family_revoke(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<ExceptionBody>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "family-revoke", "user": name, "what": body.what, "value": body.value, "auth": body.auth,
    })).await)
}

/// `GET /api/users/:name/family/usage`: the last 7 days.
pub async fn family_usage(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-usage", "user": name })).await)
}

// ── Trophies ───────────────────────────────────────────────────────────

fn not_child() -> Response {
    reply(StatusCode::OK, json!({ "success": true, "data": { "child": false } }))
}

/// `GET /api/family/trophies`: a child's own trophies.
pub async fn trophies_own(State(state): State<AppState>, Extension(_traveler): Extension<Traveler>) -> Response {
    if !crate::services::family::global().is_child() {
        return not_child();
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-trophies" })).await)
}

#[derive(Deserialize)]
pub struct ShareBody {
    pub share: bool,
}

/// `POST /api/family/trophies/share`: let the parent see the earned trophies.
pub async fn trophies_share(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<ShareBody>,
) -> Response {
    if !crate::services::family::global().is_child() {
        return not_child();
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-share", "share": body.share })).await)
}

/// `POST /api/family/trophies/seen`: the new trophies were shown.
pub async fn trophies_seen(State(state): State<AppState>, Extension(_traveler): Extension<Traveler>) -> Response {
    if !crate::services::family::global().is_child() {
        return not_child();
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-seen" })).await)
}

#[derive(Deserialize)]
pub struct EventBody {
    pub event: String,
    #[serde(default)]
    pub value: String,
}

/// `POST /api/family/event`: something a page saw the child do. Only the
/// events in `PAGE_EVENTS`; an adult's report is ignored.
pub async fn trophies_event(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<EventBody>,
) -> Response {
    if !crate::services::family::global().is_child() {
        return not_child();
    }
    if !crate::services::family::PAGE_EVENTS.contains(&body.event.as_str()) {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", "unknown event");
    }
    let value = if body.event == "continent" {
        match crate::services::family::continent_from(&body.value) {
            Some(c) => c.to_string(),
            None => return refuse(StatusCode::BAD_REQUEST, "bad_request", "not a place"),
        }
    } else {
        body.value
    };
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": "family-event", "event": body.event, "value": value,
    })).await)
}

/// `GET /api/users/:name/family/trophies`: the parent's view.
pub async fn trophies_child(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = session_account(&state, &traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-trophies", "user": name })).await)
}

#[derive(Deserialize)]
pub struct GiveBody {
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub id: Option<u32>,
    #[serde(default)]
    pub auth: String,
}

async fn give_op(state: &AppState, traveler: &Traveler, op: &str, user: &str, body: GiveBody) -> Response {
    if let Err(r) = session_account(state, traveler).await {
        return *r;
    }
    answer(users_helper::call(&state.config.users_sock, &json!({
        "op": op, "user": user, "icon": body.icon, "value": body.name, "message": body.message,
        "id": body.id, "auth": body.auth,
    })).await)
}

/// `POST /api/users/:name/family/give`: a trophy the parent made.
pub async fn trophies_give(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<GiveBody>,
) -> Response {
    give_op(&state, &traveler, "family-give", &name, body).await
}

/// `POST /api/users/:name/family/give-again`: the same trophy once more.
pub async fn trophies_give_again(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<GiveBody>,
) -> Response {
    give_op(&state, &traveler, "family-give-again", &name, body).await
}

/// `POST /api/users/:name/family/take-back`: undo the last giving.
pub async fn trophies_take_back(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Path(name): Path<String>,
    Json(body): Json<GiveBody>,
) -> Response {
    give_op(&state, &traveler, "family-take-back", &name, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(ok: bool, code: &str) -> Answer {
        Answer { ok, code: code.into(), message: "m".into(), data: json!({"x": 1}) }
    }

    #[test]
    fn a_wrong_password_never_signs_out() {
        for code in ["denied", "forbidden", "self", "last_admin", "rate_limited", "unavailable", "failed", "invalid_user"] {
            assert_ne!(answer(a(false, code)).status(), StatusCode::UNAUTHORIZED, "{code}");
        }
        assert_eq!(answer(a(false, "denied")).status(), StatusCode::FORBIDDEN);
        assert_eq!(answer(a(false, "exists")).status(), StatusCode::CONFLICT);
        assert_eq!(answer(a(true, "success")).status(), StatusCode::OK);
    }

    #[test]
    fn me_means_the_session_account() {
        assert_eq!(target("me", "anna"), "anna");
        assert_eq!(target("luca", "anna"), "luca");
    }
}

// ── The child's own side ────────────────────────────────────────────────

/// `GET /api/family/me`: for a child's session, its rules, today's status,
/// the country rule in force and which plugins are hidden and why; for
/// anyone else `{child: false}`.
pub async fn family_me(State(state): State<AppState>, Extension(_traveler): Extension<Traveler>) -> Response {
    let family = crate::services::family::global();
    let Some(rules) = family.rules() else {
        return reply(StatusCode::OK, json!({ "success": true, "data": { "child": false } }));
    };
    let own = users_helper::call(&state.config.users_sock, &json!({ "op": "family-get" })).await;
    let social = family.social_block(&rules);
    let now = crate::services::family::rules::now();
    let l = crate::services::family::rules::local(now);
    let categories = crate::services::family::rules::effective_categories(&rules, &family.laws(), &l, now);
    let hidden: Vec<Value> = state
        .plugins
        .list()
        .into_iter()
        .filter_map(|m| state.plugins.family_block_reason(&m.name).map(|why| json!({ "plugin": m.name, "reason": why })))
        .collect();
    reply(StatusCode::OK, json!({
        "success": true,
        "data": {
            "child": true,
            "status": own.data.get("status").cloned().unwrap_or(Value::Null),
            "age": own.data.get("age").cloned().unwrap_or(Value::Null),
            "band": own.data.get("band").cloned().unwrap_or(Value::Null),
            "assistant": rules.assistant.enabled,
            "web": { "mode": rules.web.mode, "categories": categories, "family_dns": rules.web.family_dns },
            "social": social,
            "hidden": hidden,
        }
    }))
}

#[derive(Deserialize)]
pub struct TickBody {
    /// The plugin in front, if any.
    #[serde(default)]
    pub app: Option<String>,
}

/// `POST /api/family/tick`: one active minute of a child's session (the
/// page sends it while the screen is in use and not locked).
pub async fn family_tick(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<TickBody>,
) -> Response {
    if !crate::services::family::global().is_child() {
        return reply(StatusCode::OK, json!({ "success": true, "data": { "child": false } }));
    }
    answer(users_helper::call(&state.config.users_sock, &json!({ "op": "family-tick", "app": body.app })).await)
}
