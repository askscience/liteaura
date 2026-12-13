//! Step-by-step agent conversation — small prompts per Ollama call.

use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{json, Value};

pub fn build_planning_messages(
    full_system: &str,
    context: &str,
    user_message: &str,
) -> Vec<(String, String)> {
    vec![
        ("system".to_string(), full_system.to_string()),
        ("user".to_string(), with_turn_context(context, user_message)),
    ]
}

/// The user's turn as the model reads it: this turn's context (the time, the
/// desktop, the history), then the message under its own heading. Keeping
/// what changes out of the system prompt lets a server reuse the cached
/// system prompt from one turn to the next.
pub fn with_turn_context(context: &str, user_message: &str) -> String {
    if context.trim().is_empty() {
        return user_message.to_string();
    }
    format!("{}\n\n## The user's message\n{user_message}", context.trim_end())
}

/// Extra instruction for the **planning** system prompt when the user stopped
/// the previous answer to correct it (the request body's `correction` flag,
/// set when the client heard an interruption).
///
/// The interrupted turn and its "the user stopped this reply" note are already
/// in the conversation history; this block says how to read the message that
/// follows it, so "no, intendo Milano" is applied to the request being answered
/// instead of arriving as a brand-new, unrelated question.
pub fn correction_block(correction: bool) -> String {
    if !correction {
        return String::new();
    }
    "\n## This message corrects the previous request\n\
     The user stopped your previous reply before it finished and this message \
     corrects the request you were answering. Read it against that request — a \
     different city, a different day, a changed subject — and apply the change \
     instead of treating it as a new question. Do not repeat the part of the \
     answer they interrupted.\n"
        .to_string()
}

/// Reply-style rules for the *planning* system prompt. When `voice` is true the
/// request came from speech and the reply is read aloud by text-to-speech, so
/// it must read as natural speech — no markdown, no lists. In text mode the
/// model may format freely and this is empty.
pub fn voice_style_block(voice: bool) -> String {
    if !voice {
        return String::new();
    }
    "\n## Reply style (voice)\n\
     This request came from speech and your reply is read aloud by text-to-speech, \
     so answer the way you would say it out loud:\n\
     - Plain conversational prose. No markdown at all: no bullet or numbered lists, \
     no headings, no bold or italics, no tables, no code blocks, no emoji, no asterisks.\n\
     - Short, natural sentences. Write numbers, dates and units the way they are spoken.\n\
     - If you would normally list things, name them inside a sentence instead — two or \
     three at most, so it stays easy to follow by ear.\n\
     - Give the whole answer the user needs, then stop: no padding, no repetition, no \
     \"in summary\" recap of what you just said.\n"
        .to_string()
}

/// Rules for long-form deliverables (documents, reports, letters, guides…).
/// Kept for both voice and text requests: the *content* written into the
/// document must be complete and detailed, while the *chat reply* about it must
/// stay a short confirmation instead of a second copy of the document.
pub const LONG_FORM_BLOCK: &str = "\n## Documents and long-form content\n\
     - When the user asks you to create or write a document, report, letter, article, \
     guide or any similar long-form deliverable, put the COMPLETE, detailed content in \
     the tool call itself: full paragraphs, sections and headings that genuinely answer \
     the request. Never create a stub, an outline, a placeholder or a one-line document, \
     and never tell the user it is done while the document is still empty.\n\
     - If the user did not give enough detail, choose a sensible, specific structure and \
     real content yourself instead of asking them questions.\n\
     - When you write a document, write it for the reader: coherent prose, concrete \
     information, enough depth to be useful on its own.\n\
     - Never shorten the content to fit one tool call: if the document is long, write the \
     first sections now and keep adding the remaining sections in the following tool calls.\n\
     - After a document is created or updated, your reply must be at most one or two \
     short sentences — what you made and its title, plus anything the user must decide. \
     NEVER restate, summarize, list or explain again what you wrote inside the document: \
     the user reads it in its own window.\n";

/// The wearable face (Settings → Wearable): the screen is a clock over the
/// assistant's dot grid, no window is ever shown and the user speaks. Used as
/// the planning prompt's desktop block and appended to the continuation one.
pub const WEARABLE_BLOCK: &str = "\n## Wearable face\n\
     The user is on the wearable face: the screen shows only a clock, the date and the \
     weather over your animation. No window is ever shown — plugins work in the \
     background. Never call show_plugin, desktop_fullscreen, desktop_focus or the \
     workspace tools, and never say a window or document is open or on screen; to use \
     an inactive plugin's tools call plugin_activate. The user is speaking and hears \
     your reply: answer in one to three short spoken sentences, no markdown, and say \
     where a file was saved instead of offering to show it.\n";

/// The continuation prompt's system half. It depends only on the conversation
/// and the active plugin set, so the loop builds it once and appends `[Done]`
/// notes as tools finish instead of re-rendering every earlier step.
/// Today's date and the local time, for every prompt the model sees: without
/// it the model guesses the year from its training data ("November 20" became
/// an event in 2024). The continuation prompt needs it as much as the first
/// one — the tool that uses a date usually runs after another tool.
pub fn today_line() -> String {
    let now = chrono::Local::now();
    let zone = local_zone_name();
    let offset = now.format("UTC%:z").to_string();
    let zone = if zone.is_empty() { offset } else { format!("{zone}, {offset}") };
    format!(
        "{} ({zone}). Times in other places are counted from this zone.",
        now.format("Today is %A, %-d %B %Y; the local time is %H:%M")
    )
}

/// The IANA name of the machine's time zone ("America/New_York"), from `TZ`
/// or the `/etc/localtime` link; empty when neither names one. Without it the
/// model guessed the user's zone from their language: an Italian speaker in
/// New York was told Tokyo was 8 hours ahead.
fn local_zone_name() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if tz.contains('/') {
            return tz.to_string();
        }
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let p = p.to_string_lossy().into_owned();
            p.split_once("zoneinfo/").map(|(_, z)| z.to_string())
        })
        .unwrap_or_default()
}

/// Human-readable language name for the system prompt — a bare two-letter code
/// ("it") is easy for a model to ignore, a name ("Italian") is not.
pub fn language_name(code: &str) -> String {
    match code.to_lowercase().as_str() {
        "ar" => "Arabic",
        "bg" => "Bulgarian",
        "cs" => "Czech",
        "da" => "Danish",
        "de" => "German",
        "el" => "Greek",
        "en" => "English",
        "es" => "Spanish",
        "et" => "Estonian",
        "fi" => "Finnish",
        "fr" => "French",
        "ga" => "Irish",
        "hi" => "Hindi",
        "hr" => "Croatian",
        "hu" => "Hungarian",
        "id" => "Indonesian",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "lt" => "Lithuanian",
        "lv" => "Latvian",
        "mt" => "Maltese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "pt" => "Portuguese",
        "ro" => "Romanian",
        "ru" => "Russian",
        "sk" => "Slovak",
        "sl" => "Slovenian",
        "sv" => "Swedish",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        "vi" => "Vietnamese",
        "zh" => "Chinese",
        other => other,
    }
    .to_string()
}

