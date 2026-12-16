//! AI setups saved by name (Settings › Assistant): the provider, the endpoint,
//! the API key and the model, so the user switches between a local server, a
//! cloud API and an Ollama model without typing them again.
//!
//! Saving copies what the user's preferences hold now; applying writes a saved
//! setup back into those preferences, which is what every AI call reads
//! (`services::ai::resolve_for_user`). The key never leaves the server: the
//! list carries the endpoint's host, not the key.
use serde::Serialize;
use sqlx::SqlitePool;

use crate::errors::AppError;
use crate::services::ai::{
    PREF_OLLAMA_MODEL, PREF_OPENAI_API_KEY, PREF_OPENAI_BASE_URL, PREF_OPENAI_MODEL, PREF_PROVIDER,
};

/// The longest name kept, in characters.
const NAME_MAX: usize = 60;

/// One saved setup as the browser sees it.
#[derive(Debug, Serialize, PartialEq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub provider: String,
    /// The endpoint's host (`127.0.0.1:11435`, `api.deepseek.com`), empty for Ollama.
    pub host: String,
    pub model: String,
    /// True when it has an API key (the key itself is not sent).
    pub has_key: bool,
    /// True when the preferences hold exactly this setup now.
    pub active: bool,
    /// The model's window fixed by hand, 0 = ask the server.
    pub context_tokens: i64,
    /// True for an endpoint on this machine, which can be started on demand.
    pub local: bool,
    pub start_command: String,
    pub stop_command: String,
}

/// A saved setup as a request uses it.
#[derive(Debug, Clone)]
pub struct Stored {
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub context_tokens: i64,
}

/// One saved setup of the user, with its key.
pub async fn load(pool: &SqlitePool, user_id: &str, id: &str) -> Result<Option<Stored>, AppError> {
    let row: Option<(String, String, String, String, i64)> = sqlx::query_as(
        "SELECT provider, base_url, api_key, model, context_tokens FROM ai_profiles WHERE user_id = ? AND id = ?",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(provider, base_url, api_key, model, context_tokens)| Stored {
        provider,
        base_url,
        api_key,
        model,
        context_tokens,
    }))
}

/// The window fixed by hand for the saved setup matching this endpoint and
/// model (0 when none is, or it asks the server).
pub async fn fixed_context(pool: &SqlitePool, user_id: &str, base_url: &str, model: &str) -> usize {
    sqlx::query_scalar::<_, i64>(
        "SELECT context_tokens FROM ai_profiles WHERE user_id = ? AND base_url = ? AND model = ? AND context_tokens > 0 LIMIT 1",
    )
    .bind(user_id)
    .bind(base_url)
    .bind(model)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .unwrap_or(0)
    .max(0) as usize
}

/// Change what a saved setup does beyond its endpoint: its window and, for
/// a server on this machine, the commands that start and stop it.
pub async fn update_extras(
    pool: &SqlitePool,
    user_id: &str,
    id: &str,
    context_tokens: Option<i64>,
    start_command: Option<&str>,
    stop_command: Option<&str>,
) -> Result<(), AppError> {
    let Some(stored) = load(pool, user_id, id).await? else {
        return Err(AppError::NotFound("No saved AI setup with that id".into()));
    };
    let local = stored.provider == "openai" && crate::services::local_launch::local_key(&stored.base_url).is_some();
    if !local && (start_command.is_some_and(|c| !c.trim().is_empty()) || stop_command.is_some_and(|c| !c.trim().is_empty())) {
        return Err(AppError::BadRequest("Only a server on this machine can be started and stopped".into()));
    }
    if let Some(n) = context_tokens {
        if n != 0 && !(512..=10_000_000).contains(&n) {
            return Err(AppError::BadRequest("The context must be between 512 and 10,000,000 tokens, or 0".into()));
        }
        sqlx::query("UPDATE ai_profiles SET context_tokens = ? WHERE user_id = ? AND id = ?")
            .bind(n)
            .bind(user_id)
            .bind(id)
            .execute(pool)
            .await?;
    }
    for (column, value) in [("start_command", start_command), ("stop_command", stop_command)] {
        if let Some(v) = value {
            let v: String = v.trim().chars().take(1000).collect();
            sqlx::query(&format!("UPDATE ai_profiles SET {column} = ? WHERE user_id = ? AND id = ?"))
                .bind(v)
                .bind(user_id)
                .bind(id)
                .execute(pool)
                .await?;
        }
    }
    crate::services::local_launch::reload(pool).await;
    Ok(())
}

