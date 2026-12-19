//! Host keyboard settings: the physical keyboard part of Settings → Keyboard.
//!
//! - **Layout** (and variant): which characters the keys type, an XKB layout
//!   such as `it` or `us` + `intl`.
//! - **Key repeat**: how long a held key waits before repeating, and how many
//!   times a second it repeats.
//!
//! Both live in the session's compositor, sway, and are set with `input
//! type:keyboard …` commands over its IPC socket (`services/sway_ipc.rs`);
//! sway keeps them for keyboards plugged in later too.
//!
//! The choice is `~/.config/liteaura/keyboard.json` (`LITEAURA_KEYBOARD_FILE`
//! overrides it), holding only what the user touched; anything absent is the
//! system's: the layout of `/etc/default/keyboard`, repeat after 600 ms at
//! 25 per second. A background thread applies it to every sway that comes up
//! (each sign-in starts one).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::services::sway_ipc::{self, Ipc};

pub const DELAY_RANGE: (u32, u32) = (150, 1000);
pub const RATE_RANGE: (u32, u32) = (5, 60);
/// sway's own repeat defaults, used for an option the user forgot.
const DEFAULT_DELAY: u32 = 600;
const DEFAULT_RATE: u32 = 25;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Milliseconds a held key waits before it repeats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_delay: Option<u32>,
    /// Repeats per second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_rate: Option<u32>,
}

/// An XKB name: letters, digits, `_` and `-` only (it reaches a command line).
fn xkb_name(key: &str, value: &Value) -> Result<Option<String>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s)
            if s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') =>
        {
            Ok(Some(s.clone()))
        }
        _ => Err(format!("{key}: expected an XKB name")),
    }
}

fn in_range(key: &str, value: &Value, (lo, hi): (u32, u32)) -> Result<Option<u32>, String> {
    match value {
        Value::Null => Ok(None),
        v => match v.as_u64() {
            Some(n) if (lo as u64..=hi as u64).contains(&n) => Ok(Some(n as u32)),
            _ => Err(format!("{key}: expected {lo}–{hi}")),
        },
    }
}

impl KeyboardSettings {
    /// Merge a partial request; `null` forgets an option (back to the system's).
    pub fn merge(&mut self, patch: &Value) -> Result<(), String> {
        let obj = patch.as_object().ok_or("expected an object")?;
        for (key, value) in obj {
            match key.as_str() {
                "layout" => {
                    self.layout = xkb_name(key, value)?;
                    // A variant belongs to its layout.
                    if !obj.contains_key("variant") {
                        self.variant = None;
                    }
                }
                "variant" => self.variant = xkb_name(key, value)?,
                "repeat_delay" => self.repeat_delay = in_range(key, value, DELAY_RANGE)?,
                "repeat_rate" => self.repeat_rate = in_range(key, value, RATE_RANGE)?,
                other => return Err(format!("unknown option {other}")),
            }
        }
        Ok(())
    }
}

fn settings_file() -> PathBuf {
    if let Some(p) = std::env::var_os("LITEAURA_KEYBOARD_FILE") {
        return PathBuf::from(p);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("liteaura")
        .join("keyboard.json")
}

fn load(path: &PathBuf) -> KeyboardSettings {
    std::fs::read_to_string(path).ok().and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
}

fn save(path: &PathBuf, settings: &KeyboardSettings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(settings).unwrap_or_else(|_| "{}".into()))
        .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not replace {}: {e}", path.display()))
}

/// The system layout and variant, from `/etc/default/keyboard` (the first
/// of a comma list).
fn parse_default_keyboard(text: &str) -> (Option<String>, Option<String>) {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let v = l.trim().strip_prefix(name)?.strip_prefix('=')?;
            let v = v.trim().trim_matches('"').split(',').next()?.trim().to_string();
            (!v.is_empty()).then_some(v)
        })
    };
    (field("XKBLAYOUT"), field("XKBVARIANT"))
}

fn system_layout() -> (String, Option<String>) {
    let (layout, variant) =
        std::fs::read_to_string("/etc/default/keyboard").map(|t| parse_default_keyboard(&t)).unwrap_or((None, None));
    (layout.unwrap_or_else(|| "us".into()), variant)
}