/// Closing rule on the reply language. The opening line names the language
/// too, but after a long prompt, an English history or English search
/// results a model drifts: "Assurdo" got an English answer. Repeating the
/// rule last, where the model reads it right before answering, holds it.
pub fn language_rule(lang: &str) -> String {
    let name = language_name(lang);
    format!(
        "\n## Reply language\nWrite your reply in {name}, whatever the language of the \
         history, search results, documents or tool output. A short or one-word message \
         is still answered in {name}. Content written into a document follows the \
         user's request.\n"
    )
}

pub fn build_continuation_system(
    ai_name: &str,
    lang: &str,
    mode: &str,
    plugins_hint: &str,
    voice: bool,
    correction: bool,
) -> String {
    let plugins_line = if plugins_hint.is_empty() {
        format!("{}\n", crate::services::plugin_dev::CAN_BUILD_LINE)
    } else {
        format!(
            "Plugin windows: {plugins_hint}. Call show_plugin only when the user asks to open, \
             show or focus a plugin's window — do not call it just because you used its tools. \
             An (inactive) plugin needs {{\"action\":\"plugin_activate\",\"params\":{{\"name\":\"<plugin>\"}}}} \
             before you can use its tools. {}\n",
            crate::services::plugin_dev::CAN_BUILD_LINE
        )
    };
    // The final reply after the tools is generated from this prompt, so the
    // spoken-reply, correction and document-confirmation rules must be repeated
    // here — the planning system prompt is no longer in the message list.
    let voice_line = if voice {
        "Your reply is read aloud by text-to-speech: plain conversational prose only — \
         no markdown, no bullet or numbered lists, no headings, no emoji. Short natural sentences.\n"
    } else {
        ""
    };
    let correction_line = correction_block(correction);
    let doc_line = "If a document, report or other long-form deliverable was created or updated in the \
                    steps above, confirm it in one or two short sentences (what it is and its title). \
                    Do NOT restate, summarize or list its contents — the user reads it in its window.\n";
    format!(
        "You are {ai_name}. Language: {lang_name}. Mode: {mode} — answer fully and clearly; be concise for simple questions but give detail when helpful.\n\
         {voice_line}{correction_line}{doc_line}\
         Call exactly ONE tool per turn (raw JSON line, no markdown) or reply in plain language if done.\n\
         Format: {{\"action\":\"tool_name\",\"params\":{{...}}}}\n\
         {plugins_line}\
         Time and history: the \"## Context\" above the user's message.{language_rule}",
        lang_name = language_name(lang),
        language_rule = language_rule(lang),
    )
}

/// The continuation prompt's per-turn half, sent with the user's message:
/// the time and the conversation so far.
pub fn continuation_context(lang: &str, history: &[(String, String)]) -> String {
    let history_line = if history.is_empty() {
        String::new()
    } else {
        let lines: Vec<String> = history
            .iter()
            .map(|(role, content)| format!("{role}: {content}"))
            .collect();
        format!(
            "\n## Conversation history (remember earlier turns)\n{}\n",
            lines.join("\n")
        )
    };
    format!(
        "## Context\n{}{history_line}\nReply in {}.",
        today_line(),
        language_name(lang)
    )
}

/// After the first tool: tiny system + user request + conversation history +
/// completed step notes. `plugins_hint` keeps the plugin windows catalog
/// visible so the model can still call `show_plugin` on later turns.
/// `history` carries the earlier turns of this conversation so the model never
/// "forgets" what was being discussed while it is mid-tool-loop.
/// `voice` re-applies the spoken-reply constraints here because the final reply
/// after tool calls is generated from THIS prompt, not the planning one — and
/// `correction` re-applies the "this message corrects the previous request"
/// framing for the same reason.
pub fn build_continuation_messages(
    ai_name: &str,
    lang: &str,
    mode: &str,
    user_message: &str,
    completed_steps: &[String],
    plugins_hint: &str,
    history: &[(String, String)],
    voice: bool,
    correction: bool,
) -> Vec<(String, String)> {
    let system = build_continuation_system(ai_name, lang, mode, plugins_hint, voice, correction);

    let mut messages = vec![
        ("system".to_string(), system),
        ("user".to_string(), with_turn_context(&continuation_context(lang, history), user_message)),
    ];

    for step in completed_steps {
        messages.push(("user".to_string(), format!("[Done] {step}")));
    }

    messages
}

