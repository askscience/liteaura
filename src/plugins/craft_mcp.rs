//! Craft-app MCP hosts.
//!
//! Every app in the Craft suite ships `<app>-cli` in its Linux package, and
//! `<app>-cli mcp` speaks the Model Context Protocol over stdio: the agent can
//! inspect and edit the app's documents through the app's own engine. The store
//! installs the CLI next to the web app (`PLUGINS_DIR/.craft-mcp/<id>/bin/`)
//! when the user turns AI control on for that app.
//!
//! **An open window is what turns a server on.** [`CraftMcp::sync`] runs at the
//! start of every agent turn with the windows the client reports; every Craft
//! app among them gets a server, and its tools are registered under the app's
//! plugin id — so the AI drives the apps the user is actually working in, the
//! same way it would use any other plugin's tools.
//!
//! **Focus mode narrows that to the focused apps, in code.** With one or more
//! windows focused, [`CraftMcp::sync`] keeps only those apps' servers up and
//! stops + unregisters every other one, so an open-but-unfocused app's tools are
//! neither advertised nor callable — no prompt wording involved. Their tools are
//! registered with the app's plugin id as owner, so the ordinary focus gate
//! applies as well.
//!
//! **Live or headless is decided per app, not per app name.** When the page
//! showing an app exposes the vendor's documented control API, the shell attaches
//! it to [`crate::plugins::craft_control`] and the CLI starts with `--connect`,
//! so the tools act on the window the user sees. Otherwise the CLI runs headless
//! with its automation roots. Any Craft app — including one installed later —
//! lands in whichever mode its build supports, with no code change here.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};

use shiny_plugin_sdk::errors::AppError;
use shiny_plugin_sdk::outcome::ActionOutcome;
use shiny_plugin_sdk::services::PluginCtx;
use shiny_plugin_sdk::tools::{Tool, ToolRequest};

use async_trait::async_trait;

use crate::plugins::craft_control::LiveTarget;
use crate::plugins::manager::PluginManager;
use crate::plugins::store::CraftApp;

/// How long a freshly spawned app CLI gets to answer `initialize` and
/// `tools/list` before the turn continues without it.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
/// One `tools/call` may run an app command; long ones use the app's own
/// `wait:false` + job tools, so this is a backstop.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Longest a single message may take to be written to a CLI's stdin.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// Most `tools/list` pages followed: a server that keeps returning a cursor
/// (the same one, or a new one each time) cannot keep the listing going.
const MAX_TOOL_PAGES: usize = 50;
/// How long a stopped server gets to answer the MCP `shutdown` request.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(1);
/// How long it gets to exit on its own after `exit` + stdin EOF before it is
/// killed. Long enough for an app to flush a document, short enough that
/// closing a window feels immediate.
const STOP_GRACE: Duration = Duration::from_secs(3);
/// Tool results are model context: cap what one call may add to it.
const MAX_RESULT_BYTES: usize = 64 * 1024;
/// One tool's doc fragment (name + description + argument list).
const MAX_DOC_BYTES: usize = 4_000;
/// The protocol revision this host speaks. A server answers with the revision
/// it supports, so a newer server degrades gracefully.
const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// Where the store keeps an app's CLI. A dot-directory: the plugin scanner
/// skips it, and updating the web app (which swaps `PLUGINS_DIR/<id>/`) never
/// touches the binary.
pub fn cli_path(plugins_dir: &Path, id: &str) -> PathBuf {
    plugins_dir
        .join(".craft-mcp")
        .join(id)
        .join("bin")
        .join(format!("{id}-cli"))
}

/// The version of the installed CLI (written by the store), used to tell an
/// outdated AI-control bundle from a current one.
pub fn version_path(plugins_dir: &Path, id: &str) -> PathBuf {
    plugins_dir.join(".craft-mcp").join(id).join("version")
}

