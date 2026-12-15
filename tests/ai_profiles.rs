//! Saved AI setups: the current provider, endpoint, key and model saved by
//! name, listed without the key, applied back into the preferences, deleted.
mod support;

use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{Request, StatusCode},
    Router,
};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", "Bearer ada")
        .header("content-type", "application/json")
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:1234".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn prefs(router: &Router) -> Value {
    call(router, "GET", "/api/preferences", None).await.1["data"].clone()
}

#[tokio::test]
async fn a_setup_is_saved_by_name_listed_without_its_key_and_applied_back() {
    let app = support::TestApp::new().await;
    sqlx::query("INSERT INTO travelers (id, name, email, password_hash, auth_token) VALUES ('ada', 'ada', 'ada@test', '!', 'ada')")
        .execute(&app.state.pool)
        .await
        .unwrap();
    let router = shiny::api::build_router(app.state.clone());

    // An endpoint without a base URL cannot be saved.
    call(
        &router,
        "PUT",
        "/api/preferences",
        Some(json!({"ai.provider": "openai"})),
    )
    .await;
    let (status, _) = call(
        &router,
        "POST",
        "/api/ai/profiles",
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A cloud endpoint, saved under the suggested name.
    call(
        &router,
        "PUT",
        "/api/preferences",
        Some(json!({
            "ai.openai_base_url": "https://api.deepseek.com/v1",
            "ai.openai_api_key": "sk-secret",
            "ai.openai_model": "deepseek-chat",
        })),
    )
    .await;
    let (_, listed) = call(&router, "GET", "/api/ai/profiles", None).await;
    assert_eq!(
        listed["data"]["suggested_name"],
        "deepseek-chat · api.deepseek.com"
    );
    let (status, saved) = call(
        &router,
        "POST",
        "/api/ai/profiles",
        Some(json!({"name": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let deepseek = saved["data"]["id"].as_str().unwrap().to_string();

    // A local endpoint, saved under a name of the user's.
    call(
        &router,
        "PUT",
        "/api/preferences",
        Some(json!({
            "ai.openai_base_url": "http://127.0.0.1:8090/v1",
            "ai.openai_api_key": "",
            "ai.openai_model": "qwen4",
        })),
    )
    .await;
    call(
        &router,
        "POST",
        "/api/ai/profiles",
        Some(json!({"name": "  Strata   casa "})),
    )
    .await;

    let (_, listed) = call(&router, "GET", "/api/ai/profiles", None).await;
    let text = listed.to_string();
    assert!(
        !text.contains("sk-secret"),
        "the key never reaches the browser: {text}"
    );
    let profiles = listed["data"]["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 2, "{listed}");
    assert_eq!(profiles[0]["name"], "deepseek-chat · api.deepseek.com");
    assert_eq!(profiles[0]["host"], "api.deepseek.com");
    assert_eq!(profiles[0]["has_key"], true);
    assert_eq!(profiles[0]["active"], false);
    assert_eq!(profiles[1]["name"], "Strata casa");
    assert_eq!(profiles[1]["active"], true);

    // Applying the cloud setup writes it back, key included.
    let (status, _) = call(
        &router,
        "POST",
        &format!("/api/ai/profiles/{deepseek}/apply"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let now = prefs(&router).await;
    assert_eq!(now["ai.provider"], "openai");
    assert_eq!(now["ai.openai_base_url"], "https://api.deepseek.com/v1");
    assert_eq!(now["ai.openai_api_key"], "sk-secret");
    assert_eq!(now["ai.openai_model"], "deepseek-chat");

    // An Ollama setup switches the provider and leaves the endpoint fields.
    call(
        &router,
        "PUT",
        "/api/preferences",
        Some(json!({"ai.provider": "", "ai.ollama_model": "qwen3:8b"})),
    )
    .await;
    let (_, saved) = call(
        &router,
        "POST",
        "/api/ai/profiles",
        Some(json!({"name": ""})),
    )
    .await;
    let ollama = saved["data"]["id"].as_str().unwrap().to_string();
    call(
        &router,
        "POST",
        &format!("/api/ai/profiles/{deepseek}/apply"),
        None,
    )
    .await;
    call(
        &router,
        "POST",
        &format!("/api/ai/profiles/{ollama}/apply"),
        None,
    )
    .await;
    let now = prefs(&router).await;
    assert_eq!(now["ai.provider"], "");
    assert_eq!(now["ai.ollama_model"], "qwen3:8b");
    assert_eq!(now["ai.openai_base_url"], "https://api.deepseek.com/v1");

    // Deleting forgets the setup and leaves the preferences alone.
    let (status, _) = call(
        &router,
        "DELETE",
        &format!("/api/ai/profiles/{deepseek}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = call(&router, "GET", "/api/ai/profiles", None).await;
    assert_eq!(listed["data"]["profiles"].as_array().unwrap().len(), 2);
    let (status, _) = call(
        &router,
        "POST",
        &format!("/api/ai/profiles/{deepseek}/apply"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(prefs(&router).await["ai.ollama_model"], "qwen3:8b");
}
