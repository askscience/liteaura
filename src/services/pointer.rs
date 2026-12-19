//! Host pointer settings — the mouse and touchpad options of Settings.
//!
//! The session's compositor is sway, which drives every pointer through
//! libinput. Each option a desktop offers (tap to click, natural scrolling,
//! speed, disable while typing, left-handed buttons…) is an `input` command
//! sent over sway's IPC socket (`services/sway_ipc.rs`) — no `swaymsg`, no
//! desktop daemon. What a device does now is read back from `get_inputs`.
//!
//! The user's choice is a small JSON file, `~/.config/liteaura/pointer.json`
//! (`LITEAURA_POINTER_FILE` overrides it), holding only the options the user
//! has touched. A background thread applies it to every sway that comes up
//! (each sign-in starts one). An option the user forgets keeps its value until
//! the next session, which starts from the libinput default.
//!
//! Settings apply per **class**, not per device: `input type:touchpad …` and
//! `input type:pointer …` (sway's name for mice), which sway keeps and applies
//! to devices plugged in later as well.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Options for every touchpad. `None` leaves the driver default alone.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchpadSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tap_to_click: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_scroll: Option<bool>,
    /// libinput acceleration speed, -1.0 (slowest) … 1.0 (fastest).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_while_typing: Option<bool>,
    /// `"areas"` (bottom-right corner is the right button) or `"fingers"`
    /// (two-finger click is the right button).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub click_method: Option<String>,
    /// `"two_finger"` or `"edge"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_method: Option<String>,
}

/// Options for every mouse.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    /// `"adaptive"` (pointer acceleration) or `"flat"` (none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accel_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_scroll: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_handed: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerSettings {
    pub touchpad: TouchpadSettings,
    pub mouse: MouseSettings,
}

impl PointerSettings {
    /// Merge a partial request (`{ "touchpad": { "speed": 0.3 } }`) into the
    /// stored choice. A `null` value forgets that option (back to the driver
    /// default). Unknown keys and out-of-range values are refused.
    pub fn merge(&mut self, patch: &Value) -> Result<(), String> {
        let obj = patch.as_object().ok_or("expected an object")?;
        for (class, values) in obj {
            let values = values
                .as_object()
                .ok_or_else(|| format!("{class}: expected an object"))?;
            for (key, value) in values {
                match (class.as_str(), key.as_str()) {
                    ("touchpad", "tap_to_click") => self.touchpad.tap_to_click = opt_bool(key, value)?,
                    ("touchpad", "natural_scroll") => self.touchpad.natural_scroll = opt_bool(key, value)?,
                    ("touchpad", "speed") => self.touchpad.speed = opt_speed(key, value)?,
                    ("touchpad", "disable_while_typing") => {
                        self.touchpad.disable_while_typing = opt_bool(key, value)?
                    }
                    ("touchpad", "click_method") => {
                        self.touchpad.click_method = opt_choice(key, value, &["areas", "fingers"])?
                    }
                    ("touchpad", "scroll_method") => {
                        self.touchpad.scroll_method = opt_choice(key, value, &["two_finger", "edge"])?
                    }
                    ("mouse", "speed") => self.mouse.speed = opt_speed(key, value)?,
                    ("mouse", "accel_profile") => {
                        self.mouse.accel_profile = opt_choice(key, value, &["adaptive", "flat"])?
                    }
                    ("mouse", "natural_scroll") => self.mouse.natural_scroll = opt_bool(key, value)?,
                    ("mouse", "left_handed") => self.mouse.left_handed = opt_bool(key, value)?,
                    _ => return Err(format!("unknown option {class}.{key}")),
                }
            }
        }
        Ok(())
    }
}

fn opt_bool(key: &str, value: &Value) -> Result<Option<bool>, String> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(format!("{key}: expected true or false")),
    }
}

fn opt_speed(key: &str, value: &Value) -> Result<Option<f64>, String> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => {
            let v = n.as_f64().filter(|v| v.is_finite()).ok_or_else(|| format!("{key}: not a number"))?;
            if !(-1.0..=1.0).contains(&v) {
                return Err(format!("{key}: must be between -1 and 1"));
            }
            Ok(Some(v))
        }
        _ => Err(format!("{key}: expected a number")),
    }
}

