# The agent loop and tool dispatch

Shiny's "AI assistant" is a single agent loop: the user speaks or types, the model
is asked to either call one tool or answer in plain language, the core executes
the tool, feeds the result back, and repeats until the model stops calling
tools or the turn is stopped. Everything domain-specific (trips, mail, word
processor, radio, …) is a **plugin tool**; the core owns only the loop, the
dispatch machinery, and a handful of built-in control actions.

This document follows one turn from HTTP request to saved reply. It covers the
system-prompt assembly, action parsing, the registry dispatch path, the
continuation loop, stop/cancel, step labels and humanization, artifact
autosave, notifications, and provider resolution.

Related reading: [Chat & memory](chat.md),
[Voice](voice.md) (spoken-reply rules),
[Plugins](../plugins/README.md),
[Desktop](desktop.md) (workspaces/window control),
[Web UI](web-ui.md) (the frontend turn state machine),
and the REST reference in [Chat & agent API](../api/chat-agent.md).

---

## 1. At a glance

| Piece | File | Role |
|---|---|---|
| HTTP entry points | `src/api/agent.rs` | `AgentRequest` parsing, system-prompt assembly, JSON + SSE handlers, stop handler, turn persistence. |
| Run loop | `src/services/agent_runner.rs` | `run_agent`: iteration, cancellation, tool execution, artifacts, result assembly. |
| Tool docs index | `src/services/tool_docs.rs` | The compact `## Tools` block, the full core sections on demand, the `ai.tool_docs` preference. |
| Prompt shapes & labels | `src/services/agent_steps.rs` | Planning/continuation prompts, `describe_tool_step`, step/done/failed labels, `thinking_label`. |
| Action parsing & dispatch | `src/services/agent_tools.rs` | `parse_actions`, `strip_action_blocks`, `execute_action`, core built-ins, the focus-mode scope. |
| Cancellation | `src/services/agent_cancel.rs` | `TurnRegistry`, `CancelHandle`, `StopOutcome`, late-stop annotation. |
| Terminal approval | `src/services/approval.rs` | Pending allow/deny requests, per-chat consent, the `approval` round trip. |
| Questions, plans, choices | `src/services/ask.rs`, `src/services/plugin_dev/` | The `ask` round trip; `ask_user`, `plan_propose`, `plugin_dev_start`; a conversation's language and plan. |
| Terminal safety guard | `src/services/terminal_guard.rs` | Hard-coded refusal of system-destroying commands. |
| Provider resolution | `src/services/ai.rs` | `AiClient`, `ResolvedAi`, `resolve_for_user`. |
| Providers | `src/services/openai.rs`, `crates/shiny-plugin-sdk/src/services.rs` | OpenAI-compatible and Ollama clients. |
| Memory | `src/services/chat_memory.rs` | Conversations, history, turn saving, interrupted notes. |
| Artifacts | `src/services/artifacts.rs` | Autosave, summaries, merge updates. |
| Tool trait / registry | `crates/shiny-plugin-sdk/src/tools.rs`, `src/plugins/registry.rs` | `Tool`, `ToolRequest`, `parse_actions`, aliases, `bridged()`. |
| Traveler plugin fallback | `src/services/agent_tools.rs` | Refusal of traveler verbs when the plugin is unloaded/deactivated. |

The loop is deliberately small. Its constants:

```rust
// src/services/agent_runner.rs
const MAX_TOOL_STEPS: usize = 40;
```

---

## 2. Request entry points

The live route table is in `src/api/mod.rs`:

```rust
.route("/api/agent", post(agent::handle_agent_dispatch))
.route("/api/agent/stop", post(agent::handle_agent_stop))
```

All routes below `protected_routes` in `src/api/mod.rs` are wrapped by
`auth_middleware` (`src/auth/mod.rs`), which resolves a `Traveler` from either
the `Authorization: Bearer <token>` header or the `shiny_token` cookie (plus a
loopback-only session token used by the local kiosk). The resolved `Traveler`
arrives in the handler as an axum `Extension`.

`handle_agent_dispatch` chooses the transport by the request's `stream` field:

```rust
pub async fn handle_agent_dispatch(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(body): Json<AgentRequest>,
) -> Result<axum::response::Response, AppError> {
    if body.stream.unwrap_or(false) {
        let sse = handle_agent_stream(State(state), Extension(traveler), Json(body)).await?;
        Ok(sse.into_response())
    } else {
        let json = handle_agent(State(state), Extension(traveler), Json(body)).await?;
        Ok(json.into_response())
    }
}
```