pub fn describe_tool_step(action: &str, result: &str, data: &Value) -> String {
    if result == "error" {
        let err = data
            .get("error")
            .or_else(|| data.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("unknown error");
        return format!("{action} failed: {err}");
    }
    if result != "ok" {
        // A refusal that explains itself — focus mode, a phone-only screen — has
        // to reach the model: without the message it only sees the status word
        // and cannot tell the user what to do instead.
        let reason = data
            .get("error")
            .or_else(|| data.get("reason"))
            .or_else(|| data.get("message"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty());
        return match reason {
            Some(r) => format!("{action} {result}: {r}"),
            None => format!("{action}: {result}"),
        };
    }

    match action {
        "plan_trip" => {
            let dest = data
                .pointer("/destination/name")
                .and_then(|v| v.as_str())
                .unwrap_or("destination");
            let guides = data
                .get("guides_created")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let route = data.get("route").and_then(|r| {
                let km = r.get("distance_km")?.as_f64()?;
                Some(format!("{km:.0} km drive"))
            });
            match route {
                Some(r) => format!("Planned trip to {dest} — {guides} guides ({r})"),
                None => format!("Planned trip to {dest} — {guides} guides"),
            }
        }
        "navigate_to" => {
            let dest = data
                .pointer("/navigator/destination")
                .and_then(|v| v.as_str())
                .unwrap_or("destination");
            format!("Navigating to {dest}")
        }
        "create_trip" | "start_trip" | "end_trip" => {
            let name = data
                .pointer("/trip/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if name.is_empty() {
                format!("{action} complete")
            } else {
                format!("{action}: {name}")
            }
        }
        "list_trips" => {
            let n = data
                .get("trips")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            format!("Listed {n} trip(s)")
        }
        "web_search" => {
            // The final reply is generated from these step notes — carry the
            // actual summary + top hits or the model has nothing to answer with.
            let mut note = String::from("Web search completed");
            if let Some(summary) = data
                .get("summary")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                note.push_str(&format!(": {summary}"));
            }
            if let Some(results) = data.get("results").and_then(|v| v.as_array()) {
                for r in results.iter().take(4) {
                    let title = r.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let snippet = r.get("snippet").and_then(|v| v.as_str()).unwrap_or("");
                    if title.is_empty() && snippet.is_empty() {
                        continue;
                    }
                    note.push_str(&format!("\n- {title}: {snippet}"));
                }
            }
            note
        }
        "show_artifact" | "update_artifact" => {
            let title = data
                .pointer("/artifact/title")
                .and_then(|v| v.as_str())
                .unwrap_or("card");
            format!("Updated {title}")
        }
        "generate_diary" => "Diary entry saved".into(),
        "show_plugin" => {
            let name = data
                .get("plugin")
                .and_then(|v| v.as_str())
                .unwrap_or("plugin");
            format!("Showing {name}")
        }
        "plugin_activate" => {
            let name = data.get("plugin").and_then(|v| v.as_str()).unwrap_or("plugin");
            if data.get("already").and_then(|v| v.as_bool()).unwrap_or(false) {
                format!("Plugin {name} was already active")
            } else if let Some(err) = data.get("error").and_then(|v| v.as_str()) {
                format!("Could not activate plugin {name}: {err}")
            } else {
                format!("Activated plugin {name}")
            }
        }
        "plugin_deactivate" => {
            let name = data.get("plugin").and_then(|v| v.as_str()).unwrap_or("plugin");
            if data.get("already").and_then(|v| v.as_bool()).unwrap_or(false) {
                format!("Plugin {name} was already inactive")
            } else if let Some(err) = data.get("error").and_then(|v| v.as_str()) {
                format!("Could not deactivate plugin {name}: {err}")
            } else {
                format!("Deactivated plugin {name}")
            }
        }
        "plugin_deactivate_all" => {
            let n = data.get("deactivated").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            format!("Deactivated {n} plugin(s)")
        }
        // The docs as text the model reads, not an escaped JSON string; a
        // plugin's docs are appended by the runner.
        "tool_docs" => {
            if let Some(docs) = data.get("docs").and_then(|v| v.as_str()) {
                let name = data.get("name").and_then(|v| v.as_str()).unwrap_or("?");
                format!("Full docs of {name}:\n{docs}")
            } else if let Some(plugin) = data.get("plugin").and_then(|v| v.as_str()) {
                format!("Full docs of plugin {plugin} follow.")
            } else {
                "tool_docs complete".to_string()
            }
        }
        "list_plugins" => {
            let lines: Vec<String> = data
                .get("plugins")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|p| {
                            let n = p.get("name").and_then(|v| v.as_str()).unwrap_or("?");
                            let d = p.get("description").and_then(|v| v.as_str()).unwrap_or("");
                            let a = p.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
                            format!("{n} ({}) — {d}", if a { "active" } else { "inactive" })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if lines.is_empty() {
                "No plugins installed".into()
            } else {
                format!("Plugins:\n{}", lines.join("\n"))
            }
        }
        "youtube_search" => {
            // Carry the top hits into the conversation like web_search does.
            let mut note = String::from("YouTube results");
            if let Some(results) = data.get("results").and_then(|v| v.as_array()) {
                for r in results.iter().take(4) {
                    let title = r.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let channel = r.get("channel").and_then(|v| v.as_str()).unwrap_or("");
                    if title.is_empty() {
                        continue;
                    }
                    note.push_str(&format!("\n- {title} — {channel}"));
                }
            }
            note
        }
        "youtube_play" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("video");
            format!("Playing {title} on YouTube")
        }
        "calc_read" => {
            // Carry the cell values into the conversation as readable lines so
            // the model can compute from them without re-serializing JSON.
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("spreadsheet");
            let mut note = format!("Spreadsheet \"{title}\"");
            if let Some(cells) = data.get("cells").and_then(|v| v.as_object()) {
                let mut entries: Vec<(String, String)> = cells
                    .iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect();
                entries.sort_by(|a, b| cell_ref_order(&a.0).cmp(&cell_ref_order(&b.0)));
                for (cell, value) in entries.iter() {
                    note.push_str(&format!("\n{cell}: {value}"));
                }
            }
            note
        }
        "calc_write" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("spreadsheet");
            let n = data.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
            format!("Wrote {n} cells to \"{title}\"")
        }
        "calc_clear" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("spreadsheet");
            let n = data.get("cleared").and_then(|v| v.as_u64()).unwrap_or(0);
            format!("Cleared {n} cells from \"{title}\"")
        }
        "calc_create" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled");
            format!("Created spreadsheet \"{title}\"")
        }
        "calc_delete" => "Spreadsheet deleted".into(),
        "desktop_fullscreen" => {
            let name = data.get("plugin").and_then(|v| v.as_str()).unwrap_or("window");
            if data.get("fullscreen").and_then(|v| v.as_bool()).unwrap_or(true) {
                format!("Fullscreened {name}")
            } else {
                format!("Restored {name} from fullscreen")
            }
        }
        "desktop_focus" => {
            let name = data.get("plugin").and_then(|v| v.as_str()).unwrap_or("window");
            format!("Focused {name}")
        }
        "workspace_create" => "Created a new workspace".into(),
        "workspace_remove" => "Removed the current workspace".into(),
        "workspace_switch" => {
            let to = data.get("workspace").and_then(|v| v.as_str()).unwrap_or("next");
            if to == "next" || to == "prev" {
                format!("Switched to the {to} workspace")
            } else {
                format!("Switched to workspace {}", workspace_display_number(to))
            }
        }
        "workspace_move" => {
            let name = data.get("plugin").and_then(|v| v.as_str()).unwrap_or("window");
            let to = data.get("workspace").and_then(|v| v.as_str()).unwrap_or("new");
            if to == "new" {
                format!("Moved {name} to a new workspace")
            } else {
                format!("Moved {name} to workspace {}", workspace_display_number(to))
            }
        }
        // ── Mail ─────────────────────────────────────────────────────────
        "mail_read" => {
            let subject = data.get("subject").and_then(|v| v.as_str()).unwrap_or("(no subject)");
            let from = data.get("from").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            let date = data.get("date").and_then(|v| v.as_str()).unwrap_or("");
            let text = data.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let html = data.get("html").and_then(|v| v.as_str()).unwrap_or("");
            let attachments = data.get("attachments").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.get("filename").and_then(|f| f.as_str())).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            let body = if !text.trim().is_empty() { text } else { html };
            let mut note = format!("Email from {from} ({date}): {subject}\n\n{body}");
            if !attachments.is_empty() {
                note.push_str(&format!("\n\nAttachments: {attachments}"));
            }
            note
        }
        "mail_list" => {
            let folder = data.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let mut note = format!("Messages in {folder}:");
            if let Some(msgs) = data.get("messages").and_then(|v| v.as_array()) {
                for m in msgs {
                    let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let subject = m.get("subject").and_then(|v| v.as_str()).unwrap_or("(no subject)");
                    let from = m.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let date = m.get("date").and_then(|v| v.as_str()).unwrap_or("");
                    note.push_str(&format!("\n- id={id} | {subject} | {from} | {date}"));
                }
            }
            note
        }
        "mail_status" => {
            let accounts = data.get("accounts").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.get("email").and_then(|e| e.as_str())).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            format!("Mail accounts: {accounts}")
        }
        "mail_search" => {
            let query = data.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let folder = data.get("folder").and_then(|v| v.as_str()).unwrap_or("INBOX");
            let mut note = format!("Search results for \"{query}\" in {folder}:");
            if let Some(msgs) = data.get("messages").and_then(|v| v.as_array()) {
                for m in msgs {
                    let id = m.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let subject = m.get("subject").and_then(|v| v.as_str()).unwrap_or("(no subject)");
                    let from = m.get("from").and_then(|v| v.as_str()).unwrap_or("");
                    let date = m.get("date").and_then(|v| v.as_str()).unwrap_or("");
                    note.push_str(&format!("\n- id={id} | {subject} | {from} | {date}"));
                }
            }
            note
        }
        // ── Word ─────────────────────────────────────────────────────────
        "doc_read" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("document");
            let doc_id = data.get("doc_id").and_then(|v| v.as_str()).unwrap_or("");
            let content = data.get("content").and_then(|v| v.as_str()).unwrap_or("");
            format!("Document \"{title}\" (id={doc_id}):\n{content}")
        }
        "doc_list" => {
            let mut note = String::from("Documents:");
            if let Some(docs) = data.get("documents").and_then(|v| v.as_array()) {
                for d in docs {
                    let id = d.get("doc_id").and_then(|v| v.as_str()).unwrap_or("");
                    let title = d.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let updated = d.get("updated_at").and_then(|v| v.as_str()).unwrap_or("");
                    note.push_str(&format!("\n- id={id} | {title} | {updated}"));
                }
            }
            note
        }
        "doc_create" | "doc_write" | "doc_edit" | "doc_append" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled");
            let doc_id = data.get("doc_id").and_then(|v| v.as_str()).unwrap_or("");
            format!("{action} document \"{title}\" (id={doc_id})")
        }
        // ── Impress ──────────────────────────────────────────────────────
        "slide_read" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("presentation");
            let deck_id = data.get("deck_id").and_then(|v| v.as_str()).unwrap_or("");
            let slides = data.get("slides").cloned().unwrap_or_else(|| json!({}));
            format!("Presentation \"{title}\" (id={deck_id}):\n{slides}")
        }
        "slide_list" => {
            let mut note = String::from("Presentations:");
            if let Some(decks) = data.get("presentations").and_then(|v| v.as_array()) {
                for d in decks {
                    let id = d.get("deck_id").and_then(|v| v.as_str()).unwrap_or("");
                    let title = d.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let count = d.get("slide_count").and_then(|v| v.as_u64()).unwrap_or(0);
                    note.push_str(&format!("\n- id={id} | {title} | {count} slides"));
                }
            }
            note
        }
        "slide_create" | "slide_write" | "slide_edit" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("Untitled");
            let deck_id = data.get("deck_id").and_then(|v| v.as_str()).unwrap_or("");
            format!("{action} presentation \"{title}\" (id={deck_id})")
        }
        // ── Studio ───────────────────────────────────────────────────────
        "studio_get" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("track");
            let track_id = data.get("track_id").and_then(|v| v.as_str()).unwrap_or("");
            let config = data.get("config").cloned().unwrap_or_else(|| json!({}));
            format!("Track \"{title}\" (id={track_id}):\n{config}")
        }
        "studio_list" => {
            let mut note = String::from("Studio tracks:");
            if let Some(tracks) = data.get("tracks").and_then(|v| v.as_array()) {
                for t in tracks {
                    let id = t.get("track_id").and_then(|v| v.as_str()).unwrap_or("");
                    let title = t.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let bpm = t.get("bpm").and_then(|v| v.as_u64()).unwrap_or(0);
                    note.push_str(&format!("\n- id={id} | {title} | {bpm} BPM"));
                }
            }
            note
        }
        "studio_create" | "studio_render" | "studio_update" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("track");
            let track_id = data.get("track_id").and_then(|v| v.as_str()).unwrap_or("");
            format!("{action} track \"{title}\" (id={track_id})")
        }
        "studio_arrangement_get" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("arrangement");
            let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("");
            format!(
                "Arrangement \"{title}\" (id={id}):\n{}",
                serde_json::to_string(data).unwrap_or_default()
            )
        }
        "studio_arrangement_list" => {
            let mut note = String::from("Arrangements:");
            if let Some(arrs) = data.get("arrangements").and_then(|v| v.as_array()) {
                for a in arrs {
                    let id = a.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let title = a.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    note.push_str(&format!("\n- id={id} | {title}"));
                }
            }
            note
        }
        "studio_arrangement_save" => {
            let title = data.get("title").and_then(|v| v.as_str()).unwrap_or("arrangement");
            let id = data.get("id").and_then(|v| v.as_str()).unwrap_or("");
            format!("Saved arrangement \"{title}\" (id={id})")
        }
        "studio_preset_list" => {
            let mut note = String::from("Presets:");
            if let Some(presets) = data.get("presets").and_then(|v| v.as_array()) {
                for p in presets {
                    let id = p.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let kind = p.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    note.push_str(&format!("\n- id={id} | {kind} | {name}"));
                }
            }
            note
        }
        // The dialog actions (`plugin_dev::dialog`) say in words what the user
        // decided and what to do next: that sentence is the result.
        "ask_user" | "plan_propose" | "plugin_dev_start"
            if data.get("note").and_then(|v| v.as_str()).is_some() =>
        {
            data.get("note").and_then(|v| v.as_str()).unwrap_or_default().to_string()
        }
        // A builder command leads with its verdict in words ("3 errors to
        // fix"), then gives the details the verdict refers to.
        builder
            if crate::services::plugin_dev::module_of(builder).is_some()
                && data.get("note").and_then(|v| v.as_str()).is_some() =>
        {
            let note = data.get("note").and_then(|v| v.as_str()).unwrap_or_default();
            let mut details = data.clone();
            if let Some(map) = details.as_object_mut() {
                map.remove("note");
            }
            let ser = serde_json::to_string(&details).unwrap_or_default();
            if ser == "{}" {
                format!("{builder}: {note}")
            } else {
                format!("{builder}: {note}\n{ser}")
            }
        }
        _ => {
            // Unknown/plugin tools: the outcome DATA is the result — hand the
            // FULL payload to the model so nothing is lost.
            let ser = serde_json::to_string(data).unwrap_or_default();
            if ser.is_empty() || ser == "{}" {
                format!("{action} complete")
            } else {
                format!("{action} complete: {ser}")
            }
        }
    }
}

