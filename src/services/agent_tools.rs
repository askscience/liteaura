use serde_json::{json, Value};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::api::AppState;
use crate::errors::AppError;
use crate::models::{Traveler, Trip};
use crate::services::artifacts::{self, Artifact};

// `AgentContext` now lives in the SDK so plugins can receive the same type.
// Re-export keeps existing call sites (`crate::services::agent_tools::AgentContext`)
// in the binary working.
pub use shiny_plugin_sdk::context::AgentContext;

#[derive(Debug, Clone)]
pub struct ActionOutcome {
    pub action: String,
    pub result: String,
    pub data: Value,
    pub artifact: Option<Artifact>,
    pub extra_artifacts: Vec<Artifact>,
    /// Plugin that produced this outcome ("" / None = core). Used to tag
    /// saved artifacts so the UI can group surfaces by plugin.
    pub owner: Option<String>,
}

/// Dispatch an LLM-emitted action. Core is a simple AI assistant: the only
/// built-in tool is `web_search`. Everything else (trips, GPS, maps, diary,
/// navigation, artifact cards) is contributed by plugins — the traveler
/// plugin owns that domain.
pub async fn execute_action(
    state: &AppState,
    traveler: &Traveler,
    ctx: &AgentContext,
    action: &str,
    params: &Value,
) -> Result<ActionOutcome, AppError> {
    let mut action_key = normalize_action_name(action);

    // The model occasionally namespaces tool names ("word.doc_write",
    // "radio.radio_stop"): when the raw key isn't registered, retry with the
    // segment after the first dot — it usually matches a real tool name.
    if !state.plugins.tools().has(&action_key) {
        if let Some((_, rest)) = action_key.split_once('.') {
            let candidate = normalize_action_name(rest);
            if state.plugins.tools().has(&candidate) {
                action_key = candidate;
            }
        }
    }

    // Focus mode: desktop actions are refused while a window is focused, because
    // they act on the desktop rather than on the plugin the user is working with.
    // Two rules keep this from becoming a trap:
    //   • only REAL core actions are checked — a tool name the model invented
    //     must reach its own "unknown action" error, not be blamed on focus mode;
    //   • web search and the plugin lifecycle stay available (see the list).
    if focus_blocks_core(ctx, &action_key) {
        return Ok(focus_core_refusal(ctx, &action_key));
    }

    // A child's account: tools that act on the system are never available.
    if crate::services::family::CHILD_BLOCKED_TOOLS.contains(&action_key.as_str())
        && crate::services::family::global().is_child()
    {
        return Ok(ActionOutcome {
            action: action_key.clone(),
            result: "unavailable".into(),
            data: json!({ "error": format!(
                "'{action_key}' is not available on a child's account (family settings). \
                 Say so kindly in one short sentence and offer something else."
            ), "family": true }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        });
    }

    // A child's account: a milestone the assistant saw (quiz done, a plant or
    // an animal named from a photo), for the trophies. Unknown elsewhere.
    if action_key == "family_milestone" && crate::services::family::global().is_child() {
        let what = param_str(params, "what").unwrap_or_default();
        let trophies = crate::services::family::milestone(&what).await;
        return Ok(ActionOutcome {
            action: action_key.clone(),
            result: if trophies.is_some() { "ok".into() } else { "unavailable".into() },
            data: json!({ "trophies": trophies.unwrap_or_default() }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        });
    }

    // Plugin registry takes priority — if a plugin claimed this action key,
    // dispatch to its `Tool::invoke`. The registry itself consults the per-user
    // activation set, so deactivated plugins refuse here.
    if state.plugins.tools().has(&action_key) {
        let owner = state.plugins.tools().owner_of(&action_key);
        // Only a plugin that is not focused is refused — the focused plugins' own
        // tools are exactly what focus mode is FOR. Checked here, where the owner
        // is a real plugin name, so no invented tool name can be misread.
        if focus_blocks_plugin(ctx, &owner) {
            return Ok(focus_plugin_refusal(ctx, &owner));
        }
        let plugin_ctx = state.plugin_ctx();
        let os_home = state.os_identity_for(traveler).map(|u| u.home);
        let outcome = state
            .plugins
            .tools()
            .invoke(
                &action_key,
                &plugin_ctx,
                &traveler.id,
                &traveler.id,
                params,
                ctx,
                os_home.as_deref(),
            )
            .await?;
        return Ok(ActionOutcome {
            action: outcome.action,
            result: outcome.result,
            data: outcome.data,
            artifact: outcome.artifact,
            extra_artifacts: outcome.extra_artifacts,
            owner: if owner.is_empty() { None } else { Some(owner) },
        });
    }

    // No plugin claimed the verb. If it belongs to the traveler domain, refuse
    // with a clear message (plugin uninstalled, or deactivated for this user).
    let is_traveler_verb = matches!(action_key.as_str(),
        "create_trip" | "list_trips" | "get_trip" | "get_active_trip" | "start_trip"
        | "end_trip" | "trip_stats" | "submit_location" | "list_locations"
        | "trip_route" | "map_search" | "map_reverse" | "map_route"
        | "navigate_to" | "map_poi" | "list_diary" | "get_diary"
        | "search_diary" | "generate_diary" | "plan_trip"
        | "show_artifact" | "update_artifact"
    );
    if is_traveler_verb {
        return Ok(ActionOutcome {
            action: action_key.clone(),
            result: "error".into(),
            data: json!({ "error": "plugin 'traveler' is deactivated for this user" }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        });
    }

    let traveler_active = state
        .plugins
        .session_active_plugin_enabled(&traveler.id, "traveler")
        .await;

    let outcome = match action_key.as_str() {
        // Surface a plugin's window (tile or full screen, per user preference).
        // The frontend receives `focus_plugin` in the agent response.
        "show_plugin" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            let installed = state.plugins.list().iter().any(|m| m.name == name);
            if installed && state.plugins.session_active_plugin_enabled(&traveler.id, &name).await {
                ActionOutcome {
                    action: action_key.clone(),
                    result: "ok".into(),
                    data: json!({ "plugin": name }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            } else if !installed {
                ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({ "error": format!("plugin '{name}' is not installed") }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            } else {
                // "Show me Word" means open it: an installed plugin that is not
                // active this session is activated rather than refused (the
                // model would otherwise answer "it is open" over the error).
                state.plugins.set_enabled_for(&traveler.id, &name, true).await?;
                ActionOutcome {
                    action: action_key.clone(),
                    result: "ok".into(),
                    data: json!({ "plugin": name, "activated": true }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            }
        }
        // Activate a plugin for this user so its tools become available.
        "plugin_activate" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            let installed = state.plugins.list().iter().any(|m| m.name == name);
            if !installed {
                ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({ "error": format!("plugin '{name}' is not installed") }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            } else {
                let already = state.plugins.is_enabled_for(&traveler.id, &name).await;
                state.plugins.set_enabled_for(&traveler.id, &name, true).await?;
                ActionOutcome {
                    action: action_key.clone(),
                    result: "ok".into(),
                    data: json!({ "plugin": name, "enabled": true, "already": already }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            }
        }
        // Deactivate a plugin for this user — its tools stop working.
        "plugin_deactivate" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            let installed = state.plugins.list().iter().any(|m| m.name == name);
            if !installed {
                ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({ "error": format!("plugin '{name}' is not installed") }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            } else {
                let already = !state.plugins.is_enabled_for(&traveler.id, &name).await;
                state.plugins.deactivate_for(&traveler.id, &name).await?;
                state.craft_mcp.stop_app(&state.plugins, &name).await;
                ActionOutcome {
                    action: action_key.clone(),
                    result: "ok".into(),
                    data: json!({ "plugin": name, "enabled": false, "already": already }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: None,
                }
            }
        }
        // Deactivate every session-active plugin in one call — "close all
        // plugins". Deterministic: doesn't depend on the model looping through
        // the catalog one window at a time.
        "plugin_deactivate_all" => {
            let active = state.plugins.session_active_set(&traveler.id).await;
            let mut deactivated: Vec<String> = Vec::new();
            for name in &active {
                state.plugins.deactivate_for(&traveler.id, name).await?;
                state.craft_mcp.stop_app(&state.plugins, name).await;
                deactivated.push(name.clone());
            }
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "deactivated": deactivated }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        // Every installed plugin with its activation status — lets the model
        // re-check the catalog mid-conversation (e.g. after activating).
        "list_plugins" => {
            let plugins: Vec<Value> = {
                let mut out = Vec::new();
                for m in state.plugins.list() {
                    let active = state
                        .plugins
                        .session_active_plugin_enabled(&traveler.id, &m.name)
                        .await;
                    out.push(json!({
                        "name": m.name,
                        "active": active,
                        "description": m.description.clone().or_else(|| m.summary.clone()).unwrap_or_default(),
                    }));
                }
                out
            };
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "plugins": plugins }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        // The full docs of a tool or plugin, when the prompt's index is not
        // enough. A plugin's docs are handed over by the runner, like after
        // its first use; a core section comes back here.
        "tool_docs" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "tool"))
                .or_else(|| param_str(params, "plugin"))
                .unwrap_or_default();
            let name = name.trim().to_string();
            let tools = state.plugins.tools();
            let owner = state
                .plugins
                .list()
                .iter()
                .find(|m| m.name == name)
                .map(|m| m.name.clone())
                .or_else(|| Some(tools.owner_of(&name)))
                .filter(|o| !o.is_empty() && o != "core");
            let data = if let Some(plugin) = owner {
                json!({ "plugin": plugin })
            } else if let Some(section) =
                crate::services::tool_docs::core_section(&crate::api::agent::load_core_skill(), &name)
            {
                json!({ "name": name, "docs": section })
            } else if let Some(lines) = crate::services::plugin_dev::command_docs(&name) {
                // A plugin builder command: its lines from the builder's skill.
                json!({ "name": name, "docs": lines })
            } else {
                json!({ "error": format!("no tool or plugin named '{name}'") })
            };
            let ok = data.get("error").is_none();
            ActionOutcome {
                action: action_key.clone(),
                result: if ok { "ok" } else { "error" }.into(),
                data,
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        // ── Desktop control (Hyprland-style window/workspace management) ──
        // These are relay tools: the desktop state lives in the browser per
        // traveler. The server validates the plugin name and passes the intent
        // back through `actions_taken` so the frontend desktop manager applies
        // it — the same path `show_plugin` uses for `focus_plugin`.
        "desktop_fullscreen" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            if let Some(err) = active_plugin_error(state, &traveler.id, &name, &action_key).await {
                return Ok(err);
            }
            let on = params.get("on").and_then(|v| v.as_bool()).unwrap_or(true);
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "plugin": name, "fullscreen": on }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        "desktop_focus" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            if let Some(err) = active_plugin_error(state, &traveler.id, &name, &action_key).await {
                return Ok(err);
            }
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "plugin": name }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        // Refused on a vertical, phone-like screen (see AgentContext): the
        // frontend has no workspaces there and drops these events, so an "ok"
        // would make the model report a change that never happened.
        "workspace_create" | "workspace_remove" | "workspace_switch" | "workspace_move"
            if !ctx.workspaces_enabled =>
        {
            workspaces_unavailable(&action_key)
        }
        "workspace_create" => ActionOutcome {
            action: action_key.clone(),
            result: "ok".into(),
            data: json!({ "created": true }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        },
        "workspace_remove" => ActionOutcome {
            action: action_key.clone(),
            result: "ok".into(),
            data: json!({ "removed": true }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        },
        "workspace_switch" => {
            let to = match params.get("to") {
                Some(v) => workspace_switch_target(v)?,
                None => "next".to_string(),
            };
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "workspace": to }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        "workspace_move" => {
            let name = param_str(params, "name")
                .or_else(|| param_str(params, "plugin"))
                .ok_or_else(|| AppError::BadRequest("name required".into()))?;
            if let Some(err) = active_plugin_error(state, &traveler.id, &name, &action_key).await {
                return Ok(err);
            }
            // `to` accepts a 1-based number, a numeric string, or "new" to
            // spin up a fresh workspace. Missing/unknown targets default to
            // "new" so "move X to a new workspace" works in a single call.
            let to = params
                .get("to")
                .map(workspace_move_target)
                .unwrap_or_else(|| "new".to_string());
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "plugin": name, "workspace": to }),
                artifact: None,
                extra_artifacts: vec![],
                owner: None,
            }
        }
        "web_search" => {
            let query = param_str(params, "query").ok_or_else(|| AppError::BadRequest("query required".into()))?;
            // The Instant Answer API is empty for most queries — use the HTML
            // results endpoint first and fall back to it for instant answers.
            let mut results = state.search.search_html(&query, 5).await?;
            if results.is_empty() {
                results = state.search.search(&query).await?;
            }
            // Chat-only mode: without the traveler plugin there is no card
            // surface — the answer travels in `data` and spoken prose only.
            let artifact = if traveler_active {
                Some(Artifact {
                    id: Uuid::new_v4().to_string(),
                    artifact_type: "site_info".into(),
                    title: query.clone(),
                    subtitle: results.first().map(|r| r.snippet.clone()),
                    coordinates: None,
                    sections: results.iter().take(4).map(|r| artifacts::ArtifactSection {
                        label: r.title.clone(),
                        value: r.snippet.clone(),
                    }).collect(),
                    actions: vec![],
                    days: vec![],
                    route: None,
                    geometry: vec![],
                    narrative: None,
                    theme: None,
                    destination: None,
                })
            } else {
                None
            };
            ActionOutcome {
                action: action_key.clone(),
                result: "ok".into(),
                data: json!({ "results": results }),
                artifact,
                extra_artifacts: vec![],
                owner: Some("core".into()),
            }
        }
        "generate_image" => {
            let prompt = param_str(params, "prompt")
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .ok_or_else(|| AppError::BadRequest("prompt required".into()))?;

            let requested_model = match param_str(params, "model") {
                Some(m) => m,
                None => image_model_pref(state, &traveler.id)
                    .await
                    .unwrap_or_else(|| crate::services::image_gen::DEFAULT_FAMILY.to_string()),
            };
            let Some(mut family) = crate::services::image_gen::resolve_family(&requested_model)
            else {
                return Err(AppError::BadRequest(format!(
                    "unknown image model '{requested_model}' (use z-image or qwen-image-2.1)"
                )));
            };

            // Editing: only families with `supports_edit` (Qwen-Image 2.1) can
            // do it. An explicit Z-Image request is an error; otherwise the
            // tool silently switches to the edit-capable family.
            let reference = param_str(params, "image")
                .or_else(|| param_str(params, "reference"))
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty());
            if reference.is_some() && !family.supports_edit {
                if param_str(params, "model").is_some() {
                    return Err(AppError::BadRequest(format!(
                        "the {} model cannot edit images — edits run with qwen-image-2.1",
                        family.label
                    )));
                }
                let Some(edit_family) = crate::services::image_gen::FAMILIES
                    .iter()
                    .copied()
                    .find(|f| f.supports_edit)
                else {
                    return Err(AppError::BadRequest("image editing is not available".into()));
                };
                family = edit_family;
            }

            let requested_quality = match param_str(params, "quality") {
                Some(q) => q,
                None => image_quality_pref(state, &traveler.id)
                    .await
                    .unwrap_or_else(|| family.default_quality.to_string()),
            };
            let Some((quality, ..)) =
                crate::services::image_gen::resolve_quality(family, &requested_quality)
            else {
                return Err(AppError::BadRequest(format!(
                    "unknown image quality '{requested_quality}' (use fast, balanced, high or max)"
                )));
            };

            let os_home = state.os_identity_for(traveler).map(|u| u.home);
            let home = crate::services::image_gen::files_home(&traveler.id, os_home.as_deref());

            // The image to edit: absolute, or relative to the user's files
            // home. Validated here so a typo fails fast; the service copies it
            // before the engine ever sees it.
            let reference_path = match &reference {
                Some(raw) => {
                    let p = std::path::PathBuf::from(raw);
                    let resolved = if p.is_absolute() { p } else { home.join(p) };
                    if !resolved.is_file() {
                        return Err(AppError::BadRequest(format!(
                            "image to edit not found: {}",
                            resolved.display()
                        )));
                    }
                    Some(resolved)
                }
                None => None,
            };

            // Edits default to 1024² (a photo-sized canvas); fresh generations
            // keep the smaller 512² default.
            let (width, height) = parse_image_size(params.get("size")).unwrap_or(
                if reference_path.is_some() { (1024, 1024) } else { (512, 512) },
            );
            let steps = params.get("steps").and_then(|v| v.as_u64()).unwrap_or(8).clamp(1, 50) as u32;
            let seed = match params.get("seed").and_then(|v| v.as_i64()) {
                Some(s) if s >= 0 => s,
                _ => random_seed(),
            };
            // Results open in the Image window by default; `open:false` keeps
            // them in the chat only.
            let open = params.get("open").and_then(|v| v.as_bool()).unwrap_or(true);
            let allow_download = params.get("allow_download").and_then(|v| v.as_bool()).unwrap_or(false);

            let mut missing = state.image_gen.missing_for(family, quality);
            if !missing.is_empty() && allow_download {
                if let Err(e) = state.image_gen.start_download(family, quality) {
                    return Err(AppError::Internal(e));
                }
                let client = state.image_gen.clone();
                let key = quality.to_string();
                client
                    .wait_for_ready(family, &key, crate::services::image_gen::DOWNLOAD_WAIT)
                    .await;
                missing = state.image_gen.missing_for(family, &key);
            }
            if !missing.is_empty() {
                let bytes = state.image_gen.missing_bytes_for(family, quality);
                ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({
                        "error": "the image models are not downloaded yet",
                        "model": family.id,
                        "needs_download": true,
                        "missing": missing,
                        "download_bytes": bytes,
                        "download_size": crate::services::image_gen::human_bytes(bytes),
                        "hint": "Tell the user how large the download is and ask whether you should fetch it. Only after they agree, call generate_image again with allow_download=true and the same prompt.",
                    }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: Some("core".into()),
                }
            } else {
                let edit_note = reference_path.as_ref().map(|p| p.display().to_string());
                let req = crate::services::image_gen::GenerateRequest {
                    prompt,
                    family: family.id.to_string(),
                    quality: quality.to_string(),
                    width,
                    height,
                    steps,
                    seed,
                    home,
                    reference: reference_path,
                };
                crate::services::memory_arbiter::make_room(
                    &state.config.ollama_url,
                    crate::services::image_gen::GPU_MIN_FREE_MB,
                    crate::services::image_gen::RAM_WANTED_MB,
                )
                .await;
                let client = state.image_gen.clone();
                let rendered = tokio::task::spawn_blocking(move || client.generate(&req))
                    .await
                    .map_err(|e| AppError::Internal(format!("image task panicked: {e}")))?;
                match rendered {
                    Ok(res) => {
                        let mut data = json!({
                            "url": res.url,
                            "file": res.file,
                            "path": res.rel_path,
                            "model": res.model,
                            "model_label": family.label,
                            "edit": edit_note.is_some(),
                            "reference": edit_note,
                            "width": res.width,
                            "height": res.height,
                            "steps": res.steps,
                            "seed": res.seed,
                            "quality": res.quality,
                            "quant": res.quant,
                            "seconds": (res.seconds * 10.0).round() / 10.0,
                            "size": crate::services::image_gen::human_bytes(res.bytes),
                            "hint": "End your reply with the image on its own line: ![short description](<url>)",
                        });
                        if open {
                            data["open_file"] = json!({
                                "plugin": "photos",
                                "path": res.rel_path,
                                "name": res.file,
                            });
                        }
                        ActionOutcome {
                            action: action_key.clone(),
                            result: "ok".into(),
                            data,
                            artifact: None,
                            extra_artifacts: vec![],
                            owner: Some("core".into()),
                        }
                    }
                    Err(e) => ActionOutcome {
                        action: action_key.clone(),
                        result: "error".into(),
                        data: json!({ "error": e }),
                        artifact: None,
                        extra_artifacts: vec![],
                        owner: Some("core".into()),
                    },
                }
            }
        }
        "generate_song" => {
            let style = param_str(params, "style")
                .or_else(|| param_str(params, "prompt"))
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .ok_or_else(|| AppError::BadRequest("style required".into()))?;
            let lyrics = param_str(params, "lyrics").unwrap_or_default();
            let title = param_str(params, "title")
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| style.clone());
            // Songs bleed wall time: the engine needs ~6 min of NAR per ~75 s
            // of audio on this class of GPU, so the tool bounds the length.
            let duration_secs = params
                .get("duration")
                .and_then(|v| v.as_u64())
                .unwrap_or(90)
                .clamp(30, 300) as u32;
            let seed = params.get("seed").and_then(|v| v.as_u64());
            let allow_download = params.get("allow_download").and_then(|v| v.as_bool()).unwrap_or(false);

            let requested_quality = match param_str(params, "quality") {
                Some(q) => q,
                None => music_quality_pref(state, &traveler.id)
                    .await
                    .unwrap_or_else(|| crate::services::song_gen::DEFAULT_TIER.to_string()),
            };
            let Some(tier) = crate::services::song_gen::resolve_tier(&requested_quality) else {
                return Err(AppError::BadRequest(format!(
                    "unknown song quality '{requested_quality}' (use q4 or q8)"
                )));
            };

            // The weights are useless without the engine binary — refuse with a
            // setup hint instead of offering a download that cannot render.
            if state.song_gen.engine().is_none() {
                return Ok(ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({
                        "error": "the song engine is not installed",
                        "hint": "Tell the user the YuE2 engine (ace-server) is not installed; it is set up with scripts/install-yue2-engine.sh or the YUE2_ENGINE variable.",
                    }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: Some("core".into()),
                });
            }

            let mut missing = state.song_gen.missing_for(tier.key);
            if !missing.is_empty() && allow_download {
                if let Err(e) = state.song_gen.start_download(tier.key) {
                    return Err(AppError::Internal(e));
                }
                let client = state.song_gen.clone();
                let key = tier.key.to_string();
                client
                    .wait_for_ready(&key, crate::services::song_gen::DOWNLOAD_WAIT)
                    .await;
                missing = state.song_gen.missing_for(&key);
            }
            if !missing.is_empty() {
                let bytes = state.song_gen.missing_bytes_for(tier.key);
                ActionOutcome {
                    action: action_key.clone(),
                    result: "error".into(),
                    data: json!({
                        "error": "the song models are not downloaded yet",
                        "needs_download": true,
                        "missing": missing,
                        "download_bytes": bytes,
                        "download_size": crate::services::media::human_bytes(bytes),
                        "hint": "Tell the user how large the download is and ask whether you should fetch it. Only after they agree, call generate_song again with allow_download=true and the same style.",
                    }),
                    artifact: None,
                    extra_artifacts: vec![],
                    owner: Some("core".into()),
                }
            } else {
                let os_home = state.os_identity_for(traveler).map(|u| u.home);
                let home = crate::services::media::files_home(&traveler.id, os_home.as_deref());
                let (steps, method) = music_render_prefs(state, &traveler.id).await;
                let req = crate::services::song_gen::SongRequest {
                    style,
                    lyrics,
                    title: title.clone(),
                    duration_secs,
                    seed,
                    quality: tier.key.to_string(),
                    steps,
                    method,
                    home,
                };
                crate::services::memory_arbiter::make_room(
                    &state.config.ollama_url,
                    crate::services::song_gen::GPU_MIN_FREE_MB,
                    crate::services::song_gen::RAM_WANTED_MB,
                )
                .await;
                let client = state.song_gen.clone();
                let rendered = tokio::task::spawn_blocking(move || client.generate(&req))
                    .await
                    .map_err(|e| AppError::Internal(format!("song task panicked: {e}")))?;
                match rendered {
                    Ok(res) => ActionOutcome {
                        action: action_key.clone(),
                        result: "ok".into(),
                        data: json!({
                            "url": res.url,
                            "file": res.file,
                            "path": res.rel_path,
                            "title": title,
                            "quality": res.quality,
                            "quant": res.quant,
                            "duration_secs": (res.duration_secs * 10.0).round() / 10.0,
                            "seconds": (res.seconds * 10.0).round() / 10.0,
                            "size": crate::services::media::human_bytes(res.bytes),
                            "hint": "End your reply with the track on its own line: [short title](<url>)",
                        }),
                        artifact: None,
                        extra_artifacts: vec![],
                        owner: Some("core".into()),
                    },
                    Err(e) => ActionOutcome {
                        action: action_key.clone(),
                        result: "error".into(),
                        data: json!({ "error": e }),
                        artifact: None,
                        extra_artifacts: vec![],
                        owner: Some("core".into()),
                    },
                }
            }
        }
        other => {
            tracing::warn!("Unknown agent action: {:?}", other);
            return Err(AppError::BadRequest(format!("Unknown action: {}", other)));
        }
    };

    Ok(outcome)
}

fn param_str(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(|v| v.as_str()).map(String::from)
}

/// `"768x768"`, `"1024X512"` or a single number → a size pair.
fn parse_image_size(v: Option<&Value>) -> Option<(u32, u32)> {
    let s = v?.as_str()?.trim().to_ascii_lowercase();
    if let Some((w, h)) = s.split_once('x') {
        return Some((w.trim().parse().ok()?, h.trim().parse().ok()?));
    }
    let n: u32 = s.parse().ok()?;
    Some((n, n))
}

/// A fresh seed each call, so "make me an image" varies run to run.
fn random_seed() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_nanos() % 1_000_000_000) as i64)
        .unwrap_or(42)
}

/// The user's saved image-quality preference (Settings → Images).
async fn image_quality_pref(state: &AppState, user_id: &str) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT value FROM user_preferences WHERE user_id = ?1 AND key = 'image.quality'",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .filter(|q| !q.trim().is_empty())
}