/// The setup the preferences hold, in the shape a profile stores.
#[derive(Debug, Clone, Default, PartialEq)]
struct Setup {
    provider: String,
    base_url: String,
    api_key: String,
    model: String,
}

impl Setup {
    /// The fields that count for its provider: an Ollama setup ignores the
    /// endpoint and key, so two of them differ only by model.
    fn normalized(mut self) -> Self {
        if self.provider != "openai" {
            self.provider = "ollama".into();
            self.base_url.clear();
            self.api_key.clear();
        }
        self
    }
}

async fn current(pool: &SqlitePool, user_id: &str) -> Result<Setup, AppError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, value FROM user_preferences WHERE user_id = ? AND key IN (?, ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(PREF_PROVIDER)
    .bind(PREF_OPENAI_BASE_URL)
    .bind(PREF_OPENAI_API_KEY)
    .bind(PREF_OPENAI_MODEL)
    .bind(PREF_OLLAMA_MODEL)
    .fetch_all(pool)
    .await?;
    let get = |key: &str| {
        rows.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.trim().to_string())
            .unwrap_or_default()
    };
    let provider = get(PREF_PROVIDER);
    let openai = provider == "openai";
    Ok(Setup {
        provider,
        base_url: get(PREF_OPENAI_BASE_URL),
        api_key: get(PREF_OPENAI_API_KEY),
        model: if openai { get(PREF_OPENAI_MODEL) } else { get(PREF_OLLAMA_MODEL) },
    }
    .normalized())
}

/// `host[:port]` of an endpoint URL, or the URL itself when it does not parse.
fn host_of(url: &str) -> String {
    match reqwest::Url::parse(url.trim()) {
        Ok(parsed) => match (parsed.host_str(), parsed.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_string(),
            _ => url.trim().to_string(),
        },
        Err(_) => url.trim().to_string(),
    }
}

/// The name offered for the setup the preferences hold now:
/// `model · host` for an endpoint, `model · Ollama` for Ollama.
fn suggested_name(setup: &Setup) -> String {
    let model = if setup.model.is_empty() { "default" } else { setup.model.as_str() };
    let place = if setup.provider == "openai" { host_of(&setup.base_url) } else { "Ollama".into() };
    if place.is_empty() {
        model.to_string()
    } else {
        format!("{model} · {place}")
    }
}

fn clean_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MAX).collect()
}

