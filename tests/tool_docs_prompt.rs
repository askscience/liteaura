//! The tool docs travel as an index: the planning prompt summarizes each tool,
//! the full docs arrive on first use or through `tool_docs`, and the
//! `ai.tool_docs = full` preference restores them whole.
mod support;

use axum::{
    body::{to_bytes, Body},
    extract::{ConnectInfo, Request},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

/// A stand-in for Ollama: scripted replies, and what it was sent.
#[derive(Clone, Default)]
struct Model {
    replies: Arc<Mutex<VecDeque<String>>>,
    calls: Arc<Mutex<Vec<Value>>>,
}

impl Model {
    fn script(&self, replies: &[&str]) {
        let mut queue = self.replies.lock().unwrap();
        queue.clear();
        queue.extend(replies.iter().map(|reply| reply.to_string()));
        self.calls.lock().unwrap().clear();
    }

    fn message(&self, call: usize, index: usize) -> String {
        let calls = self.calls.lock().unwrap();
        calls[call]["messages"][index]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn everything(&self, call: usize) -> String {
        let calls = self.calls.lock().unwrap();
        calls[call]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn serve(&self) -> String {
        let model = self.clone();
        let app = Router::new().route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let model = model.clone();
                async move {
                    let titling = body["messages"][0]["content"]
                        .as_str()
                        .is_some_and(|system| system.starts_with("You write the title of a chat"));
                    if titling {
                        return Json(
                            json!({ "message": { "role": "assistant", "content": "a test chat" } }),
                        );
                    }
                    model.calls.lock().unwrap().push(body);
                    let reply = model
                        .replies
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| "Done.".into());
                    Json(json!({ "message": { "role": "assistant", "content": reply } }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{address}")
    }
}

async fn fixture() -> (support::TestApp, Router, Model) {
    let mut app = support::TestApp::new().await;
    app.stage_plugin("notes");
    app.load_plugins().await;
    let model = Model::default();
    let url = model.serve().await;
    app.state.ollama = shiny::services::ollama::OllamaClient::new(url, "test-model".into());
    sqlx::query("INSERT INTO travelers (id, name, email, password_hash, auth_token) VALUES ('ada', 'ada', 'ada@test', '!', 'ada')")
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.state
        .plugins
        .set_enabled_for("ada", "notes", true)
        .await
        .unwrap();
    let router = shiny::api::build_router(app.state.clone());
    (app, router, model)
}

async fn turn(router: &Router, message: &str) -> Value {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/agent")
        .header("authorization", "Bearer ada")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "message": message, "stream": false }).to_string(),
        ))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:1234".parse::<std::net::SocketAddr>().unwrap(),
    ));
    let response = router.clone().oneshot(request).await.unwrap();
    serde_json::from_slice(
        &to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn the_prompt_carries_an_index_and_the_docs_arrive_on_demand() {
    let (app, router, model) = fixture().await;

    // The index: one line per tool, the rules whole, no long explanations.
    model.script(&["Hello."]);
    turn(&router, "hi").await;
    let system = model.message(0, 0);
    assert!(system.contains("## Plugin tools"), "{system}");
    assert!(system.contains("### notes"), "{system}");
    assert!(system.contains("`{\"action\":\"notes_create\""), "{system}");
    assert!(system.contains("When: Use the Notes tools"), "{system}");
    assert!(
        system.contains("Always include `\"params\"`"),
        "the rules stay whole: {system}"
    );
    assert!(system.contains("\"action\":\"tool_docs\""), "{system}");
    assert!(
        !system.contains("download_size"),
        "generate_image's details stay out: {system}"
    );
    assert!(
        !system.contains("## The JSON contract"),
        "the notes skill stays out: {system}"
    );

    // A core section on request, as the result the model reads next.
    model.script(&[
        r#"{"action":"tool_docs","params":{"name":"generate_image"}}"#,
        "Ok.",
    ]);
    let reply = turn(&router, "how do images work?").await;
    assert_eq!(reply["actions_taken"][0]["action"], "tool_docs", "{reply}");
    let next = model.everything(1);
    assert!(next.contains("Full docs of generate_image:"), "{next}");
    assert!(next.contains("download_size"), "{next}");

    // A plugin's docs on request, handed over like after its first use.
    model.script(&[r#"{"action":"tool_docs","params":{"name":"notes"}}"#, "Ok."]);
    turn(&router, "what can notes do?").await;
    let next = model.everything(1);
    assert!(next.contains("Plugin 'notes' tools:"), "{next}");
    assert!(next.contains("## The JSON contract"), "{next}");

    // `full` brings every doc back into the prompt.
    sqlx::query(
        "INSERT INTO user_preferences (user_id, key, value) VALUES ('ada', 'ai.tool_docs', 'full')",
    )
    .execute(&app.state.pool)
    .await
    .unwrap();
    model.script(&["Hello."]);
    turn(&router, "hi again").await;
    let system = model.message(0, 0);
    assert!(system.contains("download_size"), "{system}");
    assert!(system.contains("## The JSON contract"), "{system}");
    assert!(!system.contains("## Plugin tools"), "{system}");
}
