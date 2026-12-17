//! `plugin_dev_look`: the installed plugin's window, opened off screen by the
//! page at a phone's size and a desktop window's size, and measured.
//!
//! The page only measures (what sticks out, what is too small to tap, what a
//! tap cannot reach, what errors came up); the judging is here, so every model
//! reads the same plain findings whether or not it can see images.

use std::time::Duration;

use serde_json::{json, Value};

use crate::services::agent_cancel::CancelHandle;
use crate::services::ask::{AskContent, AskGate, AskKind, AskLine, AskOutcome};

/// How long the page gets to load the window twice and measure it.
const PROBE_WAIT: Duration = Duration::from_secs(40);

/// Smallest side a control should have to be tapped on a phone.
const MIN_TAP_PX: f64 = 32.0;

/// Ask the page to measure `plugin`'s window. `Err` says why there are no
/// measurements, for the model to pass on.
pub async fn probe(gate: Option<&AskGate>, plugin: &str, cancel: Option<&CancelHandle>) -> Result<Value, String> {
    let Some(gate) = gate.filter(|gate| gate.shows_card()) else {
        return Err("the window can only be measured from the text chat, with the desktop open in a browser or \
                    in the shell. Ask the user to open the window (show_plugin) and say what they see."
            .into());
    };
    let mut content = AskContent::new(AskKind::Probe, AskLine::plain(plugin));
    content.text = plugin.to_string();
    content.allow_text = true;
    content.secret = true;
    match tokio::time::timeout(PROBE_WAIT, gate.ask(content, cancel)).await {
        Ok(AskOutcome::Answered(reply)) => {
            let text = reply.text.unwrap_or_default();
            serde_json::from_str(&text).map_err(|_| "the page sent back measurements that cannot be read.".into())
        }
        Ok(_) => Err("the turn was stopped before the window was measured.".into()),
        Err(_) => Err("no page answered within 40 seconds: the desktop is probably not open in a browser right \
                       now. Ask the user to open the window (show_plugin) and say what they see."
            .into()),
    }
}

/// The problems the measurements show, one line each, written for the model
/// to act on.
pub fn judge(measured: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    for size in ["phone", "desktop"] {
        let Some(view) = measured.get(size) else { continue };
        let w = view.get("w").and_then(Value::as_f64).unwrap_or(0.0);
        let label = format!("{size} ({w:.0} px wide)");
        if let Some(error) = view.get("error").and_then(Value::as_str) {
            problems.push(format!("{label}: the window did not open: {error}. Fix web/plugin.js."));
            continue;
        }
        if view.get("empty").and_then(Value::as_bool) == Some(true) {
            problems.push(format!(
                "{label}: the window shows nothing, no text and no control, after it loaded. Check that mount() \
                 builds the content and that the state route answers."
            ));
        }
        for item in list(view, "overflow") {
            problems.push(format!(
                "{label}: `{}` sticks out {} px past the window's right edge. Use `width: min(…, 100%)`, `1fr` \
                 columns or `flex-wrap`, not fixed widths.",
                field(item, "el"),
                field(item, "px")
            ));
        }
        if size == "phone" {
            for item in list(view, "tiny") {
                let (iw, ih) = (num(item, "w"), num(item, "h"));
                if iw < MIN_TAP_PX || ih < MIN_TAP_PX {
                    problems.push(format!(
                        "{label}: `{}` is {iw:.0}×{ih:.0} px, too small to tap with a finger. Give it at least \
                         36×36 px (padding or min-width/min-height).",
                        field(item, "el")
                    ));
                }
            }
        }
        for item in list(view, "covered") {
            problems.push(format!(
                "{label}: `{}` is covered by `{}`: a tap lands on the cover, not on the control.",
                field(item, "el"),
                field(item, "by")
            ));
        }
        for item in list(view, "noevents") {
            problems.push(format!(
                "{label}: `{}` has `pointer-events: none` (its own or an ancestor's): taps never reach it.",
                item.as_str().unwrap_or("?")
            ));
        }
        for item in list(view, "cut") {
            problems.push(format!(
                "{label}: the text of `{}` is cut off: it is wider than its box.",
                item.as_str().unwrap_or("?")
            ));
        }
        for item in list(view, "failed") {
            if item.as_str().is_some_and(|call| call.ends_with("→ 423")) {
                problems.push(format!(
                    "{label}: the screen is locked, so the window could not load its data. Ask the user to unlock \
                     it, then look again."
                ));
                continue;
            }
            problems.push(format!(
                "{label}: the window's call {} failed, so it could not show its data. Try that route with \
                 plugin_dev_http and read plugin_dev_logs.",
                item.as_str().unwrap_or("?")
            ));
        }
        for item in list(view, "errors") {
            problems.push(format!("{label}: error in the window: {}", item.as_str().unwrap_or("?")));
        }
    }
    let unnamed = measured.pointer("/phone/unnamed").and_then(Value::as_u64).unwrap_or(0);
    if unnamed > 0 {
        problems.push(format!(
            "{unnamed} button(s) show only an icon and have no name: give each an `aria-label` (translated), \
             which is also its tooltip."
        ));
    }
    problems.dedup();
    problems.truncate(20);
    problems
}