/// Workspace indices travel 0-based in tool data; show them 1-based to the user.
fn workspace_display_number(raw: &str) -> u32 {
    raw.parse::<u32>().map(|n| n + 1).unwrap_or(1)
}

/// Sort key for A1-style cell refs: row-major (A1, B1, … A2, B2, …).
fn cell_ref_order(cell_ref: &str) -> (u32, u32) {
    let bytes = cell_ref.as_bytes();
    let mut i = 0;
    let mut col: u32 = 0;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        col = col * 26 + (bytes[i].to_ascii_uppercase() - b'A' + 1) as u32;
        i += 1;
    }
    let row: u32 = cell_ref[i..].parse().unwrap_or(0);
    (row, col)
}

/// A UI status line: the catalogue key the web client resolves, plus the
/// English `text` it falls back to (also what tests and logs read). Keys live
/// in `web/i18n/*.json` under the `step.` namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepText {
    pub key: &'static str,
    pub text: &'static str,
}

impl StepText {
    pub const fn new(key: &'static str, text: &'static str) -> Self {
        Self { key, text }
    }
}

pub fn step_label_for_action(action: &str) -> StepText {
    match action {
        "plan_trip" => StepText::new("step.planningTrip", "Planning your trip…"),
        "navigate_to" => StepText::new("step.startingNavigation", "Starting navigation…"),
        "web_search" => StepText::new("step.searchingWeb", "Searching the web…"),
        "create_trip" => StepText::new("step.creatingTrip", "Creating trip…"),
        "start_trip" => StepText::new("step.startingTrip", "Starting trip…"),
        "end_trip" => StepText::new("step.endingTrip", "Ending trip…"),
        "list_trips" => StepText::new("step.loadingTrips", "Loading trips…"),
        "generate_diary" => StepText::new("step.writingDiary", "Writing diary…"),
        "show_artifact" | "update_artifact" => StepText::new("step.updatingGuide", "Updating guide…"),
        "show_plugin" => StepText::new("step.openingPlugin", "Opening plugin…"),
        "generate_image" => StepText::new("step.renderingImage", "Rendering image…"),
        "generate_song" => StepText::new("step.composingSong", "Composing the song…"),
        "plugin_activate" => StepText::new("step.activatingPlugin", "Activating plugin…"),
        "plugin_deactivate" => StepText::new("step.deactivatingPlugin", "Deactivating plugin…"),
        "plugin_deactivate_all" => StepText::new("step.closingAllPlugins", "Closing all plugins…"),
        "list_plugins" => StepText::new("step.checkingPlugins", "Checking plugins…"),
        "desktop_fullscreen" => StepText::new("step.fullscreening", "Going full screen…"),
        "desktop_focus" => StepText::new("step.focusingWindow", "Bringing the window to front…"),
        "workspace_create" => StepText::new("step.newWorkspace", "Creating workspace…"),
        "workspace_remove" => StepText::new("step.removingWorkspace", "Removing workspace…"),
        "workspace_switch" => StepText::new("step.switchingWorkspace", "Switching workspace…"),
        "workspace_move" => StepText::new("step.movingWindow", "Moving window…"),
        "youtube_search" => StepText::new("step.searchingYoutube", "Searching YouTube…"),
        "youtube_play" => StepText::new("step.playingYoutube", "Playing on YouTube…"),
        "calc_create" => StepText::new("step.creatingSpreadsheet", "Creating spreadsheet…"),
        "calc_write" => StepText::new("step.writingCells", "Writing cells…"),
        "calc_clear" => StepText::new("step.clearingSpreadsheet", "Clearing spreadsheet…"),
        "calc_read" => StepText::new("step.readingSpreadsheet", "Reading spreadsheet…"),
        "calc_list" => StepText::new("step.listingSpreadsheets", "Listing spreadsheets…"),
        "calc_delete" => StepText::new("step.deletingSpreadsheet", "Deleting spreadsheet…"),
        "slide_create" => StepText::new("step.buildingSlides", "Building slides…"),
        "slide_write" => StepText::new("step.writingSlides", "Writing slides…"),
        "slide_edit" => StepText::new("step.editingSlides", "Editing slides…"),
        "slide_read" => StepText::new("step.readingSlides", "Reading slides…"),
        "slide_list" => StepText::new("step.listingPresentations", "Listing presentations…"),
        "slide_delete" => StepText::new("step.deletingPresentation", "Deleting presentation…"),
        "workspaces_unavailable" => StepText::new("step.workspacesUnavailable", "Workspaces are unavailable on this screen"),
        "ask_user" => StepText::new("step.askingUser", "Waiting for your answer…"),
        "plan_propose" => StepText::new("step.proposingPlan", "Waiting for you to review the plan…"),
        "plugin_dev_start" => StepText::new("step.startingPluginBuilder", "Opening the plugin builder…"),
        "plugin_dev_new" => StepText::new("step.creatingPlugin", "Creating the plugin…"),
        "plugin_dev_write" | "plugin_dev_patch" | "plugin_dev_delete" => {
            StepText::new("step.editingPlugin", "Editing the plugin…")
        }
        "check_all" | "check_manifest" | "check_web" | "check_i18n" | "check_migrations"
        | "check_conflicts" => StepText::new("step.checkingPlugin", "Checking the plugin…"),
        "rust_build" => StepText::new("step.buildingPlugin", "Compiling the plugin…"),
        "py_check" => StepText::new("step.checkingPlugin", "Checking the plugin…"),
        "rust_test" | "py_test" => StepText::new("step.testingPlugin", "Starting the plugin to test it…"),
        "plugin_dev_pack" => StepText::new("step.packingPlugin", "Packing the plugin…"),
        "plugin_dev_install" => StepText::new("step.installingPlugin", "Installing the plugin…"),
        "plugin_dev_open" => StepText::new("step.openingPluginSources", "Opening the plugin's files…"),
        "plugin_dev_rollback" => StepText::new("step.rollingBackPlugin", "Putting the previous version back…"),
        "plugin_dev_uninstall" => StepText::new("step.uninstallingPlugin", "Uninstalling the plugin…"),
        "plugin_dev_call" | "plugin_dev_http" => StepText::new("step.tryingPlugin", "Trying the plugin…"),
        "rust_lint" => StepText::new("step.lintingPlugin", "Reviewing the code…"),
        _ => StepText::new("step.working", "Working…"),
    }
}