/// The layouts XKB knows, `(code, English name)`, by name.
fn parse_layouts(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_layouts = false;
    for line in text.lines() {
        if let Some(section) = line.strip_prefix('!') {
            in_layouts = section.trim() == "layout";
            continue;
        }
        if !in_layouts {
            continue;
        }
        let mut parts = line.split_whitespace();
        if let Some(code) = parts.next() {
            let name = parts.collect::<Vec<_>>().join(" ");
            if !name.is_empty() {
                out.push((code.to_string(), name));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// The variants XKB knows, `(layout, variant, English name)`.
fn parse_variants(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut in_variants = false;
    for line in text.lines() {
        if let Some(section) = line.strip_prefix('!') {
            in_variants = section.trim() == "variant";
            continue;
        }
        if !in_variants {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(variant), Some(layout)) = (parts.next(), parts.next()) else { continue };
        let Some(layout) = layout.strip_suffix(':') else { continue };
        let name = parts.collect::<Vec<_>>().join(" ");
        if !name.is_empty() {
            out.push((layout.to_string(), variant.to_string(), name));
        }
    }
    out
}

fn rules_text() -> String {
    ["/usr/share/X11/xkb/rules/evdev.lst", "/usr/share/X11/xkb/rules/base.lst"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default()
}

fn layouts(rules: &str) -> Vec<Value> {
    parse_layouts(rules).into_iter().map(|(code, name)| json!({ "code": code, "name": name })).collect()
}

/// sway names the active layout by its description ("Italian (Macintosh)");
/// map it back to (layout, variant) codes.
fn layout_from_name(rules: &str, name: &str) -> Option<(String, Option<String>)> {
    if let Some((code, _)) = parse_layouts(rules).into_iter().find(|(_, n)| n == name) {
        return Some((code, None));
    }
    parse_variants(rules).into_iter().find(|(_, _, n)| n == name).map(|(l, v, _)| (l, Some(v)))
}

/// The sway commands for a choice: everything is sent, an unset option as
/// the system's, so forgetting an option really restores it.
fn commands(s: &KeyboardSettings) -> Vec<String> {
    let (layout, variant) = match &s.layout {
        Some(l) => (l.clone(), s.variant.clone()),
        None => system_layout(),
    };
    vec![
        format!("input type:keyboard xkb_layout {}", sway_ipc::quote(&layout)),
        format!("input type:keyboard xkb_variant {}", sway_ipc::quote(variant.as_deref().unwrap_or(""))),
        format!("input type:keyboard repeat_delay {}", s.repeat_delay.unwrap_or(DEFAULT_DELAY)),
        format!("input type:keyboard repeat_rate {}", s.repeat_rate.unwrap_or(DEFAULT_RATE)),
    ]
}

fn apply(ipc: &mut Ipc, s: &KeyboardSettings) -> Result<(), String> {
    for cmd in commands(s) {
        ipc.command(&cmd)?;
    }
    Ok(())
}

/// The keyboard sway reports: the first real one (virtual keyboards have no
/// layout names), else any.
fn current(inputs: &[Value], rules: &str) -> Value {
    let keyboards: Vec<&Value> =
        inputs.iter().filter(|i| i.get("type").and_then(Value::as_str) == Some("keyboard")).collect();
    let real = keyboards
        .iter()
        .find(|k| k.get("xkb_layout_names").and_then(Value::as_array).is_some_and(|a| !a.is_empty()))
        .or(keyboards.first());
    let Some(k) = real else {
        return json!({ "layout": null, "variant": null, "repeat_delay": null, "repeat_rate": null });
    };
    let (layout, variant) = k
        .get("xkb_active_layout_name")
        .and_then(Value::as_str)
        .and_then(|name| layout_from_name(rules, name))
        .map_or((None, None), |(l, v)| (Some(l), v));
    json!({
        "layout": layout,
        "variant": variant,
        "repeat_delay": k.get("repeat_delay").and_then(Value::as_u64),
        "repeat_rate": k.get("repeat_rate").and_then(Value::as_u64),
    })
}

fn status_for(path: &PathBuf) -> Value {
    let settings = load(path);
    let rules = rules_text();
    let inputs = Ipc::connect().and_then(|mut ipc| ipc.inputs());
    json!({
        "available": inputs.is_ok(),
        "reason": inputs.as_ref().err(),
        "settings": settings,
        "current": inputs.as_ref().map(|i| current(i, &rules)).unwrap_or(Value::Null),
        "ranges": { "repeat_delay": [DELAY_RANGE.0, DELAY_RANGE.1], "repeat_rate": [RATE_RANGE.0, RATE_RANGE.1] },
        "layouts": layouts(&rules),
    })
}

#[derive(Clone)]
pub struct HwKeyboardService {
    path: PathBuf,
    lock: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Default for HwKeyboardService {
    fn default() -> Self {
        Self::new()
    }
}

impl HwKeyboardService {
    #[must_use]
    pub fn new() -> Self {
        Self { path: settings_file(), lock: Default::default() }
    }

    pub async fn status(&self) -> Value {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || status_for(&path))
            .await
            .unwrap_or_else(|_| json!({ "available": false, "reason": "keyboard probe failed" }))
    }

    pub async fn update(&self, patch: Value) -> Result<Value, String> {
        let svc = self.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = svc.lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut settings = load(&svc.path);
            settings.merge(&patch)?;
            save(&svc.path, &settings)?;
            if let Ok(mut ipc) = Ipc::connect() {
                apply(&mut ipc, &settings)?;
            }
            Ok(status_for(&svc.path))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Apply the stored choice to every session's compositor, for as long as
    /// the process runs.
    pub fn start(&self) {
        let path = self.path.clone();
        sway_ipc::watch_sessions("keyboard", move |ipc| {
            let settings = load(&path);
            // Nothing chosen: the session already started from the system's.
            if settings != KeyboardSettings::default() {
                if let Err(err) = apply(ipc, &settings) {
                    tracing::warn!("keyboard: could not apply settings: {err}");
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_sets_checks_and_forgets() {
        let mut s = KeyboardSettings::default();
        s.merge(&json!({ "layout": "it", "repeat_delay": 300, "repeat_rate": 40 })).unwrap();
        assert_eq!(s.layout.as_deref(), Some("it"));
        assert_eq!(s.repeat_delay, Some(300));
        s.merge(&json!({ "variant": "mac" })).unwrap();
        assert_eq!(s.variant.as_deref(), Some("mac"));
        // A new layout drops the old variant.
        s.merge(&json!({ "layout": "us" })).unwrap();
        assert_eq!(s.variant, None);
        s.merge(&json!({ "repeat_delay": null })).unwrap();
        assert_eq!(s.repeat_delay, None);
        assert!(s.merge(&json!({ "layout": "it; rm -rf /" })).is_err());
        assert!(s.merge(&json!({ "repeat_rate": 500 })).is_err());
        assert!(s.merge(&json!({ "volume": 1 })).is_err());
    }

    #[test]
    fn choices_become_sway_commands() {
        let mut s = KeyboardSettings::default();
        s.merge(&json!({ "layout": "it", "variant": "mac", "repeat_delay": 300 })).unwrap();
        assert_eq!(
            commands(&s),
            vec![
                "input type:keyboard xkb_layout \"it\"",
                "input type:keyboard xkb_variant \"mac\"",
                "input type:keyboard repeat_delay 300",
                "input type:keyboard repeat_rate 25",
            ]
        );
    }

    #[test]
    fn reads_the_system_layout() {
        let t = "XKBMODEL=\"pc105\"\nXKBLAYOUT=\"es,us\"\nXKBVARIANT=\"\"\n";
        assert_eq!(parse_default_keyboard(t), (Some("es".into()), None));
        assert_eq!(parse_default_keyboard("XKBLAYOUT=it\nXKBVARIANT=mac\n"), (Some("it".into()), Some("mac".into())));
    }

    #[test]
    fn maps_sway_layout_names_back() {
        let lst = "! layout\n  us              English (US)\n  it              Italian\n\n! variant\n  mac             it: Italian (Macintosh)\n";
        assert_eq!(layout_from_name(lst, "Italian"), Some(("it".into(), None)));
        assert_eq!(layout_from_name(lst, "Italian (Macintosh)"), Some(("it".into(), Some("mac".into()))));
        assert_eq!(layout_from_name(lst, "Klingon"), None);
        let inputs = json!([
            { "type": "keyboard", "name": "virtual", "xkb_layout_names": [], "repeat_delay": 600, "repeat_rate": 25 },
            { "type": "keyboard", "name": "Apple", "xkb_layout_names": ["Italian (Macintosh)"],
              "xkb_active_layout_name": "Italian (Macintosh)", "repeat_delay": 300, "repeat_rate": 40 }
        ]);
        let cur = current(inputs.as_array().unwrap(), lst);
        assert_eq!(cur, json!({ "layout": "it", "variant": "mac", "repeat_delay": 300, "repeat_rate": 40 }));
    }

    #[test]
    fn parses_the_layout_list() {
        let lst = "! model\n  pc105  Generic\n\n! layout\n  us              English (US)\n  it              Italian\n\n! variant\n  mac  it: Italian (Macintosh)\n";
        assert_eq!(parse_layouts(lst), vec![("us".into(), "English (US)".into()), ("it".into(), "Italian".into())]);
    }
}