/// Where "AI control off" is remembered. Installing an app brings its CLI with
/// it, and the background updater keeps the pair in step — so the user's refusal
/// has to outlive both: this marker is the decision, not a convenience flag.
pub fn opt_out_path(plugins_dir: &Path, id: &str) -> PathBuf {
    plugins_dir.join(".craft-mcp").join(id).join("disabled")
}

/// Whether an app's AI control may be installed: on unless the user turned it
/// off for that app.
pub fn ai_control_allowed(plugins_dir: &Path, id: &str) -> bool {
    !opt_out_path(plugins_dir, id).is_file()
}

/// Whether the installed CLI already comes from `version` — an app update that
/// does not change the CLI must not re-download 60–124 MB for nothing.
/// The release whose CLI last failed to install. The background updater does
/// not retry that release on its own: a download that is refused (too large,
/// a bad archive) would fail the same way every 30 minutes, and each attempt
/// re-installs the app and notifies the user. A new release, or the user
/// turning AI control on again, tries afresh.
pub fn failed_path(plugins_dir: &Path, id: &str) -> PathBuf {
    plugins_dir.join(".craft-mcp").join(id).join("failed")
}

/// Whether the CLI of this release already failed to install.
pub fn ai_control_failed(plugins_dir: &Path, id: &str, version: &str) -> bool {
    std::fs::read_to_string(failed_path(plugins_dir, id))
        .map(|failed| failed.trim() == version)
        .unwrap_or(false)
}