/// Stable-per-action pick from a small phrase list, so a given tool keeps the
/// same personality across runs instead of flickering between quips.
fn stable_pick(action: &str, labels: &'static [StepText]) -> StepText {
    let mut h: u32 = 2166136261;
    for b in action.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    labels[(h as usize) % labels.len()]
}

/// Rotating openers: the UI is voice-first, so they stay short, human and a
/// little playful — never a status code.
const THINKING_LABELS: &[StepText] = &[
    StepText::new("step.thinking.1", "Thinking…"),
    StepText::new("step.thinking.2", "On it…"),
    StepText::new("step.thinking.3", "Brewing…"),
    StepText::new("step.thinking.4", "Digging in…"),
    StepText::new("step.thinking.5", "Working on it…"),
    StepText::new("step.thinking.6", "Hold that thought…"),
    StepText::new("step.thinking.7", "Cooking…"),
    StepText::new("step.thinking.8", "Let me see…"),
];

/// Fallback "done" quips for actions without a line of their own.
const DONE_QUIPS: &[StepText] = &[
    StepText::new("step.quip.allSet", "All set"),
    StepText::new("step.quip.doneAndDusted", "Done and dusted"),
    StepText::new("step.quip.easyPeasy", "Easy peasy"),
    StepText::new("step.quip.considerItDone", "Consider it done"),
    StepText::new("step.quip.sorted", "Sorted"),
    StepText::new("step.quip.taDa", "Ta-da"),
    StepText::new("step.quip.noSweat", "No sweat"),
    StepText::new("step.quip.andDone", "And… done"),
];