/// The user's saved image-model preference (Settings → Images). Unknown values
/// are ignored so a stale or hand-edited row can't break generation.
async fn image_model_pref(state: &AppState, user_id: &str) -> Option<String> {
    let value = sqlx::query_scalar::<_, String>(
        "SELECT value FROM user_preferences WHERE user_id = ?1 AND key = 'image.model'",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .filter(|m| !m.trim().is_empty())?;
    crate::services::image_gen::resolve_family(&value).map(|f| f.id.to_string())
}

/// The user's saved song-quality preference (Settings → Music). Unknown values
/// are ignored so a stale or hand-edited row can't break generation.
pub(crate) async fn music_quality_pref(state: &AppState, user_id: &str) -> Option<String> {
    let value = sqlx::query_scalar::<_, String>(
        "SELECT value FROM user_preferences WHERE user_id = ?1 AND key = 'music.quality'",
    )
    .bind(user_id)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten()
    .filter(|q| !q.trim().is_empty())?;
    crate::services::song_gen::resolve_tier(&value).map(|t| t.key.to_string())
}

/// The user's solver steps and method from Settings → Music
/// (`music.steps`, `music.method`), resolved against what the engine offers.
pub(crate) async fn music_render_prefs(state: &AppState, user_id: &str) -> (u32, String) {
    let pref = |key: &'static str| async move {
        sqlx::query_scalar::<_, String>("SELECT value FROM user_preferences WHERE user_id = ?1 AND key = ?2")
            .bind(user_id)
            .bind(key)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
    };
    let steps = pref("music.steps").await.and_then(|v| v.trim().trim_matches('"').parse::<u32>().ok());
    let method = pref("music.method").await;
    (
        crate::services::song_gen::resolve_steps(steps),
        crate::services::song_gen::resolve_method(method.as_deref().map(|m| m.trim_matches('"'))).to_string(),
    )
}