/// Remember (or forget) that this release's CLI failed to install.
pub fn mark_ai_control_failed(plugins_dir: &Path, id: &str, version: Option<&str>) {
    let path = failed_path(plugins_dir, id);
    match version {
        Some(version) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, version);
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn ai_control_current(plugins_dir: &Path, id: &str, version: &str) -> bool {
    cli_path(plugins_dir, id).is_file()
        && std::fs::read_to_string(version_path(plugins_dir, id))
            .map(|installed| installed.trim() == version)
            .unwrap_or(false)
}

// ── Transport ───────────────────────────────────────────────────────────────

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// One JSON-RPC-over-stdio connection to an app's MCP server.
struct McpClient {
    /// `None` once the client has been stopped: closing stdin is the EOF that
    /// tells a well-behaved MCP server to exit.
    stdin: Mutex<Option<ChildStdin>>,
    pending: Pending,
    next_id: AtomicU64,
    /// Held so the process is reaped (and, with `kill_on_drop`, stopped) when
    /// the host drops.
    child: Mutex<Child>,
    label: String,
}

impl McpClient {
    /// Start the app's CLI. `connect` is the control-channel port the page is
    /// answering on (live mode); without one the CLI runs headless, with the
    /// automation roots confining its file access.
    fn spawn(
        cli: &Path,
        app_id: &str,
        label: &str,
        home: &str,
        connect: Option<&LiveTarget>,
    ) -> Result<Self, AppError> {
        let mut command = Command::new(cli);
        command.arg("mcp");
        match connect {
            Some(target) => {
                // Newer CLIs open the channel with this token (`VECTORCRAFT_CONTROL_TOKEN`);
                // without it they exit before the first call.
                command
                    .arg("--connect")
                    .arg(format!("127.0.0.1:{}", target.port))
                    .env(control_token_var(app_id), &target.token);
            }
            None => {
                command
                    .arg("--automation-read-root")
                    .arg(home)
                    .arg("--automation-write-root")
                    .arg(home);
            }
        }
        let mut child = command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            // Diagnostics are not part of the protocol; never block on them.
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| AppError::Internal(format!("could not start {label} MCP: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AppError::Internal(format!("{label} MCP has no stdin")))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AppError::Internal(format!("{label} MCP has no stdout")))?;

        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = pending.clone();
        let reader_label = label.to_string();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                // Responses carry an id; notifications (progress, log) do not.
                let Some(id) = message.get("id").and_then(|value| value.as_u64()) else {
                    continue;
                };
                let Some(sender) = reader_pending.lock().await.remove(&id) else {
                    continue;
                };
                let answer = match message.get("error") {
                    Some(error) => Err(error.to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(answer);
            }
            // EOF: every waiter fails now instead of waiting out its timeout.
            for (_, sender) in reader_pending.lock().await.drain() {
                let _ = sender.send(Err(format!("{reader_label} MCP closed the connection")));
            }
        });

        Ok(Self {
            stdin: Mutex::new(Some(stdin)),
            pending,
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            label: label.to_string(),
        })
    }

    async fn write_line(&self, message: &Value) -> Result<(), AppError> {
        let mut line = message.to_string();
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(AppError::Internal(format!("{} MCP is stopped", self.label)));
        };
        // Bounded: a CLI that stopped reading its stdin would otherwise park
        // this write forever while holding the lock, and every later call for
        // the same app would queue behind it.
        let write = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        };
        match tokio::time::timeout(WRITE_TIMEOUT, write).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(AppError::Internal(format!(
                "{} MCP write failed: {error}",
                self.label
            ))),
            Err(_) => Err(AppError::Internal(format!(
                "{} MCP is not reading its input",
                self.label
            ))),
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), AppError> {
        self.write_line(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, AppError> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(id, sender);
        let message = json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params,
        });
        if let Err(error) = self.write_line(&message).await {
            self.pending.lock().await.remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(CALL_TIMEOUT, receiver).await {
            Ok(Ok(answer)) => answer.map_err(|error| {
                AppError::Internal(format!("{} MCP call failed: {error}", self.label))
            }),
            Ok(Err(_)) => Err(AppError::Internal(format!(
                "{} MCP dropped the request",
                self.label
            ))),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(AppError::Internal(format!(
                    "{} MCP did not answer within {}s",
                    self.label,
                    CALL_TIMEOUT.as_secs()
                )))
            }
        }
    }

    async fn list_tools(&self) -> Result<Vec<McpToolInfo>, AppError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params).await?;
            if let Some(tools) = result.get("tools").and_then(|value| value.as_array()) {
                for tool in tools {
                    let Some(name) = tool.get("name").and_then(|value| value.as_str()) else {
                        continue;
                    };
                    out.push(McpToolInfo {
                        name: name.to_string(),
                        description: tool
                            .get("description")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        input_schema: tool
                            .get("inputSchema")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                    });
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(out)
    }

    /// Ask the process to leave, then reap it. Graceful first: the MCP
    /// lifecycle (`shutdown` request, `exit` notification), then EOF on stdin
    /// (a well-behaved stdio server exits on that), then a bounded wait. Only
    /// a server that refuses all of that is killed. Idempotent.
    async fn stop(&self) {
        // The request may hang on a server that does not implement lifecycle
        // methods; it must not hold the window close hostage.
        let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, self.request("shutdown", json!({}))).await;
        let _ = self.notify("exit", json!({})).await;
        // Dropping the pipe is the graceful signal for stdio transports.
        self.stdin.lock().await.take();
        let mut child = self.child.lock().await;
        if tokio::time::timeout(STOP_GRACE, child.wait())
            .await
            .is_err()
        {
            tracing::warn!("{} MCP ignored shutdown; killing it", self.label);
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    }
}

// ── Tool metadata and registration ──────────────────────────────────────────

#[derive(Debug, Clone)]
struct McpToolInfo {
    /// The name the app's server answers to (`doc_open`, …).
    name: String,
    description: String,
    input_schema: Value,
}