/// Short, friendly failure lines.
const FAILED_LABELS: &[StepText] = &[
    StepText::new("step.failed.didntWork", "That didn't work"),
    StepText::new("step.failed.hitASnag", "Hit a snag"),
    StepText::new("step.failed.slipped", "That one slipped"),
    StepText::new("step.failed.couldntPullOff", "Couldn't pull that off"),
];

/// Rotating opener shown the instant a request starts.
pub fn thinking_label() -> StepText {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    THINKING_LABELS[NEXT.fetch_add(1, Ordering::Relaxed) % THINKING_LABELS.len()]
}

/// Human "finished" line for the UI bubble. The model still receives the FULL
/// tool note (`describe_tool_step`) — this is only what the user reads, so it
/// must never be raw JSON. Plugin tools answer with their own `Tool::humanize`;
/// this map covers the core actions and the fallback.
pub fn done_label_for_action(action: &str) -> StepText {
    match action {
        "plan_trip" => StepText::new("step.done.planTrip", "Trip's ready"),
        "navigate_to" => StepText::new("step.done.navigateTo", "On our way"),
        "web_search" => StepText::new("step.done.webSearch", "Found it"),
        "create_trip" => StepText::new("step.done.createTrip", "Trip created"),
        "start_trip" => StepText::new("step.done.startTrip", "Trip started"),
        "end_trip" => StepText::new("step.done.endTrip", "Trip wrapped"),
        "list_trips" => StepText::new("step.done.listTrips", "Trips listed"),
        "generate_diary" => StepText::new("step.done.generateDiary", "Diary written"),
        "show_artifact" | "update_artifact" => StepText::new("step.done.updateArtifact", "Card ready"),
        "show_plugin" => StepText::new("step.done.showPlugin", "Window open"),
        "generate_image" => StepText::new("step.done.generateImage", "Image ready"),
        "generate_song" => StepText::new("step.done.generateSong", "Song ready"),
        "plugin_activate" => StepText::new("step.done.pluginActivate", "Plugin on"),
        "plugin_deactivate" => StepText::new("step.done.pluginDeactivate", "Plugin off"),
        "plugin_deactivate_all" => StepText::new("step.done.pluginDeactivateAll", "All closed"),
        "list_plugins" => StepText::new("step.done.listPlugins", "Plugins listed"),
        "desktop_fullscreen" => StepText::new("step.done.desktopFullscreen", "Full screen"),
        "desktop_focus" => StepText::new("step.done.desktopFocus", "Brought to front"),
        "workspace_create" => StepText::new("step.done.workspaceCreate", "Workspace made"),
        "workspace_remove" => StepText::new("step.done.workspaceRemove", "Workspace gone"),
        "workspace_switch" => StepText::new("step.done.workspaceSwitch", "Switched"),
        "workspace_move" => StepText::new("step.done.workspaceMove", "Window moved"),
        "youtube_search" => StepText::new("step.done.youtubeSearch", "Found videos"),
        "youtube_play" => StepText::new("step.done.youtubePlay", "Now playing"),
        "calc_create" => StepText::new("step.done.calcCreate", "Sheet ready"),
        "calc_write" => StepText::new("step.done.calcWrite", "Cells written"),
        "calc_clear" => StepText::new("step.done.calcClear", "Sheet cleared"),
        "calc_read" => StepText::new("step.done.calcRead", "Sheet read"),
        "calc_list" => StepText::new("step.done.calcList", "Sheets listed"),
        "calc_delete" => StepText::new("step.done.calcDelete", "Sheet gone"),
        "slide_create" => StepText::new("step.done.slideCreate", "Deck ready"),
        "slide_write" => StepText::new("step.done.slideWrite", "Slides written"),
        "slide_edit" => StepText::new("step.done.slideEdit", "Slides edited"),
        "slide_read" => StepText::new("step.done.slideRead", "Deck read"),
        "slide_list" => StepText::new("step.done.slideList", "Decks listed"),
        "slide_delete" => StepText::new("step.done.slideDelete", "Deck gone"),
        "ask_user" => StepText::new("step.done.askUser", "Got your answer"),
        "plan_propose" => StepText::new("step.done.planPropose", "Plan reviewed"),
        "plugin_dev_start" => StepText::new("step.done.pluginDevStart", "Plugin builder ready"),
        _ => stable_pick(action, DONE_QUIPS),
    }
}

/// Short, friendly failure line for the UI bubble.
pub fn failed_label_for_action(action: &str) -> StepText {
    stable_pick(action, FAILED_LABELS)
}