/// The refusal every workspace action gets on a vertical, phone-like screen.
fn workspaces_unavailable(action_key: &str) -> ActionOutcome {
    ActionOutcome {
        action: action_key.to_string(),
        result: "unavailable".into(),
        data: json!({ "reason": "workspaces are off on this screen" }),
        artifact: None,
        extra_artifacts: vec![],
        owner: None,
    }
}

/// A 1-based workspace number (JSON number or numeric string, ≥ 1).
fn workspace_number(v: &Value) -> Option<u64> {
    let n = match v {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64))?,
        Value::String(s) => s.trim().parse::<u64>().ok()?,
        _ => return None,
    };
    (n >= 1).then_some(n)
}

/// `workspace_switch` target: a 1-based number becomes the 0-based index
/// string; "next" / "prev" pass through. Anything else is refused, naming the
/// valid values, so the frontend never receives a target it would read as NaN.
fn workspace_switch_target(v: &Value) -> Result<String, AppError> {
    if let Some(n) = workspace_number(v) {
        return Ok((n - 1).to_string());
    }
    if let Some(s) = v.as_str() {
        let s = s.trim().to_ascii_lowercase();
        if s == "next" || s == "prev" {
            return Ok(s);
        }
    }
    Err(AppError::BadRequest(format!(
        "invalid workspace target {v}: use a workspace number (1, 2, ...), \"next\" or \"prev\""
    )))
}