| Mode | Handler | Transport |
|---|---|---|
| `stream: false` / omitted | `handle_agent` | One `application/json` response. |
| `stream: true` | `handle_agent_stream` | `text/event-stream` SSE: `step` (and, with thinking on, `thinking`) events, an `artifact` event for each tool artifact saved mid-turn, a `tool` event (the chat's tool-card record) after each tool call, an `approval` event when a terminal command needs consent, then `done`/`error`. |

The frontend always sets `stream: true` (`web/js/agent.js`) and parses the SSE
stream itself; the transport modes are the two rows above.

### Request shape

`AgentRequest` (`src/api/agent.rs`):

| Field | Type | Meaning |
|---|---|---|
| `message` | string (required) | The user's turn. |
| `mode` | string? | Free-form mode label; defaults to `"single"`. Echoed back in the response and injected into prompts. |
| `lang` | string? | ISO language code; defaults to `"en"`. Converted to a language name for the prompt, named in its first line and again in a closing "Reply language" rule (planning and continuation prompts alike), so an English history or search result does not pull the reply into English. |
| `ai_name` | string? | Assistant persona name; defaults to `"Shiny"`. |
| `ollama_model` | string? | Per-request model override (Ollama only). |
| `think` | string or bool? | The reasoning level (Settings › Assistant › Thinking; the chat's brain button switches between off and the last level): `"off"`, `"low"`, `"medium"` or `"high"`; older clients send `false` / `true`. On, the trace is streamed as `thinking` events and saved with the reply; omitted leaves the model's default. Ollama takes on or off only, downgraded to the default when the model cannot think. On an OpenAI-compatible endpoint `"off"` sends `reasoning_effort: "none"` and `chat_template_kwargs.enable_thinking: false`, a level sends `reasoning_effort` with that level. |
| `stream` | bool? | Selects SSE vs JSON. |
| `context` | object? | `{lat, lon, heading}` — live location. |
| `desktop` | object? | `{active, workspaces:[{index, windows:[]}], workspaces_enabled, focused:[]}`. |
| `conversation_id` | string? | Continue this thread; omit to start a new one. |
| `voice` | bool (default `false`) | Spoken reply constraints. |
| `turn_id` | string? | Client-generated id for stop/cancel. |

### Stop request

`POST /api/agent/stop` takes `{turn_id, conversation_id?}` and is handled by
`handle_agent_stop` (see [§8](#8-stop--cancel)).

---

## 3. Preparing a turn (`prepare_agent`)

`prepare_agent` (`src/api/agent.rs`) does everything that does not depend on the
model: defaults, context, provider-independent model selection, the active
plugin set, the skill/persona/context blocks, the plugin catalog, the desktop
snapshot, and conversation memory. It returns a `PreparedAgent`:

```rust
struct PreparedAgent {
    input: AgentRunInput,
    trip_id: Option<String>,
    conversation_id: String,
    requested_model: Option<String>,
    turn_id: Option<String>,
}
```

### 3.1 Defaults and context

```rust
let mode = body.mode.unwrap_or_else(|| "single".into());
let lang = body.lang.unwrap_or_else(|| "en".into());
let voice = body.voice;
let requested_model = /* trimmed body.ollama_model, or None */;
let ctx = AgentContext {
    lat, lon, heading,
    lang: lang.clone(),
    ollama_model: requested_model.clone(),
    workspaces_enabled: body.desktop...workspaces_enabled.unwrap_or(true),
    focused,   // focus mode: set from the same set the skills are scoped to
};
```

`AgentContext` is defined in the SDK (`crates/shiny-plugin-sdk/src/context.rs`)
and is handed to every tool invocation. `workspaces_enabled` defaults to `true`
so older clients keep the wide-screen behaviour; a vertical, phone-like screen
sends `false`.

### 3.2 Active plugin set

```rust
let installed: BTreeSet<String> = state.plugins.session_active_set(&traveler.id).await;
```

`session_active_set` (`src/plugins/manager.rs`) is governed by the
`session.remember` preference:

- **remember on** — installed plugins minus those explicitly disabled.
- **remember off** — only plugins with an explicit `enabled = 1` row (opt-in).
  The boot reset (`POST /api/plugins/session/reset`) drops the previous
  session's rows, so a sign-in starts empty and grows as the user or the AI
  activates plugins; deactivating deletes the row instead of remembering an
  "off".

The active set decides which plugins' skills, persona fragments and context
lines enter the system prompt, and which plugin tools are callable.

### 3.3 Traveler context

When `traveler` is active, the core adds the active trip and the last three
diary entries:

```rust
let active_trip = fetch_active_trip(&state.pool, &traveler.id).await?;
let recent_diary = /* date, summary FROM diary_entries ORDER BY date DESC LIMIT 3 */;
```

These become the `trip_line` and `diary_line` context lines. When `traveler` is
not active they collapse to `No active trip` / `No recent diary entries`.

### 3.4 Skills, persona, context lines

```rust
let core_skill = load_core_skill();                       // web/skills/core-assistant.md

// Focus mode: the windows the user explicitly focused, intersected with the
// active set. Non-empty narrows the skills to those plugins for this turn.
let focused: BTreeSet<String> = body.desktop.as_ref()
    .map(|d| d.focused.iter().filter(|n| installed.contains(*n)).cloned().collect())
    .unwrap_or_default();
let focus_mode = !focused.is_empty();
let skill_scope = if focus_mode { &focused } else { &installed };

let skill = if tool_docs::full_wanted(&state.pool, &traveler.id).await {
    // `ai.tool_docs = full`: every doc whole, as before
    format!("{core_skill}\n\n---\n\n{}", state.plugins.skills_markdown_for(skill_scope))
} else if focus_mode {
    // core as an index, the focused plugins' docs whole
    format!("{}\n\n---\n\n{plugin_skill}\n\n{DOCS_LINE}", tool_docs::compact_core(&core_skill))
} else {
    compact_skill(state, &core_skill, skill_scope)   // the index (default)
};

let plugin_persona = state.plugins.persona_concat_for(&installed);
let persona = if plugin_persona.trim().is_empty() { "a helpful AI assistant".to_string() }
              else { plugin_persona };

let context_lines = state.plugins.context_lines_for(&installed);
```

- `load_core_skill` reads `web/skills/core-assistant.md` from disk at request
  time (so edits are picked up without a restart), falling back to
  `"Use JSON action blocks."`.
- `skills_markdown_for` concatenates each active plugin's `skills_md` fragment
  plus every active tool's `doc_fragment()`. It takes any set, which is what
  makes focus mode a one-argument change: with nothing focused the scope is the
  whole active set (unchanged behaviour), otherwise it is exactly the focused
  plugins — see [desktop.md § Focus mode](desktop.md#focus-mode).
- **The tool docs travel as an index** (`src/services/tool_docs.rs`). By
  default the `## Tools` block is not the whole docs but:
  - the core skill's rules (`## Tool call format`, `## Reply style`) whole;
  - one line per core tool section: its first sentence and its first example
    call (`Desktop control` lists one example per sub-tool);
  - per active plugin (`## Plugin tools`): its first sentence, a `When:` line
    (the first sentence of its "When to use" section plus its first "Do not"
    sentence), and one line per tool it owns: the example call, else the
    clause of the skill that documents it, else the bare name;
  - `DOCS_LINE`, which says the full docs arrive on first use and through
    `tool_docs`.

  The full docs reach the model on demand (§4.5): a plugin's on the first use
  of any of its tools, a core section on the first use of its tool, either one
  through `{"action":"tool_docs","params":{"name":"<tool or plugin>"}}`.
  Focused plugins keep their docs whole. The `ai.tool_docs` preference set to
  `full` restores the whole docs for that user. Measured on the agent prompt:
  core only 17.6K → 7.1K characters; with Notes, Tasks, Calendar, Calculator
  and Clock active 52.9K → 13.6K.
- `persona_concat_for` joins the active plugins' one-line persona fragments.
- `context_lines_for` collects active plugins' arbitrary `context` lines
  (e.g. an "Active trip" line) and is rendered as a `## Context` addition.

### 3.5 The full plugin catalog

`catalog` lists **every installed plugin** (active and inactive) with its
description/summary and active flag. It drives three blocks:

- `active_lines` / `inactive_lines` — for the `## Plugins` catalog block.
- `plugin_windows_block` — a `## Plugin windows` block that tells the model to
  call `show_plugin` only when the user asks to open, show or focus a window
  (never as a side effect of using a plugin's tools), and either documents the
  workspace tools or forbids them on a vertical screen.
- `plugins_hint` — a compact one-line catalog ("`traveler: Trip tracking;
  hello: Demo`", inactive plugins suffixed `(inactive)`) passed to the
  continuation prompt so the model can still activate/deactivate mid-loop.
  Each usable plugin also names its tools (`word: … [tools: doc_create,
  doc_edit, …]`, from `ToolRegistry::names_owned_by`; in focus mode only the
  focused plugins'): the continuation prompt carries no tool docs, and without
  the names a model past its first tool guesses them.

### 3.6 Desktop block

`desktop_state_block` (`src/api/agent.rs`) turns the client's `desktop` snapshot
into a `## Desktop (current layout)` section. On a vertical screen
(`workspaces_enabled == false`) it says the desktop is a single column and the
workspace tools do nothing. On a wide screen it lists `workspace N: windows…`
and the active workspace, and advises moving windows into existing workspaces
rather than creating empty ones. `plugin_windows_block` keeps `show_plugin`
("bring the window to the front") distinct from focus mode.

With `wearable: true` (the wearable face, `web/js/wearable.js`) the block is
`WEARABLE_BLOCK` (`src/services/agent_steps.rs`) instead: no window is ever
shown, so no `show_plugin`, `desktop_*` or workspace tools, `plugin_activate`
for an inactive plugin's tools, and one to three short spoken sentences. The
same block is appended to the continuation prompt (`AgentRunInput::wearable`),
the runner skips its "the window is not open" hint, and `workspaces_enabled`
is forced off so the workspace actions refuse.

### 3.7 Focus-mode block

`focus_state_line` always contributes one line to `## Context` —
`Focus mode: ON — the user has focused: files` or `Focus mode: OFF …` — so the
model never has to infer the state from the presence of a section (it used to
guess, and once answered "focus mode is off" while a window was focused).

When `focused` is non-empty, `focus_mode_block` additionally appends a
`## Focus mode (ON)` section naming the focused plugins and telling the model:
its tools are limited to them plus `web_search`; it must not call another
plugin's tools (nor a desktop action) even though they look like progress; and it
has no way to change the focus itself — only the user does. Its instructions are
therefore to ask, in one short sentence, for the user to focus the plugin the
request needs, and to suggest that only when it genuinely helps the work.

The same set rides in `AgentContext.focused`, and `execute_action` enforces it
(`focus_blocks_plugin` / `focus_blocks_core`):

- a plugin tool is checked where the registry has named its owner, so **the
  focused plugin's own tools always run** and another plugin's never do;
- core actions are checked against an explicit desktop list
  (`FOCUS_MODE_BLOCKED_CORE`); anything else fails open, and `web_search` plus the
  plugin lifecycle are never blocked;
- an invented tool name reaches its own "unknown action" error rather than being
  blamed on focus mode.

**Craft apps and their windows.** A Craft app installed by the store can expose its
own MCP server (its `<app>-cli mcp`), which the core adapts into tools owned by
that app (`photocraft_command_list`, …). The app's **window** is the boundary, and
it is enforced in code rather than in the prompt: `src/plugins/craft_mcp.rs` starts
a server for every Craft app the client reports open and stops the ones whose window
is closed, before the tool list is built — so an app the user is not working in has
no tool at all, and every app they *are* working in has its own. **Focus mode
narrows that to the focused apps**: with one or more windows focused, only they keep
a server, which is what concentrating on one activity — one app, or a few — means.
Opening an app mid-turn (`show_plugin`) starts its server and hands the model its
tools in the same conversation, and the prompt carries a `## Craft apps (open now)`
block naming them, so the model drives an app through its own tools instead of
scripting its command-line in the terminal.

What those tools act on is decided per app at turn start. When the page showing
an app exposes the vendor's documented page API (`window.<app>.request`), the
shell attaches it to the core's control-channel proxy (`plugins::craft_control`)
and the CLI is started with `--connect` — **live**: tool calls change the document
in the window the user sees. Each app's port has a random token, handed to the CLI
in the vendor's `<APP>_CONTROL_TOKEN` (`VECTORCRAFT_CONTROL_TOKEN`); the CLI's first
line, `{"method":"auth","params":{"token"}}`, is answered by the proxy and never
reaches the page, and a wrong token closes the connection. Since the 0.25 Craft
builds a CLI without the token exits before its first call. Otherwise the host runs `<app>-cli mcp` **headless**
(the automation roots it passes imply it): the tools edit the app's engine in that
process, *not* the window, which is the vendor's separate web build. For headless
apps the prompt tells the model to save or export the document and hand over the
path, and that unsaved work lives only inside the turn's process (the server is
stopped when the window closes or the focus changes). The
`## Craft apps (open now)` block names each open app's mode, so the model never
promises a change it cannot make; the detection is by plugin id, so an app
installed later lands in whichever mode its build supports.
(The vendor's desktop channel — `vectorcraft --control 7979` — is what the proxy
speaks on the app's behalf; the static web builds carry the page API instead.)

`tests/focus_mode_scope.rs` runs that against the real plugins (19 plugins, 331
tools) and dispatches for real. Two of these paths exist because of measured
failures: qwen3.5:4b reached for `show_plugin` on the unfocused plugin when only
the prompt asked it not to, and gemma4:31b-cloud — with a focused Word plugin —
was told "focus mode blocks Word" by a gate that had misread an invented tool
name (`word_create_document`; Word's real tools are `doc_create` / `doc_write`).

---

## 4. The run loop (`run_agent`)

`run_agent` (`src/services/agent_runner.rs`) is called identically by the JSON
and SSE handlers. Its inputs:

```rust
pub struct AgentRunInput {
    pub message: String,
    pub mode: String,
    pub lang: String,
    pub ai_name: String,
    pub system: String,          // the assembled planning system prompt
    pub plugins_hint: String,    // compact catalog for continuations
    pub history: Vec<(String, String)>,
    pub voice: bool,
    pub ctx: AgentContext,
    pub craft_open: BTreeSet<String>,  // Craft apps whose windows are open
    pub craft_home: String,            // home the app CLIs are scoped to
    pub approval: Option<ApprovalGate>, // terminal consent for this turn
}
```

Return value:

```rust
pub struct AgentRunResult {
    pub success: bool,           // always true on Ok
    pub reply: String,
    pub mode: String,
    pub artifacts: Vec<Value>,   // tagged with "plugin"
    pub actions_taken: Vec<ActionTaken>,
    pub navigation: Option<NavigationSession>,
    pub focus_plugin: Option<String>,
    pub steps: Vec<String>,      // full LLM-facing notes
    pub thinking: String,        // reasoning trace, joined; empty when off
    pub events: Vec<(String, String)>, // persisted approval/tool/media rows
    pub interrupted: bool,
}
```

### 4.1 Iteration skeleton

```rust
on_step(thinking_label());

for iteration in 0..MAX_TOOL_STEPS {
    if turn_stopped(&cancel) { interrupted = true; break; }

    let messages = if completed_steps.is_empty() && iteration == 0 {
        build_planning_messages(&input.system, &input.message)
    } else {
        build_continuation_messages(
            &input.ai_name, &input.lang, &input.mode, &input.message,
            &completed_steps, &input.plugins_hint, &input.history, input.voice,
        )
    };

    let size = messages_char_count(&messages);
    if size > 200_000 { tracing::warn!("Agent prompt very large …"); }

    let outcome = /* ai.chat_ex(messages, model, input.think), cancel-aware */;
    let response = outcome.content;
    // outcome.thinking (a thinking model's trace) is appended to the turn's
    // trace and handed to on_thinking; absent for every other model.

    let actions = parse_actions(&response);
    if actions.is_empty() {
        final_reply = strip_action_blocks(&response);
        // … fallbacks …
        break;
    }

    for (action, params) in actions { /* execute */ }

    if interrupted { break; }
}
```

Key behaviours:

- The **first** model call uses the full planning prompt (system + user). Every
  later call uses the slim continuation prompt.
- A plugin's skill is handed back as a step note, once per plugin per turn,
  when the step shows the model needs it: one of its tools ran, it was
  activated (also when it was **already** active — the model asks because it
  lacks the tools), its window was opened, or the model called a tool that does
  not exist under its name (`word_create_document`, `{"plugin":"word"}`). An
  unknown name that points at no plugin gets a note to use the listed names and
  not to search the disk. `tests/skills_contract.rs` checks that every plugin
  with tools hands over a skill naming all of them, and that its examples call
  real tools.
- Besides the taught `{"action", "params"}` JSON, `parse_actions` reads the
  markup forms models fall back to: DeepSeek DSML, `<invoke name="x">`, Hermes
  `<tool_call>{"name", "arguments"}</tool_call>` and the Qwen XML form
  `<function=x><parameter=k>v</parameter></function>` (Qwen4 on Strata, which
  leaves it as text because shiny declares no OpenAI `tools`). An
  `<invoke name="action">` whose parameters carry the tool name and its
  `params` is read as that tool.
  `strip_action_blocks` hides all of them from the chat.
- `MAX_TOOL_STEPS = 40` caps how many model round-trips one turn may take.
- A prompt over 200 000 characters logs a warning but still proceeds ("slim
  context" is a debugging aid, not a hard cap).
- `on_step` is the callback that powers SSE `step` events and the dock status
  line; `on_artifact` receives each saved, owner-tagged artifact for the SSE
  `artifact` event (the client adopts it and surfaces its window immediately);
  `on_thinking` carries the reasoning trace blocks (SSE `thinking`
  events) of each model call when thinking is on; `on_tool` receives each
  finished call's tool-card record (`services::tool_cards::card_record`:
  capped, credentials stripped) for the SSE `tool` event, and the same record
  is pushed to `events` as a `tool` row.

### 4.2 The cancellation-aware model call

```rust
let outcome = match &cancel {
    Some(handle) => tokio::select! {
        biased;
        _ = handle.cancelled() => { interrupted = true; break; }
        result = ai.chat_ex(messages, model, input.think) => result?,
    },
    None => ai.chat_ex(messages, model, input.think).await?,
};
```

`chat_ex` is the thinking-aware form of `chat`: it returns a `ChatOutcome`
(`content` + optional `thinking`), and the runner folds every trace block into
the turn's `thinking` while forwarding it to `on_thinking`.

A local model that keeps generating blocks the next question, so a stopped turn
must **abandon** the in-flight HTTP call, not merely ignore its answer.
`tokio::select!` with `biased` makes cancellation win immediately. The full
model output is logged (first 1200 chars) at `info` level so tool-call failures
are visible in `data/shiny.log`.

### 4.3 No actions = final reply

```rust
if actions.is_empty() {
    final_reply = strip_action_blocks(&response);
    if final_reply.is_empty() {
        let trimmed = response.trim();
        final_reply = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            "Done.".into()
        } else {
            trimmed.to_string()
        };
    }
    break;
}
```

A plain-language answer ends the turn. If the model emitted only malformed JSON,
the raw braces are stripped and a neutral `Done.` is used rather than leaking a
tool call into the chat. If the model returned an empty reply, the final fallback
(after the loop) is also `Done.` — unless the turn was interrupted.

### 4.4 Executing actions

Every tool call the model emitted is executed **in order** — multi-step intents
("close all plugins", "create then fill a document") run sequentially rather
than silently dropping everything after the first action.

```rust
for (action, params) in actions {
    if turn_stopped(&cancel) { interrupted = true; break; }

    // Workspaces do not exist on a vertical screen.
    if action.starts_with("workspace_") && !input.ctx.workspaces_enabled {
        on_step("Workspaces are unavailable on this screen");
        continue;
    }

    on_step(&ui_step_label(state, &action));       // e.g. "Searching the web…"

    match execute_action(state, traveler, &input.ctx, &action, &params).await {
        Ok(outcome) => { /* see 4.5 */ }
        Err(e) => {
            actions_taken.push(ActionTaken { action: action.clone(), result: "error".into(), data: None });
            completed_steps.push(describe_tool_step(&action, "error", &json!({ "error": e.to_string() })));
            on_step(failed_label_for_action(&action));
        }
    }
}

if interrupted { break; }
```

The stop is re-checked **between actions**, so a slow tool (a download, a model
call of its own) does not force the stop to wait for the whole batch.

The workspace guard fires before dispatch and emits an explicit step. On a
phone-like screen the core refuses `workspace_*` rather than claiming a
workspace was created. (The tool implementations also guard: all four of
`workspace_create`, `workspace_remove`, `workspace_switch` and `workspace_move`
return `result: "unavailable"`; the pre-check avoids even that.)

Targets are normalised in `agent_tools.rs` before they reach the frontend:
`workspace_switch` takes a 1-based number, `"next"` or `"prev"` (missing →
`"next"`) and refuses anything else with a `BadRequest` naming the valid values;
`workspace_move` takes a 1-based number or `"new"`, and a missing or
unrecognised target becomes `"new"`.

### 4.5 Handling a successful outcome

For each `ActionOutcome` the runner:

1. **Records the action** in `actions_taken`, always with the full `data` payload
   so the frontend can act on it (open a specific email/document, focus an item).
2. **Extracts navigation** — `navigate_to` + `result == "ok"` deserialises
   `data.navigator` into `NavigationSession` (`src/services/navigation.rs`,
   `crates/shiny-plugin-sdk/src/navigation.rs`).
3. **Extracts focus** — `show_plugin` + `result == "ok"` sets
   `focus_plugin = data.plugin`.
4. **Saves artifacts** — `outcome.artifact` plus `outcome.extra_artifacts` are
   autosaved via `artifacts::save_artifact`, owner-tagged. Failures are logged
   (`Failed to autosave artifact`) and never fail the turn.
5. **Tags the response payload** — each artifact value gets a `"plugin"` key
   so the UI can group surfaces by plugin without refetching.
6. **Streams the artifact mid-turn** — `on_artifact` emits the same tagged value
   as an SSE `artifact` event. The UI adopts it (no second save) and renders its
   window, so a plugin window a tool just opened exists before the next tool
   call in the same turn. The final `done.artifacts` still carries every card.
7. **Builds the LLM note** with `describe_tool_step`.
8. **Injects plugin skills** — the first time a plugin's tool is used in a run
   (`injected_skills`), its `skills_for(owner)` docs are appended to the step
   note so the model "remembers" the plugin's tools in the slim continuation
   prompt. This is why a `calc_create` can be followed by a `calc_write` that
   actually fills the sheet.
9. **Injects activation skills** — after a successful `plugin_activate` that
   was not already active, the plugin's skills are appended so its tools are
   usable immediately in the same conversation. A `tool_docs` call naming a
   plugin (or one of its tools) is handed the same docs.
10. **Injects core sections** — with the index prompt (the default), the first
    use of a core tool in a run appends its full section of
    `web/skills/core-assistant.md` (`tool_docs::core_section`): the download
    rules of `generate_image` arrive when the model first renders an image. A
    `tool_docs` call naming a core tool returns that section as its result.
11. **Pushes the note** into `completed_steps` and emits the short human "done"
    line with `ui_done_label`.

```rust
let mut note = describe_tool_step(&outcome.action, &outcome.result, &outcome.data);
if let Some(owner) = &outcome.owner {
    if owner != "core" && injected_skills.insert(owner.clone()) {
        let skills = state.plugins.skills_for(owner);
        if !skills.trim().is_empty() { note.push_str(&format!("\n\nPlugin '{owner}' tools:\n{skills}")); }
    }
}
completed_steps.push(note.clone());
on_step(&ui_done_label(state, &outcome.action, &outcome.result, &outcome.data));
```

### 4.6 Terminal command approval

`terminal_exec` is a plugin tool, but its consent lives in the core **before**
dispatch, so it cannot be sidestepped by an alias or a namespaced tool name
(`terminal`, `shell`, `run_command`, `terminal.terminal_exec` all resolve through
the registry to the canonical tool). The gate reads the command the same way
the tool does (`command`, else `cmd`) and then hands the tool exactly the
string that was shown, so the two can never disagree about what runs.

The same approval gate (step 2 below, not the shell guard) also covers the
tools that change the user's files or send something in their name:
`file_write`, `file_move`, `file_delete`, `mail_send` and
`mail_save_attachment` (`describe_gated` in `agent_runner.rs`). Their card
shows a one-line account of the call instead of a command, and "allow for
this chat" covers them like it covers commands.

**Spoken turns.** A voice turn (speech in, speech out) has no card to show,
so consent is spoken too. When a gated call comes up, the gate answers
`Authorization::AskAloud`: the call is parked with its exact parameters
(`ApprovalRegistry::park_voice_ask`, one per conversation, two minutes) and
the model is told to ask the user aloud. If the **next spoken message** in
that conversation is a plain yes (`approval::spoken_answer`: a short
utterance that starts with an agreement, in the common languages), the stored
call runs first in that turn, before the model says anything; a no, or
anything else, drops it. A typed message never answers a spoken question, and
the text chat keeps its card. The shell guard and the remote-terminal rule
still apply to a call approved this way.

A turn from a remote client without `remote.allow_terminal` is refused
`terminal_exec` outright (`AgentRunInput::remote_shell_blocked`).

For every gated action, `run_agent` does, in order:

1. **Hard-coded guard** — `services::terminal_guard::block_reason(command)`
   refuses commands that destroy the system: removing `/` or a system directory,
   raw writes to a disk device, `mkfs`/partitioning, power-off/reboot, fork
   bombs, overwriting `/etc/passwd` / `/etc/sudoers`. The outcome is
   `result: "blocked"`, the step line is `step.commandBlocked`, and the model is
   told nothing ran. This runs even in a chat where commands are allowed
   automatically: no consent can undo it. Deleting ordinary files and folders is
   *not* blocked — that is what the per-command approval is for.
2. **Approval gate** — `services::approval::ApprovalGate::authorize` asks the
   chat. Unless the conversation has `terminal_auto_approve = 1`, the gate emits
   an `approval` SSE event `{request_id, action, command}` and parks on a one-shot
   channel. The client answers `<POST /api/agent/approve>` with `allow`, `deny`
   or `allow_chat`; `allow_chat` also writes the consent to the conversation so
   every later command in that same chat runs without a prompt (other chats still
   ask). A deny produces `result: "denied"` / `step.commandDenied`. A transport
   that cannot render the prompt (the one-shot JSON endpoint; a voice turn before
   the text chat opens) yields `step.commandNeedsApproval` instead of running
   the command.
3. Only then does the normal step line and `execute_action` run.

The gate is cancellation-aware: stopping the turn, closing the chat or losing
the SSE consumer resolves the pending request as denied, so the loop can never
park forever on an answer nobody can give. The request registry checks the
traveler that started the turn, so another account cannot answer it.

**Connection budget.** The prompt arrives on the turn's SSE stream, but
answering it is a new `POST`. Chromium allows six HTTP/1.1 connections per
origin. Once every slot is held by a stream, the approval POST (like any other
request) queues forever: the card looks frozen and the turn never resumes. The
budget stays open because the page's own live streams (HUD panels, Craft
control) share one connection (`web/js/eventBus.js`), so a turn needs at most
that one, the Terminal window's stream and the turn itself. The client also
cancels the agent-stream reader as soon as the turn ends, and the stream
handler drops its disconnect watcher's sender when the turn ends, so the SSE
response really closes. See `web/js/agent.js` and `web/js/eventBus.js`.

Every prompt is recorded with its outcome as an `approval` row
(`{action, command, decision}`) between the user message and the reply, and each
successful `generate_image` / `generate_song` outcome becomes a `media` row
(`{kind, url, file, path, title?}`). The reply's generated-media markdown is
stripped (`services::media::strip_generated_media`) and the picture/track is
rendered from the row, so a reopened chat shows the command block with its
green-check / red-cross and the media exactly once. See
[chat § Tables](chat.md#tables).

### 4.7 Questions, plans and choices

Three core actions put a card in front of the user and wait
(`src/services/plugin_dev/dialog.rs`, on the round trip in
`src/services/ask.rs`). The loop runs them **before** the tool registry, so a
plugin cannot claim their names; a looser alias (`plan`, `question`) yields to
a plugin tool that really has that name.

| Action | Card | Result the model reads |
|---|---|---|
| `ask_user` `{question, options?, allow_text?}` | `question` | the user's answer |
| `plan_propose` `{title?, summary?, steps}` | `plan` | `approved`, `changes` with the remark, or `cancelled` |
| `plugin_dev_start` `{}` | `choice`: Python / Rust | the language of this chat and what it still needs |

1. The action emits an `ask` SSE event through the turn's `AskGate` and parks
   on a one-shot channel; `POST /api/agent/answer` resolves it. A stop, or a
   closed stream, abandons it. Only the turn's own account answers.
2. The card and its answer are stored as an `ask` row; the call gets no tool
   card of its own.
3. A turn that cannot show a card (`ask_cards` absent) does not park. A spoken
   turn is told to ask aloud and stop; any other turn to ask in its reply.

What a conversation decided is kept in `chat_agent_state`
(`plugin_dev/state.rs`) and enforced in code, not left to the prompt:

- **A plan** is stored when proposed. On its card only the `approve` option
  approves it: text sent without it is a request for changes. When the turn
  ended without an answer (a plan read aloud, a card nobody answered),
  `prepare_agent` reads the user's next message with the strict rule a spoken
  consent uses: a plain yes approves, a plain no cancels, anything else is
  their remark. That is settled before the model reads the message.
- **The language** plugins are built in is the user's choice, made once per
  conversation: `plugin_dev_start` ignores a language the model passes, a chat
  that has one keeps it, and asking again shows no card. Asked aloud, it is
  set only by a short message that names exactly one language.
- `plugin_dev_start` is refused for a remote client, like installing a plugin.

`state::prompt_block` adds a `## This chat's work` section to the system
prompt and to the continuation prompt: the chat's language and what the
machine lacks for it, the plan and where it stands (its steps only once it is
approved or sent back). A conversation with neither gets no section.

The choice card's options come from `Language::readiness()`: Python needs the
interpreter; Rust needs `cargo` and `rustc` (also looked for in
`~/.cargo/bin`), a C linker, the system SQLite's development files and the
plugin SDK bundle (`SHINY_PLUGIN_SDK_DIR`, then
`/usr/share/shiny/plugin-sdk`, then a source checkout). An option that lacks
something lists what is missing: when it can be installed (the Rust compiler,
the C linker) choosing the option installs it first, otherwise the option
cannot be picked.

The builder's commands are split in modules (`plugin_dev/mod.rs`): `entry`
(`plugin_dev_start`, the only one a chat knows before a language is chosen),
`common`, and one per language. The loop hands them to
`plugin_dev::commands::run`, which refuses a command of a module the
conversation does not have, refuses everything for a remote client, and lets
nothing be created, written, built, packed or installed until the chat's plan
is approved. `plugin_dev_install` also passes the approval gate of §4.6. A
conversation with a language gets the builder's docs for that language in its
prompt, the same docs once in the continuation prompt when the turn first
uses the builder, and 160 steps per turn instead of 40. See
[the plugin builder](../plugins/builder.md).

### 4.8 Final fallbacks

After the loop:

```rust
if final_reply.is_empty() && !interrupted {
    final_reply = "Done.".into();
}
```

- A stopped turn keeps an **empty** reply so the caller records "no reply was
  produced" rather than a fake `Done.`.
- `focus_plugin` is set only by an explicit `show_plugin`. Activating a plugin
  or calling an ordinary tool does not open a window; a tool whose result is
  itself a window surface (browser page, video, radio player) still surfaces it
  through its artifact, as the plugin's own contract documents.

---

## 5. Prompt shapes and step notes

All of these live in `src/services/agent_steps.rs`.

### 5.1 One conversation per chat

```rust
pub fn build_planning_messages(
    full_system: &str,
    history: &[(String, String)],
    context: &str,
    user_message: &str,
) -> Vec<(String, String)>
```

A turn is sent as the conversation it is: the system prompt, the earlier turns
as user and assistant messages, then the new message. Each step of the tool
loop appends to that same list: the model's answer as an `assistant` message,
then its `[Done]` notes as `user` messages. There is no separate continuation
prompt: the step after a tool is the same request with a few messages more.
`alternating` joins neighbours of the same role before a request goes out
(Gemma's and Mistral's templates refuse two user messages in a row), and a
list that only grows keeps its prefix when joined.

The system prompt holds only what stays the same from turn to turn: persona,
rules, tool docs, the plugin catalog, family rules and the closing reply
language. What changes each turn rides with the newest message, as a
`## Context` section before `## The user's message`: the date, time and time
zone, focus state, location, trip, diary, plugin context lines, the
correction note, the chat's work state, open plugin windows, Craft apps, the
focus block, the desktop, and a last "Reply in {language}." line.

**Why.** A server that keeps the previous request cached (Strata, llama.cpp,
vLLM, the prefix caches of DeepSeek and OpenAI) reads only what was added. On
the Radeon 5500M with Strata the step after a tool read 40 tokens in 0.9 s,
where its own short prompt had read 2,000 in 15 s, and the seven-turn
benchmark went from 359 s to 220 s.

**The transcript** (`src/services/agent_transcript.rs`). The history rebuilt
from the database is not what was sent: the stored user message has no
context section, and tool calls and `[Done]` notes are not stored. So the last
messages a turn sent are kept per chat in the `agent_transcripts` table
(migration 017), with the final answer and a SHA-256 of the system prompt,
and the next turn sends them again word for word, also after a restart (with
DeepSeek's cache, or a Strata that kept running, the first turn after an
update reads only the new message). They are used only when the system prompt
is the same (no plugin switched on or off) and the chat's last two rows are
the message and reply they ended with; past 32,000 characters or on any
mismatch the row is dropped and the turn starts from the history window
instead. Deleting a chat deletes its row. The window (`chat_memory::recent_history_window`)
holds at most 40 messages and moves its start 20 at a time, so its beginning
changes once every 20 messages rather than on every turn. A stored `system`
note goes in as a `[Note]` on the user side.

`today_line()` names the zone (`America/New_York, UTC-05:00`, from `TZ` or the
`/etc/localtime` link): without it a model guessed the user's zone from their
language and got the time in Tokyo wrong by six hours.

### 5.2 Steps after a tool

- Completed steps are appended as `("user", "[Done] {note}")` messages after
  the model's own call.
- The voice, document-confirmation and correction rules are in the system
  prompt and the turn's context, so they hold for every step.
- A plugin's full docs arrive in the `[Done]` note of its first use (§4.5); on
  Strata that note is the one big read of such a step (about 1,500 tokens).

### 5.3 `describe_tool_step`

`describe_tool_step(action, result, data) -> String` builds the **full**,
LLM-facing note for a completed step. Rules:

- `result == "error"` → `"{action} failed: {error|message|unknown error}"`.
- any other non-`"ok"` result → `"{action}: {result}"`.
- known core actions get a structured, readable summary.

Known cores (selected):

| Action | Note |
|---|---|
| `plan_trip` | `Planned trip to {dest} — {n} guides ({km} km drive)` |
| `navigate_to` | `Navigating to {dest}` |
| `list_trips` | `Listed {n} trip(s)` |
| `web_search` | `Web search completed: {summary}` plus up to 4 `- title: snippet` lines |
| `youtube_search` | `YouTube results` plus up to 4 `- title — channel` lines |
| `calc_read` | Spreadsheet title + sorted `A1: value` lines |
| `calc_write` | `Wrote {n} cells to "{title}"` |
| `mail_read` | `Email from {from} ({date}): {subject}` + body + attachments |
| `mail_list` / `mail_search` | `- id=… | subject | from | date` lines |
| `doc_read` | `Document "{title}" (id=…): …` |
| `doc_create`/`doc_write`/`doc_edit`/`doc_append` | `{action} document "{title}" (id=…)` |
| `slide_read`, `studio_get` (and friends) | title + id + payload |
| `plugin_activate`/`plugin_deactivate` | activated / already active / error |
| `list_plugins` | `Plugins:` + `name (active\|inactive) — description` |
| `tool_docs` | `Full docs of <name>:` + the core section, or `Full docs of plugin <name> follow.` (the runner appends them) |
| `show_plugin` | `Showing {name}` |
| `generate_image` | falls through to the JSON payload (`url`, `path`, `seconds`, `hint`) — the model embeds the picture from `url` |
| `generate_song` | falls through to the JSON payload (`url`, `path`, `duration_secs`, `hint`) — the model links the track from `url`, and the chat lifts it into a player |
| `show_artifact`/`update_artifact` | `Updated {title}` |

Unknown/plugin actions fall through to:
`"{action} complete: {serialized data}"` (or `"{action} complete"` when the data
is `{}`). This hands the **full** payload to the model so nothing is lost.

Helpers: `workspace_display_number` (0-based data → 1-based UI) and
`cell_ref_order` (A1, B1, … A2, B2 sorting for `calc_read`).

### 5.4 Voice and long-form blocks

- `voice_style_block(true)` (planning only) bans all markdown, lists, headings,
  tables, code blocks and emoji, and asks for short spoken sentences.
- `LONG_FORM_BLOCK` is a `const &str` included in **both** voice and text modes:
  write the complete deliverable inside the tool call; never stub or outline;
  invent sensible structure rather than asking; keep adding sections across
  tool calls; confirm in ≤2 sentences and never restate the document.

---

## 6. Stop, cancel and interruption

The frontend generates a `turn_id` per request. On `/api/agent` the runner
registers it in the `TurnRegistry` (`src/services/agent_cancel.rs`) and holds a
cancellation handle for the duration.

- `POST /api/agent/stop { turn_id, conversation_id? }` calls
  `TurnRegistry::cancel`. The outcome is `Cancelled` (the live turn was
  aborted), `Annotate` (the turn already finished — e.g. the user stopped while
  reading/hearing it) or neither (unknown/already annotated).
- A live cancellation drops the in-flight model call instead of letting it
  finish; the partial answer is kept.
- Either path writes the invisible `system` note
  (`chat_memory::INTERRUPTED_NOTE`) so the next request knows the reply was cut
  short. See [chat](chat.md#the-stopped-turn-note).
- The response reports `{ cancelled, annotated }`, and the turn response carries
  `interrupted: true` when it was stopped.

`voice:barge-in` (see [voice](voice.md#barge-in)) is what triggers this from the
microphone.

## 7. Artifacts, notifications & navigation

- A tool may attach an **artifact** (`with_artifact` / `with_extra_artifacts`);
  the runner collects them per turn and the UI renders them in the owning
  plugin's window/dock. Saved artifacts are tagged with the plugin name.
- `with_notification` puts a GNOME-style banner in
  `data["notification"]`; the frontend renders it with no ABI change.
- `with_navigation` attaches a `NavigationSession` that the navigator HUD
  consumes.

## 8. Providers & models

`AppState::resolve_ai(traveler_id)` returns the user's provider — the shared
Ollama client by default, or an OpenAI-compatible client when configured in the
user's Assistant settings (`src/services/ai.rs`, `ollama.rs`, `openai.rs`). A
per-request `ollama_model` overrides the persisted model for Ollama; the OpenAI
client bakes its model in. `GET /api/ai/models` lists the resolved provider's
models; `GET /api/ollama/models` reads Ollama's `/api/tags`.

**Thinking.** `AiClient::chat_ex` carries the reasoning switch and returns
the reply plus its reasoning trace. On Ollama it is the `think` field;
`AiClient::thinking_support` reads the model's capability from Ollama's
`/api/show` (cached per model in the SDK client), and a `Some(true)` the model
cannot honour is downgraded to the model default, so the request never fails on
it. On an OpenAI-compatible endpoint (`OpenAiClient::chat_opts`) `Some(false)`
sends `reasoning_effort: "none"` and `chat_template_kwargs: {"enable_thinking":
false}`, and a level (`ChatOptions::effort`, from `ThinkChoice`) sends
`reasoning_effort: "low" | "medium" | "high"`; an endpoint that answers 400 or 422 is asked again without them and is
never sent them again in this process. The trace is read from
`reasoning_content` or `reasoning`. Servers such as Strata reason at `high`
unless told otherwise: on the Radeon 5500M that cost 8 to 23 s a call. `GET
/api/ai/thinking` reports `supported: true` for every OpenAI-compatible model
and gates the chat's brain button and the voice-bar menu entry for Ollama.

**Local model.** An endpoint at `127.0.0.1:8092` is LiteAura's own Strata
(see [Local model](local-ai.md)): the client starts its server before the
request when it is down, and waits up to 15 minutes while the model loads.

**Side calls.** `AiClient::chat_quick` asks without reasoning and with a token
cap (OpenAI-compatible; Ollama gets `think: false` when the model can think).
The chat title uses it: two to four words in the message's language, at most
16 tokens. With reasoning a 3-word title took 10 to 25 s on a local model and
held the GPU while the user typed the next message.

## 9. Skills markdown assembly

The `## Tools` block is the concatenation of:

1. `web/skills/core-assistant.md` (always-on core tools),
2. each active plugin's `skills_md` (set with `builder.skills(...)`),
3. every registered tool's `doc_fragment()`, deduplicated by tool name.

In **focus mode** (the user focused plugin windows) 2 and 3 shrink to the focused
plugins — see [desktop.md § Focus mode](desktop.md#focus-mode).

A tool that returns no `doc_fragment` stays hidden. Deactivated plugins
contribute nothing (no persona, skills or context lines).

## 10. Source map

| Path | Role |
|---|---|
| [`src/services/agent_runner.rs`](../../src/services/agent_runner.rs) | The turn loop, parsing, dispatch, continuation. |
| [`src/services/agent_steps.rs`](../../src/services/agent_steps.rs) | Continuation prompt, `describe_tool_step`, voice/long-form blocks. |
| [`src/services/agent_tools.rs`](../../src/services/agent_tools.rs) | Core built-in actions, `AgentContext`, active-trip fetch. |
| [`src/services/agent_cancel.rs`](../../src/services/agent_cancel.rs) | `TurnRegistry` / stop semantics. |
| [`src/services/approval.rs`](../../src/services/approval.rs) | Pending allow/deny requests and per-chat consent. |
| [`src/services/terminal_guard.rs`](../../src/services/terminal_guard.rs) | Hard-coded refusal of system-destroying commands. |
| [`src/services/ai.rs`](../../src/services/ai.rs) | Provider resolution; `chat_ex` (answer + reasoning trace) and `thinking_support`. |
| [`src/api/agent.rs`](../../src/api/agent.rs) | System-prompt assembly, JSON/SSE handlers, stop. |
| [`src/plugins/registry.rs`](../../src/plugins/registry.rs) | Tool dispatch + activation gate. |
| [`crates/shiny-plugin-sdk/src/tools.rs`](../../crates/shiny-plugin-sdk/src/tools.rs) | `parse_actions`, `strip_action_blocks`, `bridged`. |
| [`web/skills/core-assistant.md`](../../web/skills/core-assistant.md) | Core tool docs. |
| [`web/js/agent.js`](../../web/js/agent.js) | Frontend turn driver, barge-in, stop. |

Related: [chat](chat.md) · [voice](voice.md) · [API chat & agent](../api/chat-agent.md).