fn opt_choice(key: &str, value: &Value, allowed: &[&str]) -> Result<Option<String>, String> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) if allowed.contains(&s.as_str()) => Ok(Some(s.clone())),
        _ => Err(format!("{key}: expected one of {}", allowed.join(", "))),
    }
}

/// `~/.config/liteaura/pointer.json`, or `$LITEAURA_POINTER_FILE`.
fn settings_file() -> PathBuf {
    if let Some(p) = std::env::var_os("LITEAURA_POINTER_FILE") {
        return PathBuf::from(p);
    }
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    root.join("liteaura").join("pointer.json")
}

fn load_settings(path: &PathBuf) -> PointerSettings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_settings(path: &PathBuf, settings: &PointerSettings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(settings).unwrap_or_else(|_| "{}".into());
    std::fs::write(&tmp, body).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not replace {}: {e}", path.display()))
}

#[derive(Clone)]
pub struct PointerService {
    path: PathBuf,
    lock: std::sync::Arc<std::sync::Mutex<()>>,
}

impl Default for PointerService {
    fn default() -> Self {
        Self::new()
    }
}

impl PointerService {
    #[must_use]
    pub fn new() -> Self {
        Self { path: settings_file(), lock: Default::default() }
    }

    pub fn settings(&self) -> PointerSettings {
        load_settings(&self.path)
    }

    /// Devices and the values they have now (read back from sway, so the page
    /// shows what the pointer really does, defaults included).
    pub async fn status(&self) -> Value {
        tokio::task::spawn_blocking(backend::status)
            .await
            .unwrap_or_else(|_| unavailable("pointer probe failed"))
    }