/// `workspace_move` target: a 1-based number becomes the 0-based index
/// string; "new" and anything unrecognised become "new" (a fresh workspace).
fn workspace_move_target(v: &Value) -> String {
    workspace_number(v)
        .map(|n| (n - 1).to_string())
        .unwrap_or_else(|| "new".to_string())
}

/// Core actions focus mode refuses: they act on the desktop — other windows,
/// workspaces — rather than on the plugin the user is focused on. The list is
/// deliberately explicit, so a core tool that is not on it keeps working: it
/// fails open, never locking the model out of something it needs.
///
/// Note what is NOT here: `web_search`, and the plugin lifecycle
/// (`plugin_activate` / `plugin_deactivate`). Refusing activation was a real bug:
/// with a plugin focused but not yet active, the model could not activate it and
/// the focused plugin stayed unusable.
const FOCUS_MODE_BLOCKED_CORE: &[&str] = &[
    "show_plugin",
    "desktop_focus",
    "desktop_fullscreen",
    "workspace_create",
    "workspace_remove",
    "workspace_switch",
    "workspace_move",
    "plugin_deactivate_all",
];

/// Whether focus mode blocks this core action. Public so the end-to-end test
/// (`tests/focus_mode_scope.rs`) can check the rule against the real registry.
pub fn focus_blocks_core(ctx: &AgentContext, action: &str) -> bool {
    !ctx.focused.is_empty() && FOCUS_MODE_BLOCKED_CORE.contains(&action)
}