pub fn messages_char_count(messages: &[(String, String)]) -> usize {
    messages.iter().map(|(_, c)| c.len()).sum()
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_turn_context_rides_with_the_message_and_names_the_zone() {
        let today = today_line();
        assert!(today.contains("UTC"), "{today}");
        let msgs = build_planning_messages("SYSTEM", "## Context\nnow", "Ciao");
        assert_eq!(msgs[0].1, "SYSTEM");
        assert!(msgs[1].1.starts_with("## Context\nnow"));
        assert!(msgs[1].1.ends_with("## The user's message\nCiao"));
        assert_eq!(build_planning_messages("S", "  ", "Ciao")[1].1, "Ciao");
        // The continuation system has no clock and no history: it is the same
        // on every turn, so a server can keep it cached.
        let a = build_continuation_system("Laura", "it", "normal", "", false, false);
        assert!(!a.contains("Today is"));
        let msgs = build_continuation_messages(
            "Laura", "it", "normal", "Ciao", &[], "", &[("user".into(), "prima".into())], false, false,
        );
        assert_eq!(msgs[0].1, a);
        assert!(msgs[1].1.contains("user: prima") && msgs[1].1.contains("Today is"));
    }

    #[test]
    fn the_reply_language_closes_both_prompts_by_name() {
        assert!(language_rule("it").contains("Write your reply in Italian"));
        let cont = build_continuation_system("Laura", "it", "normal", "", false, false);
        assert!(cont.contains("Language: Italian."));
        assert!(cont.trim_end().ends_with(language_rule("it").trim_end()));
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn continuation_omits_full_skill_doc() {
        let msgs = build_continuation_messages(
            "Shiny",
            "en",
            "single",
            "Plan Rome",
            &["Step 1".into()],
            "traveler: Trip tracking",
            &[],
            false,
            false,
        );
        // Slim prompt: the full tool reference must NOT be repeated.
        assert!(!msgs[0].1.contains("## Tool call format"));
        // The full reference is thousands of characters; the slim prompt
        // stays well under that, the plugin builder's one line included.
        assert!(msgs[0].1.len() < 1400, "{}", msgs[0].1.len());
        assert!(msgs.iter().any(|(_, c)| c.contains("[Done]")));
    }

    #[test]
    fn continuation_without_plugins_omits_hint() {
        let msgs = build_continuation_messages("Shiny", "en", "single", "Hi", &[], "", &[], false, false);
        assert!(!msgs[0].1.contains("Plugin windows"));
    }

    #[test]
    fn every_continuation_says_plugins_can_be_built() {
        for hint in ["", "word: Word processor"] {
            let msgs = build_continuation_messages("Shiny", "en", "single", "Hi", &[], hint, &[], false, false);
            assert!(msgs[0].1.contains("plugin_dev_start"), "{hint:?}: {}", msgs[0].1);
        }
    }

    #[test]
    fn continuation_voice_reply_is_spoken_prose() {
        let voice = build_continuation_messages("Shiny", "en", "single", "Hi", &[], "", &[], true, false);
        assert!(voice[0].1.contains("read aloud"), "voice rule missing: {}", voice[0].1);
        let text = build_continuation_messages("Shiny", "en", "single", "Hi", &[], "", &[], false, false);
        assert!(!text[0].1.contains("read aloud"), "voice rule leaked into text mode");
    }

    #[test]
    fn continuation_always_carries_document_confirmation_rule() {
        let text = build_continuation_messages("Shiny", "en", "single", "Hi", &[], "", &[], false, false);
        assert!(text[0].1.contains("Do NOT restate"), "doc rule missing: {}", text[0].1);
    }

    #[test]
    fn correction_block_only_applies_to_corrections() {
        assert!(correction_block(false).is_empty());
        let block = correction_block(true);
        assert!(block.contains("corrects the previous request"));
        assert!(block.contains("Do not repeat"));
        // It has to ride along in the continuation prompt too: the final reply
        // after tool calls is generated from that one, not the planning prompt.
        let corrected = build_continuation_messages(
            "Shiny", "en", "single", "No, Milano", &[], "", &[], true, true,
        );
        assert!(corrected[0].1.contains("corrects the previous request"));
        let plain = build_continuation_messages(
            "Shiny", "en", "single", "No, Milano", &[], "", &[], true, false,
        );
        assert!(!plain[0].1.contains("corrects the previous request"));
    }

    #[test]
    fn voice_style_block_only_applies_to_voice() {
        assert!(voice_style_block(false).is_empty());
        let block = voice_style_block(true);
        assert!(block.contains("No markdown"));
        assert!(LONG_FORM_BLOCK.contains("COMPLETE, detailed content"));
        assert!(LONG_FORM_BLOCK.contains("NEVER restate"));
    }

    #[test]
    fn ui_step_labels_are_human_and_never_json() {
        assert_eq!(done_label_for_action("web_search").text, "Found it");
        assert_eq!(done_label_for_action("plugin_activate").text, "Plugin on");
        // Unknown/plugin actions get a short, STABLE quip — no JSON, no
        // machine identifiers leaking into the speech bubble.
        let quip = done_label_for_action("studio_catalog");
        assert!(!quip.text.contains('{') && !quip.text.contains('_'), "raw action leaked: {}", quip.text);
        assert_eq!(quip, done_label_for_action("studio_catalog"));
        assert!(!failed_label_for_action("studio_catalog").text.contains('_'));
    }

    #[test]
    fn ui_step_keys_are_unique_catalogue_keys() {
        // Every key must exist in the reference catalogue (web/i18n/en.json)
        // with exactly this English — a typo would otherwise show the raw key
        // in the status bubble.
        let path = format!("{}/web/i18n/en.json", env!("CARGO_MANIFEST_DIR"));
        let en: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path).expect("web/i18n/en.json is readable"),
        )
        .expect("en.json parses");
        let catalogue = |step: StepText| {
            assert_eq!(
                en.get(step.key).and_then(|v| v.as_str()),
                Some(step.text),
                "catalogue entry for {}",
                step.key
            );
        };

        let mut labels: Vec<StepText> = Vec::new();
        let actions = [
            "plan_trip", "navigate_to", "web_search", "create_trip", "start_trip", "end_trip",
            "list_trips", "generate_diary", "show_artifact", "update_artifact", "show_plugin",
            "generate_image", "generate_song", "plugin_activate", "plugin_deactivate",
            "plugin_deactivate_all", "list_plugins", "desktop_fullscreen", "desktop_focus",
            "workspace_create", "workspace_remove", "workspace_switch", "workspace_move",
            "youtube_search", "youtube_play", "calc_create", "calc_write", "calc_clear", "calc_read",
            "calc_list", "calc_delete", "slide_create", "slide_write", "slide_edit", "slide_read",
            "slide_list", "slide_delete", "workspaces_unavailable", "ask_user", "plan_propose",
            "plugin_dev_start", "plugin_dev_new", "plugin_dev_write", "check_all", "check_web", "rust_build", "py_check", "py_test", "plugin_dev_open", "plugin_dev_rollback",
            "plugin_dev_uninstall", "plugin_dev_call", "rust_lint",
            "plugin_dev_pack", "plugin_dev_install", "something_unknown",
        ];
        for action in actions {
            let step = step_label_for_action(action);
            let done = done_label_for_action(action);
            assert!(step.key.starts_with("step."), "{action}: {}", step.key);
            assert!(done.key.starts_with("step."), "{action}: {}", done.key);
            assert!(!step.text.is_empty() && !done.text.is_empty(), "{action}: empty text");
            catalogue(step);
            catalogue(done);
            labels.push(step);
            labels.push(done);
        }
        labels.extend(THINKING_LABELS.iter().chain(DONE_QUIPS).chain(FAILED_LABELS).copied());
        for label in [thinking_label(), thinking_label()] {
            assert!(label.key.starts_with("step.thinking."), "{}", label.key);
        }

        // Same key ⇒ same text (aliases like show_artifact/update_artifact
        // share a label on purpose), and inside the step namespace no two keys
        // hide behind one English — the server's error translator maps an
        // English message back to a key, so an ambiguous value is a bug.
        let mut by_key: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        let mut by_text: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        for label in labels {
            match by_key.get(label.key) {
                Some(text) => assert_eq!(*text, label.text, "key {} carries two texts", label.key),
                None => {
                    by_key.insert(label.key, label.text);
                }
            }
            if label.key != "step.working" {
                match by_text.get(label.text) {
                    Some(key) => assert_eq!(
                        *key, label.key,
                        "English {:?} maps to both {} and {}",
                        label.text, key, label.key
                    ),
                    None => {
                        by_text.insert(label.text, label.key);
                    }
                }
            }
        }
    }

    #[test]
    fn thinking_label_rotates_and_stays_short() {
        let first = thinking_label();
        let second = thinking_label();
        assert_ne!(first, second, "the opener should rotate between runs");
        for label in [first, second] {
            assert!(label.text.chars().count() <= 24, "too long for the bubble: {}", label.text);
        }
    }

    #[test]
    fn plan_trip_step_mentions_guides_not_geometry() {
        let data = json!({
            "destination": { "name": "Rome" },
            "guides_created": 4,
            "route": { "distance_km": 120.0, "geometry_points": 9000 }
        });
        let step = describe_tool_step("plan_trip", "ok", &data);
        assert!(step.contains("4 guides"));
        assert!(!step.contains("9000"));
    }

    /// A step that was REFUSED (focus mode, a phone-only screen) must carry the
    /// reason: the model has to be able to tell the user what to do instead.
    #[test]
    fn non_ok_steps_carry_their_reason() {
        let refused = describe_tool_step(
            "show_plugin",
            "unavailable",
            &json!({ "error": "focus mode is on: only web search and the focused plugins (files) can run this turn" }),
        );
        assert!(refused.contains("focus mode is on"), "{refused}");
        assert!(refused.contains("files"), "{refused}");

        let phone = describe_tool_step("workspace_create", "unavailable", &json!({ "reason": "workspaces are off on this screen" }));
        assert!(phone.contains("workspaces are off on this screen"), "{phone}");

        // No message: the status word alone is still better than nothing.
        assert_eq!(describe_tool_step("calc_eval", "unavailable", &json!({})), "calc_eval: unavailable");
    }

    #[test]
    fn web_search_step_carries_summary_and_top_hits() {
        let data = json!({
            "summary": "Paris is the capital of France.",
            "results": [
                { "title": "Paris - Wikipedia", "snippet": "The capital and largest city of France." },
                { "title": "Britannica", "snippet": "Capital city of France." },
                { "title": "Mappr", "snippet": "What is the capital of France?" }
            ]
        });
        let step = describe_tool_step("web_search", "ok", &data);
        assert!(step.contains("Paris is the capital of France."), "summary missing: {step}");
        assert!(step.contains("Paris - Wikipedia"), "top hit missing: {step}");
        assert!(step.contains("Britannica"), "second hit missing: {step}");
        assert!(step.contains("What is the capital of France?"), "third hit missing: {step}");
    }

    #[test]
    fn plugin_activate_step_mentions_plugin_name() {
        let step = describe_tool_step("plugin_activate", "ok", &json!({ "plugin": "radio", "enabled": true, "already": false }));
        assert!(step.contains("Activated plugin radio"), "activate note: {step}");

        let step = describe_tool_step("plugin_activate", "ok", &json!({ "plugin": "radio", "already": true }));
        assert!(step.contains("already active"), "already-active note: {step}");

        let step = describe_tool_step("plugin_activate", "error", &json!({ "error": "plugin 'nope' is not installed" }));
        assert!(step.contains("not installed"), "error note: {step}");
    }

    #[test]
    fn plugin_deactivate_and_list_steps() {
        let step = describe_tool_step("plugin_deactivate", "ok", &json!({ "plugin": "word", "enabled": false, "already": false }));
        assert!(step.contains("Deactivated plugin word"), "deactivate note: {step}");

        let step = describe_tool_step(
            "list_plugins",
            "ok",
            &json!({ "plugins": [
                { "name": "radio", "active": true, "description": "Internet radio" },
                { "name": "hello", "active": false, "description": "Demo plugin" }
            ]}),
        );
        assert!(step.contains("radio (active)"), "list note: {step}");
        assert!(step.contains("hello (inactive)"), "list note: {step}");
    }

    #[test]
    fn continuation_hint_teaches_activation() {
        let msgs = build_continuation_messages(
            "Shiny",
            "en",
            "single",
            "Play radio",
            &[],
            "radio: Internet radio (inactive)",
            &[],
            false,
            false,
        );
        assert!(msgs[0].1.contains("plugin_activate"), "hint should teach activation: {}", msgs[0].1);
    }

    #[test]
    fn youtube_search_step_carries_top_hits() {
        let data = json!({
            "results": [
                { "title": "Never Gonna Give You Up", "channel": "Rick Astley" },
                { "title": "Rick Astley live", "channel": "Rick Astley Official" }
            ]
        });
        let step = describe_tool_step("youtube_search", "ok", &data);
        assert!(step.contains("YouTube results"), "missing header: {step}");
        assert!(step.contains("Never Gonna Give You Up"), "missing hit: {step}");
        assert!(step.contains("Rick Astley"), "missing channel: {step}");
    }

    #[test]
    fn youtube_play_step_mentions_title() {
        let step = describe_tool_step("youtube_play", "ok", &json!({ "video_id": "abc", "title": "Rick Astley - Never Gonna Give You Up" }));
        assert!(step.contains("Playing Rick Astley"), "play note: {step}");
        assert_eq!(step_label_for_action("youtube_play").text, "Playing on YouTube…");
    }

    #[test]
    fn desktop_workspace_steps_are_human_and_1_based() {
        // Move-to-new is the "organize the desktop" path.
        let step = describe_tool_step("workspace_move", "ok", &json!({ "plugin": "radio", "workspace": "new" }));
        assert!(step.contains("Moved radio to a new workspace"), "new-workspace note: {step}");

        // Numeric workspace ids are 0-based in data but shown 1-based.
        let step = describe_tool_step("workspace_move", "ok", &json!({ "plugin": "calc", "workspace": "0" }));
        assert!(step.contains("workspace 1"), "1-based note: {step}");

        let step = describe_tool_step("workspace_switch", "ok", &json!({ "workspace": "1" }));
        assert!(step.contains("workspace 2"), "switch note: {step}");

        let step = describe_tool_step("workspace_switch", "ok", &json!({ "workspace": "next" }));
        assert!(step.contains("next workspace"), "next note: {step}");
    }
}