fn list<'a>(view: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    view.get(key).and_then(Value::as_array).into_iter().flatten().take(6)
}

fn field(item: &Value, key: &str) -> String {
    match item.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(n)) => format!("{:.0}", n.as_f64().unwrap_or(0.0)),
        _ => "?".into(),
    }
}

fn num(item: &Value, key: &str) -> f64 {
    item.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

/// The tool's answer: the findings, a short summary of each size, and what to
/// do next.
pub fn report(plugin: &str, measured: &Value) -> Value {
    let problems = judge(measured);
    let summary = |size: &str| {
        measured.get(size).map(|view| {
            json!({
                "width": view.get("w"),
                "height": view.get("h"),
                "content_height": view.get("ch"),
                "controls": view.get("controls"),
                "text": view.get("text"),
            })
        })
    };
    let note = if problems.is_empty() {
        "The window opened at a phone's size and a desktop window's size with no layout problem found. This \
         checks layout and reach, not whether the plugin does the right thing: try its controls with \
         plugin_dev_http or ask the user."
            .to_string()
    } else {
        format!(
            "{} problem(s) found. Fix them in the sources, pack and install again, then call plugin_dev_look again.",
            problems.len()
        )
    };
    json!({
        "plugin": plugin,
        "problems": problems,
        "phone": summary("phone"),
        "desktop": summary("desktop"),
        "note": note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measurements_turn_into_findings_the_model_can_act_on() {
        let measured = json!({
            "phone": {
                "w": 390, "h": 700,
                "overflow": [{ "el": "div.board", "px": 126 }],
                "tiny": [{ "el": "button.del", "w": 20, "h": 20 }, { "el": "button.ok", "w": 40, "h": 40 }],
                "covered": [{ "el": "button.add", "by": "div.overlay" }],
                "noevents": ["span.piece"],
                "cut": ["h2.title"],
                "unnamed": 2,
                "errors": ["TypeError: x is undefined"],
                "failed": ["GET /api/x/state → 500"],
            },
            "desktop": { "w": 1100, "h": 720, "error": "mount() takes a parameter" },
        });
        let problems = judge(&measured);
        let all = problems.join("\n");
        assert!(all.contains("`div.board` sticks out 126 px"), "{all}");
        assert!(all.contains("`button.del` is 20×20 px"), "{all}");
        assert!(!all.contains("button.ok"), "a 40 px control is fine: {all}");
        assert!(all.contains("covered by `div.overlay`"), "{all}");
        assert!(all.contains("`span.piece` has `pointer-events: none`"), "{all}");
        assert!(all.contains("`h2.title` is cut off"), "{all}");
        assert!(all.contains("2 button(s)"), "{all}");
        assert!(all.contains("TypeError"), "{all}");
        assert!(all.contains("GET /api/x/state → 500 failed"), "{all}");
        assert!(all.contains("desktop (1100 px wide): the window did not open"), "{all}");
        assert!(report("x", &measured)["note"].as_str().unwrap().contains("problem(s) found"));
    }

    #[test]
    fn a_clean_window_says_so_and_what_is_not_checked() {
        let measured = json!({ "phone": { "w": 390, "controls": 5 }, "desktop": { "w": 1100, "controls": 5 } });
        assert!(judge(&measured).is_empty());
        let report = report("x", &measured);
        assert!(report["note"].as_str().unwrap().contains("no layout problem"));
    }
}