/// The action key a Craft app tool is registered as. The app id prefixes it so
/// two apps (and the core) can never collide on a common name, and the model
/// can tell whose tool it is.
fn registered_tool_name(app_id: &str, mcp_name: &str) -> String {
    let mut suffix = String::with_capacity(mcp_name.len());
    for ch in mcp_name.chars() {
        if ch.is_ascii_alphanumeric() {
            suffix.push(ch.to_ascii_lowercase());
        } else {
            suffix.push('_');
        }
    }
    format!("{app_id}_{suffix}")
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

/// A tool result cut at the context budget, saying how much was left out and
/// what to do about it — an app catalog can be hundreds of kilobytes, and a
/// silently cut JSON blob reads as corrupt.
fn truncate_result(text: &str) -> String {
    if text.len() <= MAX_RESULT_BYTES {
        return text.to_string();
    }
    let mut cut = MAX_RESULT_BYTES;
    while !text.is_char_boundary(cut) && cut > 0 {
        cut -= 1;
    }
    format!(
        "{}\n[truncated: {} of {} bytes shown — ask the app for less at a time (filter, page \
         or a narrower query) instead of the whole list]",
        &text[..cut],
        cut,
        text.len()
    )
}

/// One line of argument names/types from the tool's JSON schema — enough for
/// the model to call it, without dumping the whole schema into the prompt.
fn argument_summary(schema: &Value) -> String {
    let Some(properties) = schema.get("properties").and_then(|value| value.as_object()) else {
        return String::new();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(|value| value.as_array())
        .map(|list| list.iter().filter_map(|value| value.as_str()).collect())
        .unwrap_or_default();
    let mut names: Vec<(&String, &Value)> = properties.iter().collect();
    names.sort_by_key(|(name, _)| name.to_string());
    let arguments: Vec<String> = names
        .into_iter()
        .map(|(name, spec)| {
            let kind = spec
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("any");
            if required.iter().any(|required| *required == name) {
                format!("{name} ({kind}, required)")
            } else {
                format!("{name} ({kind})")
            }
        })
        .collect();
    truncate(&arguments.join(", "), 1200)
}

fn tool_doc(app_name: &str, registered: &str, info: &McpToolInfo) -> String {
    let description = truncate(info.description.trim(), 900);
    let arguments = argument_summary(&info.input_schema);
    let mut doc = format!("### {app_name}: `{registered}`\n");
    if !description.is_empty() {
        doc.push_str(&description);
        doc.push('\n');
    }
    if !arguments.is_empty() {
        doc.push_str(&format!("Arguments: {arguments}\n"));
    }
    truncate(&doc, MAX_DOC_BYTES)
}

/// A running app server, shared by every tool it advertised.
struct ServerHandle {
    client: McpClient,
    /// True when the CLI is connected to the page's control channel, so its
    /// tools act on the window the user sees (`plugins::craft_control`).
    live: bool,
}

// ── The `Tool` adapter ──────────────────────────────────────────────────────

struct McpTool {
    registered: String,
    step: String,
    doc: String,
    tool_name: String,
    server: Arc<ServerHandle>,
}

#[async_trait]
impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.registered
    }

    fn step_label(&self) -> &str {
        &self.step
    }

    fn doc_fragment(&self) -> Option<&str> {
        Some(&self.doc)
    }

    async fn invoke(
        &self,
        _ctx: &PluginCtx,
        req: ToolRequest<'_>,
    ) -> Result<ActionOutcome, AppError> {
        let result = self
            .server
            .client
            .request(
                "tools/call",
                json!({ "name": self.tool_name, "arguments": req.params }),
            )
            .await?;
        let is_error = result
            .get("isError")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let mut text = String::new();
        let mut images = 0usize;
        if let Some(items) = result.get("content").and_then(|value| value.as_array()) {
            for item in items {
                match item.get("type").and_then(|value| value.as_str()) {
                    Some("text") => {
                        if let Some(chunk) = item.get("text").and_then(|value| value.as_str()) {
                            text.push_str(chunk);
                            text.push('\n');
                        }
                    }
                    Some("image") => images += 1,
                    _ => {}
                }
            }
        }
        let text = truncate_result(text.trim());
        if is_error {
            return Ok(ActionOutcome::error(
                self.registered.clone(),
                if text.is_empty() {
                    "the app reported an error".into()
                } else {
                    text
                },
            ));
        }
        let mut data = json!({ "content": text });
        if images > 0 {
            data["images"] = json!(images);
            data["note"] = json!("image content is not included in this reply");
        }
        Ok(ActionOutcome::ok(self.registered.clone(), data))
    }
}