/// Whether focus mode blocks a plugin tool. Only called once the registry has
/// confirmed it owns the action, so `owner` is a real plugin name.
pub fn focus_blocks_plugin(ctx: &AgentContext, owner: &str) -> bool {
    !ctx.focused.is_empty() && !ctx.focused.iter().any(|f| f == owner)
}

/// Refusal for a desktop action taken while a window is focused.
fn focus_core_refusal(ctx: &AgentContext, action: &str) -> ActionOutcome {
    let focused = ctx.focused.join(", ");
    ActionOutcome {
        action: action.into(),
        result: "unavailable".into(),
        data: json!({ "error": format!(
            "focus mode is on (focused: {focused}), so '{action}' is unavailable this turn — it \
             is a desktop action, not something the focused plugin does. Say so in one short \
             sentence if it matters; web search and the {focused} tools work normally."
        ), "focus_mode": true, "action_kind": "desktop" }),
        artifact: None,
        extra_artifacts: vec![],
        owner: None,
    }
}

/// Refusal for another plugin's tool. Only the USER changes the focus, so the
/// message says what to suggest instead.
fn focus_plugin_refusal(ctx: &AgentContext, owner: &str) -> ActionOutcome {
    let focused = ctx.focused.join(", ");
    ActionOutcome {
        action: owner.into(),
        result: "unavailable".into(),
        data: json!({ "error": format!(
            "focus mode is on and plugin '{owner}' is not focused (focused: {focused}), so its \
             tools are unavailable this turn — only web search and the {focused} tools run. Say \
             so in one short sentence and SUGGEST the user focuses {owner} — the eye button in \
             its window, or right-clicking its icon in the top bar — if that is what the request \
             needs; only they can change the focus."
        ), "focus_mode": true, "suggest_focus": owner }),
        artifact: None,
        extra_artifacts: vec![],
        owner: None,
    }
}

/// Error outcome for a desktop-control tool whose plugin isn't installed or
/// isn't active for this user. Returns `None` when the plugin is usable.
async fn active_plugin_error(
    state: &AppState,
    traveler_id: &str,
    name: &str,
    action: &str,
) -> Option<ActionOutcome> {
    let installed = state.plugins.list().iter().any(|m| m.name == name);
    if !installed {
        return Some(ActionOutcome {
            action: action.into(),
            result: "error".into(),
            data: json!({ "error": format!("plugin '{name}' is not installed") }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        });
    }
    if !state.plugins.session_active_plugin_enabled(traveler_id, name).await {
        return Some(ActionOutcome {
            action: action.into(),
            result: "error".into(),
            data: json!({ "error": format!("plugin '{name}' is inactive — activate it with plugin_activate first") }),
            artifact: None,
            extra_artifacts: vec![],
            owner: None,
        });
    }
    None
}

pub async fn fetch_active_trip(pool: &SqlitePool, traveler_id: &str) -> Result<Option<Trip>, AppError> {
    Ok(sqlx::query_as::<_, Trip>(
        "SELECT * FROM trips WHERE traveler_id = ?1 AND status = 'active' LIMIT 1",
    )
    .bind(traveler_id)
    .fetch_optional(pool)
    .await?)
}

fn normalize_action_name(raw: &str) -> String {
    let a = raw.trim().trim_matches('"').to_lowercase();
    match a.as_str() {
        "navigate" | "start_navigation" | "start_navigator" | "navigation"
        | "directions" | "drive_to" | "navigate-to" | "go_to" => "navigate_to".into(),
        "activate_plugin" | "enable_plugin" => "plugin_activate".into(),
        "deactivate_plugin" | "disable_plugin" => "plugin_deactivate".into(),
        "tool_help" | "docs" | "help" | "read_docs" | "tool_doc" => "tool_docs".into(),
        "plugins" | "list_available_plugins" | "available_plugins" => "list_plugins".into(),
        // Desktop control — the model phrases these loosely; normalize them so
        // "move the radio to a new workspace" never fails as an unknown action.
        "move_to_workspace" | "move_window" | "move_plugin"
        | "move_window_to_workspace" | "move_plugin_to_workspace" => "workspace_move".into(),
        "new_workspace" | "add_workspace" | "create_workspace" => "workspace_create".into(),
        "delete_workspace" | "close_workspace" | "remove_workspace" => "workspace_remove".into(),
        "switch_workspace" | "goto_workspace" | "go_to_workspace" => "workspace_switch".into(),
        "fullscreen" | "make_fullscreen" | "fullscreen_plugin"
        | "toggle_fullscreen" => "desktop_fullscreen".into(),
        // `focus_plugin` used to land here; focus mode is not something the model
        // can set (only SUGGEST), so neither action claims it.
        "focus_window" | "switch_focus" | "bring_to_front" => "desktop_focus".into(),
        "close_all_plugins" | "close_all" | "close_all_windows"
        | "deactivate_all" | "deactivate_all_plugins" => "plugin_deactivate_all".into(),
        "close_plugin" | "close_window" => "plugin_deactivate".into(),
        _ => a,
    }
}

pub fn parse_actions(text: &str) -> Vec<(String, Value)> {
    let normalized = text
        .replace("```json", "")
        .replace("```JSON", "")
        .replace("```", "");

    let mut actions = Vec::new();
    let mut search_from = 0;
    while let Some(start) = normalized[search_from..].find('{') {
        let abs_start = search_from + start;
        if let Some(end) = find_json_end(&normalized[abs_start..]) {
            let slice = &normalized[abs_start..abs_start + end + 1];
            let parsed = serde_json::from_str::<Value>(slice).or_else(|_| serde_json::from_str::<Value>(&repair_json(slice)));
            if let Ok(v) = parsed {
                let action = v
                    .get("action")
                    .and_then(|a| a.as_str())
                    .or_else(|| v.get("tool").and_then(|a| a.as_str()));
                if let Some(action) = action {
                    let params = v
                        .get("params")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    actions.push((action.to_string(), params));
                } else if let (Some(name), true) = (
                    // Qwen/Hermes `<tool_call>{"name", "arguments"}</tool_call>`.
                    v.get("name").and_then(|a| a.as_str()),
                    v.get("arguments").is_some(),
                ) {
                    let params = match v.get("arguments") {
                        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
                        Some(a) => a.clone(),
                        None => json!({}),
                    };
                    actions.push((name.to_string(), params));
                }
            }
            search_from = abs_start + end + 1;
        } else {
            break;
        }
    }
    actions.extend(parse_markup_actions(text));
    actions
}

/// Rewrite DeepSeek "DSML" tags (`<｜DSML｜invoke`, `<｜｜DSML｜｜ invoke`,
/// `</|DSML|parameter`, …) into plain `<invoke` / `</parameter` so one matcher
/// handles them and the generic `<invoke name=…>` markup other models emit.
fn canonical_markup(text: &str) -> String {
    let is_sep = |c: char| matches!(c, '｜' | '|' | '▁') || c.is_whitespace();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        out.push('<');
        let mut after = &rest[lt + 1..];
        if let Some(r) = after.strip_prefix('/') {
            out.push('/');
            after = r;
        }
        let trimmed = after.trim_start_matches(is_sep);
        // `get` and not `[..4]`: the text after `<` can start with a
        // multi-byte character (a price like `<b>€` in generated HTML).
        let is_dsml = trimmed.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("dsml"));
        rest = if is_dsml { trimmed[4..].trim_start_matches(is_sep) } else { after };
    }
    out.push_str(rest);
    qwen_xml_to_invoke(&out)
}