/// Every saved setup of the user, by name, and the name offered for saving
/// the current one.
pub async fn list(pool: &SqlitePool, user_id: &str) -> Result<(Vec<ProfileSummary>, String), AppError> {
    let now = current(pool, user_id).await?;
    let rows: Vec<(String, String, String, String, String, String, i64, String, String)> = sqlx::query_as(
        "SELECT id, name, provider, base_url, api_key, model, context_tokens, start_command, stop_command
         FROM ai_profiles WHERE user_id = ? ORDER BY name COLLATE NOCASE",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let profiles = rows
        .into_iter()
        .map(|(id, name, provider, base_url, api_key, model, context_tokens, start_command, stop_command)| {
            let setup = Setup { provider, base_url, api_key, model }.normalized();
            let local = setup.provider == "openai"
                && crate::services::local_launch::local_key(&setup.base_url).is_some();
            ProfileSummary {
                context_tokens,
                local,
                start_command,
                stop_command,
                id,
                name,
                host: if setup.provider == "openai" { host_of(&setup.base_url) } else { String::new() },
                has_key: !setup.api_key.is_empty(),
                active: setup == now,
                provider: setup.provider,
                model: setup.model,
            }
        })
        .collect();
    Ok((profiles, suggested_name(&now)))
}

/// Save the setup the preferences hold now under `name` (the suggested name
/// when empty). A name already saved is overwritten. Returns its id.
pub async fn save_current(pool: &SqlitePool, user_id: &str, name: &str) -> Result<String, AppError> {
    let setup = current(pool, user_id).await?;
    if setup.provider == "openai" && setup.base_url.is_empty() {
        return Err(AppError::BadRequest("Set the endpoint's base URL before saving".into()));
    }
    let name = match clean_name(name) {
        n if n.is_empty() => clean_name(&suggested_name(&setup)),
        n => n,
    };
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM ai_profiles WHERE user_id = ? AND name = ?")
            .bind(user_id)
            .bind(&name)
            .fetch_optional(pool)
            .await?;
    let id = existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    sqlx::query(
        "INSERT INTO ai_profiles (id, user_id, name, provider, base_url, api_key, model)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET provider = excluded.provider, base_url = excluded.base_url,
           api_key = excluded.api_key, model = excluded.model",
    )
    .bind(&id)
    .bind(user_id)
    .bind(&name)
    .bind(&setup.provider)
    .bind(&setup.base_url)
    .bind(&setup.api_key)
    .bind(&setup.model)
    .execute(pool)
    .await?;
    Ok(id)
}

/// Save an OpenAI-compatible setup under `name` (overwriting one of that
/// name) and make it the current one, as the local model does once it is
/// ready. Returns its id.
pub async fn save_endpoint_and_apply(
    pool: &SqlitePool,
    user_id: &str,
    name: &str,
    base_url: &str,
    model: &str,
) -> Result<String, AppError> {
    let name = clean_name(name);
    let existing: Option<String> =
        sqlx::query_scalar("SELECT id FROM ai_profiles WHERE user_id = ? AND name = ?")
            .bind(user_id)
            .bind(&name)
            .fetch_optional(pool)
            .await?;
    let id = existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    sqlx::query(
        "INSERT INTO ai_profiles (id, user_id, name, provider, base_url, api_key, model)
         VALUES (?, ?, ?, 'openai', ?, '', ?)
         ON CONFLICT(id) DO UPDATE SET provider = excluded.provider, base_url = excluded.base_url,
           api_key = excluded.api_key, model = excluded.model",
    )
    .bind(&id)
    .bind(user_id)
    .bind(&name)
    .bind(base_url)
    .bind(model)
    .execute(pool)
    .await?;
    apply(pool, user_id, &id).await?;
    Ok(id)
}

/// Make a saved setup the current one: its fields go into the preferences.
/// An Ollama setup keeps the endpoint fields as they are, so switching back
/// to the endpoint later still finds them.
pub async fn apply(pool: &SqlitePool, user_id: &str, id: &str) -> Result<(), AppError> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT provider, base_url, api_key, model FROM ai_profiles WHERE user_id = ? AND id = ?",
    )
    .bind(user_id)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let (provider, base_url, api_key, model) =
        row.ok_or_else(|| AppError::NotFound("No saved AI setup with that id".into()))?;
    let values = if provider == "openai" {
        serde_json::json!({
            PREF_PROVIDER: "openai",
            PREF_OPENAI_BASE_URL: base_url,
            PREF_OPENAI_API_KEY: api_key,
            PREF_OPENAI_MODEL: model,
        })
    } else {
        // The empty provider is Ollama, as the settings page writes it.
        serde_json::json!({ PREF_PROVIDER: "", PREF_OLLAMA_MODEL: model })
    };
    crate::services::preferences::PreferenceStore::new(pool)
        .put(user_id, &values)
        .await
}

/// Forget a saved setup. The current preferences do not change.
pub async fn delete(pool: &SqlitePool, user_id: &str, id: &str) -> Result<(), AppError> {
    let done = sqlx::query("DELETE FROM ai_profiles WHERE user_id = ? AND id = ?")
        .bind(user_id)
        .bind(id)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AppError::NotFound("No saved AI setup with that id".into()));
    }
    crate::services::local_launch::reload(pool).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_hosts_read_well() {
        assert_eq!(host_of("http://127.0.0.1:11435/v1"), "127.0.0.1:11435");
        assert_eq!(host_of("https://api.deepseek.com/v1"), "api.deepseek.com");
        let endpoint = Setup {
            provider: "openai".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            api_key: "k".into(),
            model: "deepseek-chat".into(),
        };
        assert_eq!(suggested_name(&endpoint), "deepseek-chat · api.deepseek.com");
        let ollama = Setup { provider: String::new(), model: "qwen3:8b".into(), ..Default::default() }.normalized();
        assert_eq!(suggested_name(&ollama), "qwen3:8b · Ollama");
        assert_eq!(suggested_name(&Setup::default().normalized()), "default · Ollama");
        assert_eq!(clean_name("  Strata   casa  "), "Strata casa");
        assert_eq!(clean_name(&"x".repeat(100)).len(), NAME_MAX);
    }

    #[test]
    fn an_ollama_setup_ignores_the_endpoint_fields() {
        let a = Setup { provider: "".into(), base_url: "http://x".into(), api_key: "k".into(), model: "m".into() };
        let b = Setup { provider: "ollama".into(), model: "m".into(), ..Default::default() };
        assert_eq!(a.normalized(), b.normalized());
    }
}