// ── The host ────────────────────────────────────────────────────────────────

/// Runs at most one MCP server per focused Craft app. Cloned cheaply (the
/// process map is shared).
#[derive(Clone, Default)]
pub struct CraftMcp {
    hosts: Arc<Mutex<HashMap<String, Arc<ServerHandle>>>>,
}

impl CraftMcp {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apps whose MCP server is running right now (diagnostics/tests).
    pub async fn running_apps(&self) -> Vec<String> {
        let mut out: Vec<String> = self.hosts.lock().await.keys().cloned().collect();
        out.sort();
        out
    }

    /// Apps whose server is connected to the window (live), not to a headless
    /// engine. The prompt tells the model which of the two it is talking to.
    pub async fn live_apps(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .hosts
            .lock()
            .await
            .iter()
            .filter(|(_, host)| host.live)
            .map(|(id, _)| id.clone())
            .collect();
        out.sort();
        out
    }

    /// Stop one app's server right now (its window was closed, or the plugin
    /// was deactivated). Graceful shutdown, then its tools leave the registry —
    /// the same cleanup `sync` does for a stale app, without waiting for the
    /// next agent turn. A no-op when the app has no server running.
    pub async fn stop_app(&self, manager: &PluginManager, id: &str) {
        let host = self.hosts.lock().await.remove(id);
        let Some(host) = host else { return };
        host.client.stop().await;
        manager.tools().uninstall_plugin(id);
        tracing::debug!("Craft MCP for {id} stopped (window closed or plugin deactivated)");
    }

    /// Stop every running app server. Used when a fresh session starts: with
    /// "remember" off nothing from the previous sign-in may keep running.
    pub async fn stop_all(&self, manager: &PluginManager) {
        let hosts: Vec<(String, Arc<ServerHandle>)> = { self.hosts.lock().await.drain().collect() };
        for (id, host) in hosts {
            host.client.stop().await;
            manager.tools().uninstall_plugin(&id);
            tracing::debug!("Craft MCP for {id} stopped (fresh session)");
        }
    }

    /// The rule in one place, called once per agent turn, before the tool list
    /// is built: every **open** Craft app keeps its server, and while the user is
    /// in focus mode only the **focused** apps do. `open` and `focused` are the
    /// window names the client reported — anything that is not a Craft app is
    /// dropped when the servers start. `home` scopes the app's file access.
    ///
    /// Whether the server talks to the **window** or runs headless is decided per
    /// app by [`CraftControl`]: a page that exposes the vendor's control API
    /// attaches through the proxy, and the CLI then starts with `--connect`. A
    /// server whose mode changed is restarted, so the model never keeps tools
    /// that act on last turn's target.
    pub async fn sync(
        &self,
        manager: &PluginManager,
        control: &crate::plugins::craft_control::CraftControl,
        plugins_dir: &Path,
        home: &str,
        open: &BTreeSet<String>,
        focused: &BTreeSet<String>,
    ) {
        let wanted = wanted_apps(open, focused);

        // Which apps a page is answering for right now. This also creates the
        // link's loopback port on first use; the app's CLI connects to it only
        // when a page is attached.
        let mut live_ports: HashMap<String, Option<LiveTarget>> = HashMap::new();
        for id in &wanted {
            live_ports.insert(id.clone(), control.live_target(id).await);
        }

        // Stop what is neither open nor focused — and anything whose CLI was
        // removed since (AI control turned off), or whose live/headless mode no
        // longer matches the page. Its tools leave the registry with it, so the
        // turn cannot advertise or call them.
        let stale: Vec<(String, Arc<ServerHandle>)> = {
            let hosts = self.hosts.lock().await;
            hosts
                .iter()
                .filter(|(id, host)| {
                    !wanted.contains(*id)
                        || !cli_path(plugins_dir, id).is_file()
                        || host.live != live_ports.get(*id).is_some_and(Option::is_some)
                })
                .map(|(id, host)| (id.clone(), host.clone()))
                .collect()
        };
        for (id, host) in stale {
            host.client.stop().await;
            // Craft apps contribute no tools of their own, so this removes
            // exactly the MCP tools registered under this app id.
            manager.tools().uninstall_plugin(&id);
            self.hosts.lock().await.remove(&id);
            tracing::debug!(
                "Craft MCP for {id} stopped (window closed, AI control off, or mode changed)"
            );
        }

        // Start what is wanted and has a CLI installed.
        for id in &wanted {
            if self.hosts.lock().await.contains_key(id) {
                continue;
            }
            let Some(app) = CraftApp::by_id(id) else {
                continue;
            };
            if !manager.kind_for(id).is_web() {
                continue; // only the store's web apps carry an MCP CLI
            }
            let cli = cli_path(plugins_dir, id);
            if !cli.is_file() {
                continue; // AI control was not enabled for this app
            }
            let connect = live_ports.get(id).cloned().flatten();
            match start_server(app, &cli, home, manager, connect.as_ref()).await {
                Ok(host) => {
                    self.hosts.lock().await.insert(id.clone(), host);
                }
                Err(error) => {
                    tracing::warn!("Craft MCP for {} did not start: {error}", app.id)
                }
            }
        }
    }
}