/// Rewrite the Qwen XML call form (`<function=name><parameter=key>v</parameter>
/// </function>`, Qwen3-Coder / Qwen4) into `<invoke name="name"><parameter
/// name="key">`. Strata leaves it as text when the request declares no tools,
/// which is how shiny calls it.
fn qwen_xml_to_invoke(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("<function=") {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 32);
    let mut i = 0;
    while let Some(lt) = lower[i..].find('<').map(|l| i + l) {
        out.push_str(&text[i..lt]);
        let after = &lower[lt + 1..];
        let opener = ["function=", "parameter="].into_iter().find(|p| after.starts_with(p));
        if let Some(prefix) = opener {
            let start = lt + 1 + prefix.len();
            if let Some(gt) = lower[start..].find(['>', '\n']).map(|g| start + g) {
                if lower.as_bytes()[gt] == b'>' {
                    let name = text[start..gt].trim().trim_matches(|c| c == '"' || c == '\'');
                    let tag = if prefix == "function=" { "invoke" } else { "parameter" };
                    out.push_str(&format!("<{tag} name=\"{name}\">"));
                    i = gt + 1;
                    continue;
                }
            }
        } else if after.starts_with("/function>") {
            out.push_str("</invoke>");
            i = lt + "</function>".len();
            continue;
        }
        out.push('<');
        i = lt + 1;
    }
    out.push_str(&text[i..]);
    out
}

/// Value of `key="…"` (or `'…'`) inside an opening tag.
fn tag_attr(tag: &str, key: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let at = from + i;
        from = at + key.len();
        let boundary = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        if !boundary {
            continue;
        }
        let rest = rest.trim_start();
        let quote = rest.chars().next()?;
        if quote == '"' || quote == '\'' {
            let body = &rest[1..];
            return Some(body[..body.find(quote).unwrap_or(body.len())].to_string());
        }
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        return Some(rest[..end].to_string());
    }
    None
}

/// Tool calls written as markup instead of our JSON: DeepSeek DSML
/// (`<｜DSML｜invoke name="x"><｜DSML｜parameter name="p" string="true">v</…>`)
/// and the plain `<invoke name="x"><parameter name="p">v</parameter>` form.
/// Without this the model's call is printed in the chat and the turn ends.
fn parse_markup_actions(text: &str) -> Vec<(String, Value)> {
    let canon = canonical_markup(text);
    // ASCII lowercasing keeps byte offsets identical to `canon`.
    let lower = canon.to_ascii_lowercase();
    let mut actions = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<invoke") {
        let open = from + i;
        let Some(gt) = lower[open..].find('>').map(|g| open + g) else { break };
        let name = tag_attr(&canon[open..gt], "name").unwrap_or_default();
        let body_start = gt + 1;
        let body_end = [lower[body_start..].find("</invoke"), lower[body_start..].find("<invoke")]
            .into_iter()
            .flatten()
            .min()
            .map(|e| body_start + e)
            .unwrap_or(lower.len());
        from = body_end.max(body_start);
        let body = &canon[body_start..body_end];
        let body_lower = &lower[body_start..body_end];
        // DeepSeek sometimes names the invoke after the JSON key:
        // `<invoke name="action">tool_name</parameter>` and the params after.
        let mut name = name.trim().to_string();
        if matches!(name.as_str(), "action" | "tool") {
            let lead_end = body_lower.find('<').unwrap_or(body.len());
            let lead = body[..lead_end].trim();
            if !lead.is_empty() && lead.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                name = lead.to_string();
            }
        }
        if name.is_empty() {
            continue;
        }
        let mut params = serde_json::Map::new();
        let mut whole: Option<Value> = None;
        let mut unreadable = false;
        let mut p = 0;
        while let Some(j) = body_lower[p..].find("<parameter") {
            let popen = p + j;
            let Some(pgt) = body_lower[popen..].find('>').map(|g| popen + g) else { break };
            let tag = &body[popen..pgt];
            let vstart = pgt + 1;
            let vend = body_lower[vstart..].find("</parameter").map(|e| vstart + e).unwrap_or(body.len());
            p = vend.max(vstart);
            let Some(key) = tag_attr(tag, "name") else { continue };
            let raw = body[vstart..vend].trim();
            let as_string = tag_attr(tag, "string").map(|s| s.eq_ignore_ascii_case("true"));
            let value = if as_string == Some(true) {
                Value::String(raw.to_string())
            } else {
                serde_json::from_str::<Value>(raw)
                    .or_else(|_| serde_json::from_str::<Value>(&repair_json(raw)))
                    .unwrap_or_else(|_| Value::String(raw.to_string()))
            };
            if key == "params" {
                // The shape our prompt teaches: one `params` object. One that
                // cannot be read even after mending is not run with no
                // parameters: the call is dropped, so the runner asks for it
                // again instead of patching nothing.
                whole = Some(match value {
                    Value::Object(_) => value,
                    _ if raw.is_empty() => json!({}),
                    _ => {
                        unreadable = true;
                        json!({})
                    }
                });
            } else {
                params.insert(key, value);
            }
        }
        let params = match whole {
            Some(Value::Object(mut obj)) => {
                obj.extend(params);
                Value::Object(obj)
            }
            _ => Value::Object(params),
        };
        if unreadable {
            continue;
        }
        actions.push((name, params));
    }
    actions
}