    /// Store a partial change and apply the whole choice to every device.
    pub async fn update(&self, patch: Value) -> Result<Value, String> {
        let svc = self.clone();
        tokio::task::spawn_blocking(move || {
            let _guard = svc.lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut settings = load_settings(&svc.path);
            settings.merge(&patch)?;
            save_settings(&svc.path, &settings)?;
            if let Err(err) = backend::apply(&settings) {
                tracing::warn!("pointer: could not apply settings: {err}");
            }
            Ok(backend::status())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Apply the stored choice to every session's compositor, for as long as
    /// the process runs.
    pub fn start(&self) {
        backend::watch(self.path.clone());
    }
}

fn unavailable(reason: &str) -> Value {
    json!({ "available": false, "reason": reason, "touchpad": { "present": false }, "mouse": { "present": false } })
}

mod backend {
    use std::path::PathBuf;

    use serde_json::{json, Value};

    use super::{load_settings, unavailable, MouseSettings, PointerSettings, TouchpadSettings};
    use crate::services::sway_ipc::{self, Ipc};

    fn on_off(v: bool) -> &'static str {
        if v { "enabled" } else { "disabled" }
    }

    fn speed(v: f64) -> String {
        format!("{:.3}", v.clamp(-1.0, 1.0))
    }

    /// The sway commands for a choice; unset options send nothing.
    pub fn commands(s: &PointerSettings) -> Vec<String> {
        let mut out = Vec::new();
        let TouchpadSettings { tap_to_click, natural_scroll, speed: tp_speed, disable_while_typing, click_method, scroll_method } =
            &s.touchpad;
        let tp = |what: String| format!("input type:touchpad {what}");
        if let Some(v) = tap_to_click {
            out.push(tp(format!("tap {}", on_off(*v))));
        }
        if let Some(v) = natural_scroll {
            out.push(tp(format!("natural_scroll {}", on_off(*v))));
        }
        if let Some(v) = tp_speed {
            out.push(tp(format!("pointer_accel {}", speed(*v))));
        }
        if let Some(v) = disable_while_typing {
            out.push(tp(format!("dwt {}", on_off(*v))));
        }
        if let Some(m) = click_method.as_deref() {
            out.push(tp(format!("click_method {}", if m == "fingers" { "clickfinger" } else { "button_areas" })));
        }
        if let Some(m) = scroll_method.as_deref() {
            out.push(tp(format!("scroll_method {}", if m == "edge" { "edge" } else { "two_finger" })));
        }
        let MouseSettings { speed: m_speed, accel_profile, natural_scroll: m_natural, left_handed } = &s.mouse;
        let ms = |what: String| format!("input type:pointer {what}");
        if let Some(v) = m_speed {
            out.push(ms(format!("pointer_accel {}", speed(*v))));
        }
        if let Some(p) = accel_profile.as_deref() {
            out.push(ms(format!("accel_profile {}", if p == "flat" { "flat" } else { "adaptive" })));
        }
        if let Some(v) = m_natural {
            out.push(ms(format!("natural_scroll {}", on_off(*v))));
        }
        if let Some(v) = left_handed {
            out.push(ms(format!("left_handed {}", on_off(*v))));
        }
        out
    }

    fn apply_on(ipc: &mut Ipc, settings: &PointerSettings) -> Result<(), String> {
        for cmd in commands(settings) {
            ipc.command(&cmd)?;
        }
        Ok(())
    }

    pub fn apply(settings: &PointerSettings) -> Result<(), String> {
        apply_on(&mut Ipc::connect()?, settings)
    }

    fn flag(lib: &Value, key: &str) -> Option<bool> {
        match lib.get(key)?.as_str()? {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        }
    }

    /// `get_inputs` → the status the Settings page shows.
    pub fn describe(inputs: &[Value]) -> Value {
        let of = |kind: &str| -> Vec<&Value> {
            inputs.iter().filter(|i| i.get("type").and_then(Value::as_str) == Some(kind)).collect()
        };
        let names = |devs: &[&Value]| -> Vec<String> {
            let mut v: Vec<String> =
                devs.iter().filter_map(|d| d.get("name").and_then(Value::as_str).map(String::from)).collect();
            v.dedup();
            v
        };
        let touchpads = of("touchpad");
        // A mouse is a libinput pointer with an acceleration setting: not the
        // virtual pointers tools create, which have none.
        let mice: Vec<&Value> =
            of("pointer").into_iter().filter(|d| d.pointer("/libinput/accel_speed").is_some()).collect();

        let touchpad = match touchpads.first() {
            None => json!({ "present": false, "devices": [] }),
            Some(d) => {
                let lib = &d["libinput"];
                let click = lib.get("click_method").and_then(Value::as_str);
                let scroll = lib.get("scroll_method").and_then(Value::as_str);
                json!({
                    "present": true,
                    "devices": names(&touchpads),
                    "tap_to_click": flag(lib, "tap"),
                    "natural_scroll": flag(lib, "natural_scroll"),
                    "speed": lib.get("accel_speed").and_then(Value::as_f64),
                    "disable_while_typing": flag(lib, "dwt"),
                    "click_method": match click { Some("clickfinger") => Some("fingers"), Some("button_areas") => Some("areas"), _ => None },
                    // sway reports a click method only on clickpads, where
                    // libinput offers both.
                    "click_methods": if click.is_some() { vec!["areas", "fingers"] } else { vec![] },
                    "scroll_method": match scroll { Some("two_finger") => Some("two_finger"), Some("edge") => Some("edge"), _ => None },
                    "scroll_methods": if scroll.is_some() { vec!["two_finger", "edge"] } else { vec![] },
                })
            }
        };
        let mouse = match mice.first() {
            None => json!({ "present": false, "devices": [] }),
            Some(d) => {
                let lib = &d["libinput"];
                json!({
                    "present": true,
                    "devices": names(&mice),
                    "speed": lib.get("accel_speed").and_then(Value::as_f64),
                    "accel_profile": match lib.get("accel_profile").and_then(Value::as_str) { Some("flat") => Some("flat"), Some("adaptive") => Some("adaptive"), _ => None },
                    "natural_scroll": flag(lib, "natural_scroll"),
                    "left_handed": flag(lib, "left_handed"),
                })
            }
        };
        json!({ "available": true, "touchpad": touchpad, "mouse": mouse })
    }

    pub fn status() -> Value {
        match Ipc::connect().and_then(|mut ipc| ipc.inputs()) {
            Ok(inputs) => describe(&inputs),
            Err(err) => unavailable(&err),
        }
    }

    pub fn watch(path: PathBuf) {
        sway_ipc::watch_sessions("pointer", move |ipc| {
            if let Err(err) = apply_on(ipc, &load_settings(&path)) {
                tracing::warn!("pointer: could not apply settings: {err}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_sets_and_forgets_options() {
        let mut s = PointerSettings::default();
        s.merge(&json!({ "touchpad": { "tap_to_click": true, "speed": 0.5 }, "mouse": { "accel_profile": "flat" } }))
            .unwrap();
        assert_eq!(s.touchpad.tap_to_click, Some(true));
        assert_eq!(s.touchpad.speed, Some(0.5));
        assert_eq!(s.mouse.accel_profile.as_deref(), Some("flat"));
        s.merge(&json!({ "touchpad": { "speed": null } })).unwrap();
        assert_eq!(s.touchpad.speed, None);
        assert_eq!(s.touchpad.tap_to_click, Some(true));
    }

    #[test]
    fn merge_refuses_bad_values() {
        let mut s = PointerSettings::default();
        assert!(s.merge(&json!({ "touchpad": { "speed": 2 } })).is_err());
        assert!(s.merge(&json!({ "mouse": { "accel_profile": "fast" } })).is_err());
        assert!(s.merge(&json!({ "mouse": { "volume": 1 } })).is_err());
        assert!(s.merge(&json!({ "touchpad": { "tap_to_click": "yes" } })).is_err());
        assert_eq!(s, PointerSettings::default());
    }

    #[test]
    fn untouched_options_are_not_stored() {
        let mut s = PointerSettings::default();
        s.merge(&json!({ "mouse": { "left_handed": true } })).unwrap();
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(text, r#"{"touchpad":{},"mouse":{"left_handed":true}}"#);
    }

    #[test]
    fn choices_become_sway_commands() {
        let mut s = PointerSettings::default();
        s.merge(&json!({
            "touchpad": { "tap_to_click": true, "speed": 0.25, "click_method": "fingers", "scroll_method": "edge" },
            "mouse": { "accel_profile": "flat", "left_handed": false }
        }))
        .unwrap();
        assert_eq!(
            backend::commands(&s),
            vec![
                "input type:touchpad tap enabled",
                "input type:touchpad pointer_accel 0.250",
                "input type:touchpad click_method clickfinger",
                "input type:touchpad scroll_method edge",
                "input type:pointer accel_profile flat",
                "input type:pointer left_handed disabled",
            ]
        );
        assert!(backend::commands(&PointerSettings::default()).is_empty());
    }

    #[test]
    fn reads_devices_from_get_inputs() {
        let inputs = json!([
            { "type": "keyboard", "name": "Apple Internal Keyboard / Trackpad" },
            { "type": "touchpad", "name": "Apple Internal Keyboard / Trackpad",
              "libinput": { "tap": "enabled", "accel_speed": 0.3, "natural_scroll": "enabled", "dwt": "enabled",
                            "click_method": "clickfinger", "scroll_method": "two_finger" } },
            { "type": "pointer", "name": "virtual pointer", "libinput": { "send_events": "enabled" } },
            { "type": "pointer", "name": "Logitech USB Mouse",
              "libinput": { "accel_speed": -0.5, "accel_profile": "flat", "natural_scroll": "disabled", "left_handed": "enabled" } }
        ]);
        let st = backend::describe(inputs.as_array().unwrap());
        assert_eq!(st["touchpad"]["present"], true);
        assert_eq!(st["touchpad"]["tap_to_click"], true);
        assert_eq!(st["touchpad"]["speed"], 0.3);
        assert_eq!(st["touchpad"]["click_method"], "fingers");
        assert_eq!(st["touchpad"]["click_methods"], json!(["areas", "fingers"]));
        assert_eq!(st["touchpad"]["scroll_method"], "two_finger");
        assert_eq!(st["mouse"]["devices"], json!(["Logitech USB Mouse"]));
        assert_eq!(st["mouse"]["accel_profile"], "flat");
        assert_eq!(st["mouse"]["left_handed"], true);
        let none = backend::describe(&[]);
        assert_eq!(none["touchpad"]["present"], false);
        assert_eq!(none["mouse"]["present"], false);
    }
}

#[cfg(test)]
mod live {
    /// Read-only probe of the running sway: `cargo test -- --ignored pointer_live`.
    #[test]
    #[ignore]
    fn pointer_live_status() {
        println!("{}", serde_json::to_string_pretty(&super::backend::status()).unwrap());
    }
}