/// The vendor's variable for the control token: `vectorcraft` → `VECTORCRAFT_CONTROL_TOKEN`.
fn control_token_var(app_id: &str) -> String {
    format!(
        "{}_CONTROL_TOKEN",
        app_id.to_ascii_uppercase().replace('-', "_")
    )
}

/// The apps whose MCP server belongs to this turn: every open one — or, while
/// the user is in focus mode, only the focused ones. Focus mode is the user
/// narrowing the AI to the work in front of them, so it wins over the open
/// windows; with it off, an open app is what the AI may drive.
fn wanted_apps(open: &BTreeSet<String>, focused: &BTreeSet<String>) -> BTreeSet<String> {
    if focused.is_empty() {
        open.clone()
    } else {
        focused.clone()
    }
}

/// Spawn one app CLI, handshake, list its tools and register them under the
/// app's plugin id. `connect` selects the target: a live page's control channel
/// or a headless engine.
async fn start_server(
    app: &'static CraftApp,
    cli: &Path,
    home: &str,
    manager: &PluginManager,
    connect: Option<&LiveTarget>,
) -> Result<Arc<ServerHandle>, AppError> {
    let live = connect.is_some();
    let client = McpClient::spawn(cli, app.id, app.name, home, connect)?;
    let initialized = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        client
            .request(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "shiny", "version": env!("CARGO_PKG_VERSION") },
                }),
            )
            .await?;
        client
            .notify("notifications/initialized", json!({}))
            .await?;
        client.list_tools().await
    })
    .await
    .map_err(|_| AppError::Internal(format!("{} MCP handshake timed out", app.name)))??;

    let server = Arc::new(ServerHandle { client, live });
    let registry = manager.tools();
    for info in initialized {
        let registered = registered_tool_name(app.id, &info.name);
        let tool = McpTool {
            doc: tool_doc(app.name, &registered, &info),
            step: format!("Using {}…", app.name),
            tool_name: info.name,
            registered,
            server: server.clone(),
        };
        registry.install_owned(Arc::new(tool), app.id);
    }
    tracing::info!("Craft MCP for {} ready", app.id);
    Ok(server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_cli_is_remembered_for_its_release_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let plugins = dir.path();
        assert!(!ai_control_failed(plugins, "vectorcraft", "0.26.0"));
        mark_ai_control_failed(plugins, "vectorcraft", Some("0.26.0"));
        assert!(ai_control_failed(plugins, "vectorcraft", "0.26.0"));
        // A new release tries again.
        assert!(!ai_control_failed(plugins, "vectorcraft", "0.27.0"));
        mark_ai_control_failed(plugins, "vectorcraft", None);
        assert!(!ai_control_failed(plugins, "vectorcraft", "0.26.0"));
    }

    fn info(name: &str, description: &str, schema: Value) -> McpToolInfo {
        McpToolInfo {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
        }
    }

    /// Tool keys are prefixed with the app id so two apps (and the core) never
    /// collide, and the model can tell whose tool it is.
    #[test]
    fn tool_names_are_prefixed_and_normalized() {
        assert_eq!(
            registered_tool_name("photocraft", "doc_open"),
            "photocraft_doc_open"
        );
        assert_eq!(
            registered_tool_name("wordcraft", "execute"),
            "wordcraft_execute"
        );
        assert_eq!(
            registered_tool_name("photocraft", "ui.menu.invoke"),
            "photocraft_ui_menu_invoke"
        );
        assert_ne!(
            registered_tool_name("photocraft", "doc_open"),
            registered_tool_name("wordcraft", "doc_open")
        );
    }

    /// The doc fragment names the tool, says what it does and lists its
    /// arguments (required first-class), so the model can call it without the
    /// whole JSON schema in the prompt.
    #[test]
    fn docs_are_compact_and_name_the_arguments() {
        let doc = tool_doc(
            "PhotoCraft",
            "photocraft_command_run",
            &info(
                "command_run",
                "Run one engine command by id. Use command_list to discover ids.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "params": { "type": "object" },
                        "wait": { "type": "boolean" }
                    },
                    "required": ["id"]
                }),
            ),
        );
        assert!(
            doc.contains("PhotoCraft: `photocraft_command_run`"),
            "{doc}"
        );
        assert!(doc.contains("Use command_list"), "{doc}");
        assert!(doc.contains("id (string, required)"), "{doc}");
        assert!(doc.contains("wait (boolean)"), "{doc}");
        assert!(
            !doc.contains("JSON Schema"),
            "the raw schema stays out: {doc}"
        );
        assert!(doc.len() <= MAX_DOC_BYTES);
    }

    #[test]
    fn docs_and_results_are_bounded() {
        let long = "x".repeat(10_000);
        let doc = tool_doc("App", "app_tool", &info("tool", &long, json!({})));
        assert!(doc.len() <= MAX_DOC_BYTES + 8, "{}", doc.len());
        assert!(doc.contains('…'), "the description is truncated: {doc}");
        assert!(
            !doc.contains(&"x".repeat(2_000)),
            "not the whole description"
        );
        assert!(truncate(&long, 100).len() <= 104);
        // A multi-byte character is never split.
        assert!(truncate(&"é".repeat(100), 7).is_char_boundary(0));
    }

    /// A whole app catalog can be hundreds of kilobytes: the result is cut at
    /// the budget and says what was left out, so the model asks for less
    /// instead of reading a silently corrupted JSON blob.
    #[test]
    fn oversized_results_say_so() {
        let long = "y".repeat(MAX_RESULT_BYTES + 500);
        let out = truncate_result(&long);
        assert!(out.len() < long.len(), "{}", out.len());
        assert!(out.contains("[truncated:"), "{}", &out[out.len() - 160..]);
        assert!(
            out.contains(&format!("of {} bytes", long.len())),
            "names the real size"
        );
        // A small result passes through untouched.
        assert_eq!(truncate_result("ok"), "ok");
    }

    /// The rule: an open app is what the AI may drive; focus mode narrows that
    /// to the focused apps alone, and with nothing open and nothing focused
    /// there is no server at all.
    #[test]
    fn open_apps_run_unless_focus_mode_narrows_them() {
        let open: BTreeSet<String> = ["photocraft", "wordcraft"]
            .iter()
            .map(|name| name.to_string())
            .collect();
        let focused_one: BTreeSet<String> =
            ["wordcraft"].iter().map(|name| name.to_string()).collect();

        assert_eq!(wanted_apps(&open, &BTreeSet::new()), open);
        assert_eq!(wanted_apps(&open, &focused_one), focused_one);
        // A focused app with no window is still served: the focus set is the
        // user's own statement about what they are working on.
        assert_eq!(wanted_apps(&BTreeSet::new(), &focused_one), focused_one);
        assert!(wanted_apps(&BTreeSet::new(), &BTreeSet::new()).is_empty());
    }

    /// Turning AI control off is a decision, and it has to outlive an app update
    /// (installs bring the CLI) — so it lives in the app's own `.craft-mcp` dir,
    /// next to the CLI it removed.
    #[test]
    fn the_opt_out_lives_with_the_cli() {
        let path = opt_out_path(Path::new("/data/plugins"), "photocraft");
        assert_eq!(
            path,
            Path::new("/data/plugins/.craft-mcp/photocraft/disabled")
        );
        // A path the filesystem has never seen means AI control is on.
        assert!(ai_control_allowed(Path::new("/data/plugins"), "photocraft"));
    }

    /// The CLI lives outside the plugin directory, in a dot-dir the plugin
    /// scanner skips — a web-app update swaps the plugin dir and must not take
    /// the binary with it.
    #[test]
    fn the_cli_lives_outside_the_plugin_directory() {
        let path = cli_path(Path::new("/data/plugins"), "photocraft");
        assert_eq!(
            path,
            Path::new("/data/plugins/.craft-mcp/photocraft/bin/photocraft-cli")
        );
        let relative = path.strip_prefix("/data/plugins").unwrap();
        assert!(relative.components().next().unwrap().as_os_str() == ".craft-mcp");
    }

    /// End to end against a real app CLI, when one is pointed at:
    ///
    /// ```sh
    /// SHINY_CRAFT_CLI=/path/to/photocraft-cli \
    ///   cargo test -p shiny --lib a_real_app_cli -- --ignored --nocapture
    /// ```
    ///
    /// Ignored by default: CI has no app binary (and the CLI downloads 60–90 MB
    /// of engine). This is the check that the handshake, `tools/list` and
    /// `tools/call` work against the real server.
    #[tokio::test]
    #[ignore = "needs a Craft app CLI (set SHINY_CRAFT_CLI)"]
    async fn a_real_app_cli_registers_and_runs_its_tools() {
        let Ok(cli) = std::env::var("SHINY_CRAFT_CLI") else {
            eprintln!("SHINY_CRAFT_CLI not set, skipping");
            return;
        };
        let client = McpClient::spawn(Path::new(&cli), "photocraft", "PhotoCraft", "/tmp", None)
            .expect("spawn");
        let tools = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
            client
                .request(
                    "initialize",
                    json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "capabilities": {},
                        "clientInfo": { "name": "shiny-test", "version": "0.1" },
                    }),
                )
                .await?;
            client
                .notify("notifications/initialized", json!({}))
                .await?;
            client.list_tools().await
        })
        .await
        .expect("handshake did not time out")
        .expect("handshake succeeded");
        assert!(
            tools.iter().any(|tool| tool.name == "command_list"),
            "the app advertises command_list: {:?}",
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>()
        );
        let info = tools
            .iter()
            .find(|tool| tool.name == "command_list")
            .unwrap();
        assert!(!info.description.is_empty());
        assert!(tool_doc("PhotoCraft", "photocraft_command_list", info)
            .contains("photocraft_command_list"));
        // What a focused PhotoCraft adds to the prompt, with the real server.
        let total: usize = tools
            .iter()
            .map(|tool| tool_doc("PhotoCraft", "x", tool).len())
            .sum();
        println!("{} tools, {total} doc bytes", tools.len());
        assert!(total < 120_000, "doc fragments stay bounded: {total}");

        let result = client
            .request(
                "tools/call",
                json!({ "name": "command_list", "arguments": {} }),
            )
            .await
            .expect("tools/call answers");
        assert_ne!(
            result.get("isError"),
            Some(&Value::Bool(true)),
            "command_list must not report an error"
        );
        let text = result["content"][0]["text"].as_str().expect("text content");
        assert!(
            text.trim_start().starts_with('['),
            "command_list answers a bare JSON array: {}",
            &text[..text.len().min(120)]
        );
        client.stop().await;
    }
}