/// Remove markup tool calls (DSML / `<invoke>` / `<tool_call>`) from a reply,
/// parseable or not, so they never show up in the chat.
fn strip_markup_blocks(text: &str) -> String {
    const TAGS: [&str; 6] = ["function_calls", "tool_calls", "tool_call", "calls", "invoke", "parameter"];
    let canon = canonical_markup(text);
    let lower = canon.to_ascii_lowercase();
    let mut out = String::with_capacity(canon.len());
    let mut i = 0;
    while i < canon.len() {
        let Some(lt) = lower[i..].find('<').map(|l| i + l) else {
            out.push_str(&canon[i..]);
            break;
        };
        out.push_str(&canon[i..lt]);
        let after = lower[lt + 1..].trim_start_matches('/');
        let tag = TAGS.iter().find(|t| {
            after.starts_with(*t)
                && !after[t.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        });
        match tag {
            Some(&"invoke") if !lower[lt + 1..].starts_with('/') => {
                // Drop the whole call, up to and including `</invoke>` (or the end).
                i = match lower[lt..].find("</invoke") {
                    Some(c) => lower[lt + c..].find('>').map(|g| lt + c + g + 1).unwrap_or(lower.len()),
                    None => lower.len(),
                };
            }
            Some(_) => {
                i = lower[lt..].find('>').map(|g| lt + g + 1).unwrap_or(lower.len());
            }
            None => {
                out.push('<');
                i = lt + 1;
            }
        }
    }
    out
}

fn find_json_end(s: &str) -> Option<usize> {
    // Braces inside strings (code in a file a tool writes) do not count.
    let mut depth = 0;
    let mut in_str = false;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Mend the slips a model makes when it writes code inside a JSON string:
/// raw newlines and tabs, and backslashes JSON does not know (`\'`, `\d`).
fn repair_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut in_str = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if !in_str {
            if c == '"' {
                in_str = true;
            }
            out.push(c);
            continue;
        }
        match c {
            '"' => {
                in_str = false;
                out.push(c);
            }
            '\\' => match chars.peek().copied() {
                Some(n) if matches!(n, '"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u') => {
                    out.push(c);
                    out.push(n);
                    chars.next();
                }
                _ => out.push_str("\\\\"),
            },
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Does the reply hold something shaped like a tool call (`{"action": …}`)?
/// When `parse_actions` found none, that call could not be read.
pub fn has_call_shape(text: &str) -> bool {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    compact.contains("{\"action\":\"") || compact.contains("{\"tool\":\"")
}

pub fn strip_action_blocks(text: &str) -> String {
    let mut result = text.to_string();

    // Remove well-formed action blocks (compact + pretty JSON) exactly.
    for (action, params) in parse_actions(text) {
        let compact = json!({ "action": action, "params": params }).to_string();
        result = result.replace(&compact, "");

        let pretty = serde_json::to_string_pretty(&json!({ "action": action, "params": params }))
            .unwrap_or_default();
        result = result.replace(&pretty, "");
    }

    // The model sometimes emits MALFORMED JSON (a stray `\"` inside a cell
    // formula, an unquoted key, …) that serde_json rejects, so `parse_actions`
    // misses it and the raw tool call would leak into the visible reply. Strip
    // any remaining brace-balanced `{…}` block regardless of whether it parses.
    result = strip_markup_blocks(&result);
    result = strip_balanced_braces(&result);

    result = result
        .replace("```json", "")
        .replace("```JSON", "")
        .replace("```", "");

    result.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Remove every `{…}` region (nesting aware) from `s`, keeping everything else.
fn strip_balanced_braces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        if c == '{' {
            depth += 1;
            continue;
        }
        if c == '}' && depth > 0 {
            depth -= 1;
            continue;
        }
        if depth > 0 {
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        focus_blocks_core, focus_blocks_plugin, focus_core_refusal, focus_plugin_refusal,
        workspace_move_target, workspace_switch_target, workspaces_unavailable, AgentContext,
    };
    use super::{has_call_shape, parse_actions};

    #[test]
    fn a_written_file_with_braces_and_slips_is_still_read() {
        // Code inside the content: a lone brace in a string, a Python escape
        // JSON does not know, and raw new lines.
        let reply = "Now I write the engine.\n{\"action\": \"plugin_dev_write\", \"params\": {\"path\": \"engine/plugin.py\", \"content\": \"OPEN = '{'\nquote = '\\''\nrow = 1\n\tpass\"}}";
        let actions = parse_actions(reply);
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0].0, "plugin_dev_write");
        let content = actions[0].1["content"].as_str().unwrap();
        assert!(content.starts_with("OPEN = '{'\nquote = '\\''"), "{content}");
    }

    #[test]
    fn a_dsml_invoke_named_action_carries_the_tool_in_its_body() {
        let reply = "<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"action\" string=\"true\">plugin_dev_guide</｜｜DSML｜｜ parameter>\n<｜｜DSML｜｜ parameter name=\"params\" string=\"false\">{\"file\": \"js/api.js\"}</｜｜DSML｜｜ parameter>\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>";
        let actions = parse_actions(reply);
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0].0, "plugin_dev_guide");
        assert_eq!(actions[0].1["file"], "js/api.js");
    }

    #[test]
    fn a_call_shape_is_seen_after_prose() {
        assert!(has_call_shape("I will now do it.\n{ \"action\" : \"x\", \"params\": {"));
        assert!(!has_call_shape("A plain answer with {braces} in it."));
    }
    use serde_json::json;

    #[test]
    fn workspace_switch_accepts_only_numbers_next_and_prev() {
        assert_eq!(workspace_switch_target(&json!(2)).unwrap(), "1");
        assert_eq!(workspace_switch_target(&json!("3")).unwrap(), "2");
        assert_eq!(workspace_switch_target(&json!("next")).unwrap(), "next");
        assert_eq!(workspace_switch_target(&json!("Prev")).unwrap(), "prev");
        for bad in [json!("music"), json!("new"), json!(0), json!("0"), json!(-1), json!(null)] {
            let err = workspace_switch_target(&bad).unwrap_err().to_string();
            assert!(err.contains("next") && err.contains("prev"), "{bad}: {err}");
        }
    }

    #[test]
    fn workspace_move_unknown_targets_become_new() {
        assert_eq!(workspace_move_target(&json!(1)), "0");
        assert_eq!(workspace_move_target(&json!("4")), "3");
        assert_eq!(workspace_move_target(&json!("new")), "new");
        assert_eq!(workspace_move_target(&json!("media")), "new");
        assert_eq!(workspace_move_target(&json!(0)), "new");
    }

    #[test]
    fn workspaces_refusal_is_unavailable() {
        let out = workspaces_unavailable("workspace_switch");
        assert_eq!(out.action, "workspace_switch");
        assert_eq!(out.result, "unavailable");
    }

    fn ctx(focused: &[&str]) -> AgentContext {
        AgentContext {
            lat: None,
            lon: None,
            heading: None,
            lang: "en".into(),
            ollama_model: None,
            workspaces_enabled: true,
            focused: focused.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// The focused plugin's own tools MUST run — that is the entire point of
    /// focus mode. Regression: an invented tool name resolved to "no owner",
    /// which the old gate read as a core action and refused, so the model was
    /// told focus mode blocked Word and it gave up instead of using `doc_create`.
    #[test]
    fn the_focused_plugins_tools_always_work() {
        let off = ctx(&[]);
        assert!(!focus_blocks_plugin(&off, "word"));
        assert!(!focus_blocks_core(&off, "show_plugin"));

        let on = ctx(&["word"]);
        assert!(!focus_blocks_plugin(&on, "word"), "the focused plugin is the point");
        assert!(focus_blocks_plugin(&on, "calculator"), "another plugin does not");

        // Lifecycle and web search are never blocked: a focused plugin that is
        // not active yet must still be activatable, or it stays unusable forever.
        assert!(!focus_blocks_core(&on, "web_search"));
        assert!(!focus_blocks_core(&on, "plugin_activate"));
        assert!(!focus_blocks_core(&on, "plugin_deactivate"));

        // Desktop actions are, while a window is focused.
        assert!(focus_blocks_core(&on, "show_plugin"));
        assert!(focus_blocks_core(&on, "desktop_focus"));
        assert!(focus_blocks_core(&on, "workspace_switch"));

        // A name nobody knows is NOT focus mode's business: it has to reach its
        // own "unknown action" error so the model corrects the name instead of
        // concluding that focus mode is locking it out.
        assert!(!focus_blocks_core(&on, "word_create_document"));
    }

    #[test]
    fn several_plugins_can_be_focused_and_the_refusal_suggests_one() {
        let many = ctx(&["files", "word"]);
        assert!(!focus_blocks_plugin(&many, "word"));
        assert!(!focus_blocks_plugin(&many, "files"));
        assert!(focus_blocks_plugin(&many, "calculator"));

        let refusal = focus_plugin_refusal(&many, "calculator");
        assert_eq!(refusal.result, "unavailable");
        let msg = refusal.data.get("error").and_then(|v| v.as_str()).unwrap_or_default();
        assert!(msg.contains("SUGGEST"), "{msg}");
        assert!(msg.contains("calculator"), "{msg}");
        assert!(msg.contains("files, word"), "names the current focus: {msg}");
        // It must never tell the model to change the focus itself.
        assert!(!msg.contains("plugin_focus"), "{msg}");

        let core = focus_core_refusal(&many, "show_plugin");
        let core_msg = core.data.get("error").and_then(|v| v.as_str()).unwrap_or_default();
        assert!(core_msg.contains("desktop action"), "{core_msg}");
        assert!(core_msg.contains("files, word"), "{core_msg}");
        assert!(core_msg.contains("web search"), "says what still works: {core_msg}");
    }
}

#[cfg(test)]
mod markup_tests {
    use super::{parse_actions, strip_action_blocks};
    use serde_json::json;

    #[test]
    fn markup_with_multibyte_text_after_a_tag_does_not_panic() {
        // A tool call whose HTML has "€" right after a `<`-led tag.
        for text in ["<€ 650", "</€>", "<b>1 140 €</b>", "<｜€", "x <àèìò", "<😀>"] {
            let _ = parse_actions(text);
            let _ = strip_action_blocks(text);
        }
        let text = r#"{"action":"capture_graphic","params":{"html":"<div class=\"t\"><€1 140</div>"}}"#;
        assert_eq!(parse_actions(text)[0].0, "capture_graphic");
    }

    #[test]
    fn dsml_with_a_params_object_is_a_tool_call() {
        let text = "<｜DSML｜function_calls>\n<｜DSML｜invoke name=\"terminal_exec\">\n<｜DSML｜parameter name=\"params\" string=\"false\">{\"command\":\"ls\"}</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜function_calls>";
        assert_eq!(parse_actions(text), vec![("terminal_exec".into(), json!({"command": "ls"}))]);
        assert_eq!(strip_action_blocks(text), "");
    }

    #[test]
    fn dsml_with_one_key_per_parameter() {
        let text = "<｜DSML｜invoke name=\"web_search\"><｜DSML｜parameter name=\"query\" string=\"true\">42</｜DSML｜parameter><｜DSML｜parameter name=\"limit\" string=\"false\">3</｜DSML｜parameter></｜DSML｜invoke>";
        assert_eq!(parse_actions(text), vec![("web_search".into(), json!({"query": "42", "limit": 3}))]);
    }

    /// The exact (mangled) form a user saw printed in the chat.
    /// DeepSeek's DSML with code in a `params` JSON that has raw newlines is
    /// mended; one that stays unreadable is dropped, never run as `{}`.
    #[test]
    fn dsml_params_with_code_are_mended_or_dropped() {
        let text = "<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"plugin_dev_patch\">\n<｜｜DSML｜｜ parameter name=\"params\" string=\"false\">{\"path\": \"a.rs\", \"find\": \"fn a() {\n    1\n}\", \"replace\": \"x\"}</｜｜DSML｜｜ parameter>\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>";
        let actions = parse_actions(text);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].1["path"], "a.rs");
        assert_eq!(actions[0].1["find"], "fn a() {\n    1\n}");
        let broken = "<｜｜DSML｜｜ calls>\n<｜｜DSML｜｜ invoke name=\"plugin_dev_patch\">\n<｜｜DSML｜｜ parameter name=\"params\" string=\"false\">{\"path\": \"a.rs\", \"find\": </｜｜DSML｜｜ parameter>\n</｜｜DSML｜｜ invoke>\n</｜｜DSML｜｜ calls>";
        assert!(parse_actions(broken).is_empty());
    }

    #[test]
    fn the_mangled_form_from_the_chat_still_runs() {
        let text = "<｜｜DSML｜｜ calls> <｜｜DSML｜｜ invoke name=\"terminal_exec\"> <｜｜DSML｜｜ parameter name=\"params\" string=\"false\"></｜｜DSML｜｜ parameter> </｜｜DSML｜｜ invoke> </｜｜DSML｜｜ calls>";
        assert_eq!(parse_actions(text), vec![("terminal_exec".into(), json!({}))]);
        assert_eq!(strip_action_blocks(text), "");
    }

    #[test]
    fn several_invokes_keep_their_order_and_text_survives() {
        let text = "Ok, ci penso io. <function_calls><invoke name=\"a\"><parameter name=\"x\">1</parameter></invoke><invoke name=\"b\"></invoke></function_calls>";
        let names: Vec<String> = parse_actions(text).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(strip_action_blocks(text), "Ok, ci penso io.");
    }

    #[test]
    fn truncated_invoke_is_parsed_and_hidden() {
        let text = "Vado. <|DSML|invoke name=\"terminal_exec\"><|DSML|parameter name=\"command\" string=\"true\">ls -la";
        assert_eq!(parse_actions(text), vec![("terminal_exec".into(), json!({"command": "ls -la"}))]);
        assert_eq!(strip_action_blocks(text), "Vado.");
    }

    #[test]
    fn hermes_tool_call_json() {
        let text = "<tool_call>{\"name\":\"x\",\"arguments\":{\"a\":1}}</tool_call>";
        assert_eq!(parse_actions(text), vec![("x".into(), json!({"a": 1}))]);
        assert_eq!(strip_action_blocks(text), "");
    }

    #[test]
    fn qwen_xml_tool_call() {
        // What Qwen4 on Strata wrote on 2026-12-14 when shiny printed it instead.
        let text = "Lasciami cercare in tutti i file, Ivan.<tool_call>\n<function=file_search>\n<parameter=query>\nscacchi\n</parameter>\n</function>\n</tool_call>";
        assert_eq!(parse_actions(text), vec![("file_search".into(), json!({"query": "scacchi"}))]);
        assert_eq!(strip_action_blocks(text), "Lasciami cercare in tutti i file, Ivan.");

        let ask = "Ok.<tool_call>\n<function=ask_user>\n<parameter=question>\nCosa intendi?\n</parameter>\n<parameter=options>\n[\"Sì\", \"No\"]\n</parameter>\n</function>\n</tool_call>";
        assert_eq!(
            parse_actions(ask),
            vec![("ask_user".into(), json!({"question": "Cosa intendi?", "options": ["Sì", "No"]}))]
        );

        let two = "<function=a><parameter=x>1</parameter></function><function=b></function>";
        assert_eq!(parse_actions(two), vec![("a".into(), json!({"x": 1})), ("b".into(), json!({}))]);
    }

    #[test]
    fn text_about_functions_is_not_a_call() {
        let text = "In C, x<function y. Write <function=name> to call.";
        // No closing `>` on the first; the second is a call with no params by design.
        assert_eq!(parse_actions("x<function y"), vec![]);
        assert!(strip_action_blocks(text).starts_with("In C, x<function y."));
    }

    #[test]
    fn plain_text_with_angle_brackets_is_untouched() {
        let text = "Usa a < b e <b>grassetto</b>, oppure <invoker> no.";
        assert!(parse_actions(text).is_empty());
        assert_eq!(strip_action_blocks(text), text);
    }

    #[test]
    fn json_actions_still_work() {
        let text = "{\"action\":\"web_search\",\"params\":{\"query\":\"q\"}}";
        assert_eq!(parse_actions(text), vec![("web_search".into(), json!({"query": "q"}))]);
    }
}
