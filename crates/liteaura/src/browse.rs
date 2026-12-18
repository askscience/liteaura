//! Browser-plugin view protocol and state for the Qt shell.
//!
//! The Browser plugin renders each tab in a web view **inside the shell's own
//! scene** at the page's true origin (its reason to exist: Cloudflare sees an ordinary
//! browser). The page drives the shell over `window.ipc` with JSON messages
//! prefixed [`IPC_PREFIX`]; this module owns that protocol, the command and
//! event queues, and the view state machine. The Qt objects live behind
//! [`ViewHost`], implemented by `host::QtHost` with the shim's C ABI.
//!
//! Threading: every callback from Qt runs on the Qt main thread; the queues
//! therefore only guard against the pump ticking while a callback pushes.
//! Commands are drained and applied on the pump (100 ms), and events are
//! reported back by evaluating `window.__liteauraViewEvent` on the main view.

use std::collections::HashSet;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{json, Value};

use crate::keys::{self, Binding};

/// Prefix that marks an IPC message as a browser-view command.
pub const IPC_PREFIX: &str = "liteaura:view:";

/// The viewport rectangle as the page measured it: CSS pixels relative to the
/// page, plus the device ratio so the shell can map it to native pixels without
/// assuming the kiosk's page zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CssRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub dpr: f64,
    /// A mask hole along the edge a hidden bar comes back from: it cuts only
    /// its own rect out of the page's input instead of disabling the page.
    pub edge: bool,
}

impl CssRect {
    fn parse(value: &Value) -> Option<Self> {
        Self::from_object(value.get("rect")?)
    }

    /// Read a rect straight off an object with `x`/`y`/`w`/`h`/`dpr` keys.
    ///
    /// `setMask` carries an array of these, each already an object rather than
    /// wrapped in a `rect` field like the single-rect commands.
    fn from_object(rect: &Value) -> Option<Self> {
        let num = |key: &str| rect.get(key).and_then(Value::as_f64);
        Some(Self {
            x: num("x")?,
            y: num("y")?,
            w: num("w")?,
            h: num("h")?,
            // A page that reports a nonsense ratio gets the identity rather
            // than a native view with zero size.
            dpr: num("dpr").filter(|d| *d > 0.0).unwrap_or(1.0),
            edge: rect.get("edge").and_then(Value::as_bool).unwrap_or(false),
        })
    }



    /// Qt logical pixels for a child widget.
    ///
    /// The page's `devicePixelRatio` already includes the shell's page zoom
    /// (the shell forces Qt's own scale factor to 1), so the mapping is the
    /// same as the GTK shell's physical-pixel one: CSS × dpr.
    #[must_use]
    pub fn to_logical(self) -> (i32, i32, i32, i32) {
        let x = (self.x * self.dpr).round() as i32;
        let y = (self.y * self.dpr).round() as i32;
        let w = (self.w * self.dpr).round().max(0.0) as i32;
        let h = (self.h * self.dpr).round().max(0.0) as i32;
        (x, y, w, h)
    }
}

/// One command from the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Open {
        id: String,
        url: String,
        rect: Option<CssRect>,
        visible: bool,
        incognito: bool,
    },
    Navigate {
        id: String,
        url: String,
    },
    SetBounds {
        id: String,
        rect: CssRect,
    },
    SetVisible {
        id: String,
        visible: bool,
    },
    /// Cut the page where the HTML draws over it (an open menu, a higher
    /// floating window in the "Windows" layout): the shell masks those rects
    /// out of the page item and lets the press through to the app view below.
    /// Coordinates are the holes' own CSS rects, minus the item's origin.
    SetMask {
        id: String,
        holes: Vec<CssRect>,
    },
    Back {
        id: String,
    },
    Forward {
        id: String,
    },
    Reload {
        id: String,
    },
    Close {
        id: String,
    },
    Focus {
        id: String,
    },
    /// Deliver clipboard text into the view's focused editable element. The
    /// app cannot do this itself — the page is a separate web view with no
    /// reachable DOM — so the shell sets the system clipboard and runs the
    /// engine's Paste action (`liteaura_qt_view_paste`).
    Paste {
        id: String,
        text: String,
    },
    /// Run one named engine action on the view's focused element: the app's
    /// context menu over a page sends its edit verbs this way (Cut / Copy /
    /// Paste / SelectAll). Navigation keeps its dedicated commands.
    Action {
        id: String,
        verb: String,
    },
    /// Evaluate a script in the page and report the result back to the app as
    /// a `page-js` view event. The token ties the answer to the request (the
    /// page reads the rendered document for the AI's read/click tools).
    /// Close every page view. Never sent by a page: the shell queues it when
    /// the app view starts loading a new document (a reload, an update), so
    /// the views the previous document opened do not outlive it — nothing
    /// would be left to move, hide or close them.
    CloseAll,
    RunJs {
        id: String,
        token: String,
        script: String,
    },
    /// A picture of the page as it is on screen, for the app to draw under
    /// it: a hole then shows the page instead of a blank, and the picture
    /// stands in for the page while its window moves. Answered by a
    /// `snapshot` view event: the whole picture, only the parts that changed
    /// since the last one, or `same` (see `liteaura_qt_view_snapshot`).
    /// `full` asks for the whole picture: the window has none to update.
    Snapshot {
        id: String,
        token: String,
        full: bool,
        /// At half the page's resolution: a quarter of the pixels to read
        /// back from the GPU, for a picture that only shows blurred or moving.
        half: bool,
    },
    /// Find `text` in the page with the engine's own find (every match
    /// highlighted, the active one scrolled to). The same text again steps to
    /// the next match (or the previous one, `backwards`). Empty text, or the
    /// `stopFind` op, ends the find and clears the highlight. Answered by a
    /// `find` view event `{count, index}`.
    Find {
        id: String,
        text: String,
        backwards: bool,
        case_sensitive: bool,
    },
    /// The page's own zoom, as a factor of the interface scale (1.0 = 100%).
    /// Kept on the view across navigations.
    Zoom {
        id: String,
        factor: f64,
    },
    /// Print the page to a PDF with Chromium's print pipeline. `path` may be
    /// absolute or a bare name (resolved in the downloads folder); an existing
    /// file is never overwritten. Answered by a `printed` view event
    /// `{ok, path, error?}`.
    Print {
        id: String,
        path: String,
    },
    /// Replace the accelerators a focused page view hands to the app as
    /// `shortcut` view events (see [`crate::keys`]). Not tied to a view.
    SetShortcuts(Vec<Binding>),
}

impl Command {
    fn parse(value: &Value) -> Option<Self> {
        let op = value.get("op")?.as_str()?;
        if op == "setShortcuts" {
            return Some(Self::SetShortcuts(keys::bindings_from_op(value)));
        }
        let id = value.get("id")?.as_str()?.to_string();
        let rect = CssRect::parse(value);
        Some(match op {
            "open" => Self::Open {
                id,
                url: value.get("url")?.as_str()?.to_string(),
                rect,
                visible: value
                    .get("visible")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                incognito: value
                    .get("incognito")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            "navigate" => Self::Navigate {
                id,
                url: value.get("url")?.as_str()?.to_string(),
            },
            "setBounds" => Self::SetBounds { id, rect: rect? },
            "setVisible" => Self::SetVisible {
                id,
                visible: value
                    .get("visible")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
            },
            "setMask" => Self::SetMask {
                id,
                holes: value
                    .get("holes")
                    .and_then(Value::as_array)
                    .map(|holes| holes.iter().filter_map(CssRect::from_object).collect())
                    .unwrap_or_default(),
            },
            "back" => Self::Back { id },
            "forward" => Self::Forward { id },
            "reload" => Self::Reload { id },
            "close" => Self::Close { id },
            "focus" => Self::Focus { id },
            "paste" => Self::Paste {
                id,
                // Missing text is an empty paste (the engine clears the
                // selection); never a parse failure.
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            "action" => Self::Action {
                id,
                verb: value.get("verb")?.as_str()?.to_string(),
            },
            "runJs" => Self::RunJs {
                id,
                token: value.get("token")?.as_str()?.to_string(),
                script: value.get("script")?.as_str()?.to_string(),
            },
            "snapshot" => Self::Snapshot {
                id,
                token: value
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                full: value.get("full").and_then(Value::as_bool).unwrap_or(false),
                half: value.get("half").and_then(Value::as_bool).unwrap_or(false),
            },
            "find" => Self::Find {
                id,
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                backwards: flag(value, "backwards"),
                case_sensitive: flag(value, "caseSensitive"),
            },
            "stopFind" => Self::Find {
                id,
                text: String::new(),
                backwards: false,
                case_sensitive: false,
            },
            "zoom" => Self::Zoom {
                id,
                factor: zoom_factor(value),
            },
            "print" => Self::Print {
                id,
                path: value
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
            _ => return None,
        })
    }
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Lowest and highest page zoom, as Chromium allows them.
pub const ZOOM_MIN: f64 = 0.25;
pub const ZOOM_MAX: f64 = 5.0;

/// The factor a `zoom` op asks for: `factor` (1.0 = 100%), else `level` in
/// percent, else 1.0 (`reset`, or nothing usable). Clamped to what the
/// engine accepts.
fn zoom_factor(value: &Value) -> f64 {
    if flag(value, "reset") {
        return 1.0;
    }
    let factor = value
        .get("factor")
        .and_then(Value::as_f64)
        .or_else(|| value.get("level").and_then(Value::as_f64).map(|l| l / 100.0))
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1.0);
    factor.clamp(ZOOM_MIN, ZOOM_MAX)
}

/// The queue between the page (which may only post messages) and the pump
/// (which may touch views). Cheap to clone; every clone shares the queues.
#[derive(Clone)]
pub struct ViewBus {
    commands: Arc<Mutex<Vec<Command>>>,
    events: Arc<Mutex<Vec<Value>>>,
}

impl ViewBus {
    #[must_use]
    pub fn new() -> Self {
        Self {
            commands: Arc::new(Mutex::new(Vec::new())),
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Handle one IPC message. Returns `true` when it was a browser-view
    /// command (or a malformed one), `false` when the caller should keep
    /// looking.
    pub fn handle_ipc(&self, body: &str) -> bool {
        let Some(raw) = body.strip_prefix(IPC_PREFIX) else {
            return false;
        };
        if let Ok(value) = serde_json::from_str::<Value>(raw) {
            if let Some(command) = Command::parse(&value) {
                self.commands.lock().push(command);
            }
        }
        true
    }

    /// Queue [`Command::CloseAll`] behind the commands already waiting.
    pub fn close_all(&self) {
        self.commands.lock().push(Command::CloseAll);
    }

    /// Queue one event for `window.__liteauraViewEvent` on the main view.
    pub fn push_event(&self, event: Value) {
        self.events.lock().push(event);
    }

    /// The view events the shim reports that the plugin hears about. Every
    /// kind [`Self::view_event`] shapes must be here, or the shell drops it
    /// before it reaches `window.__liteauraViewEvent`.
    pub const FORWARDED: [&'static str; 12] = [
        "load",
        "title",
        "icon",
        "url",
        "new-window",
        "page-js",
        "context-menu",
        "fullscreen",
        "find",
        "printed",
        "shortcut",
        "snapshot",
    ];

    #[must_use]
    pub fn forwards(kind: &str) -> bool {
        Self::FORWARDED.contains(&kind)
    }

    #[must_use]
    pub fn view_event(id: &str, kind: &str, payload: &str) -> Value {
        match kind {
            "title" => json!({ "id": id, "type": "title", "title": payload }),
            // The page's icon address (empty: none); see `viewIcon` in the shim.
            "icon" => json!({ "id": id, "type": "icon", "url": payload }),
            "url" => json!({ "id": id, "type": "url", "url": payload }),
            "new-window" => json!({ "id": id, "type": "new-window", "url": payload }),
            "load" => json!({ "id": id, "type": "load", "phase": payload }),
            // A page's own fullscreen began (`on`) or ended (`off`): the
            // Browser window follows it (see the plugin's `onPageFullscreen`).
            "fullscreen" => json!({ "id": id, "type": "fullscreen", "on": payload == "on" }),
            // A context menu request from a page: `payload` is the JSON the
            // shim built (position, link, selection). Parsed here so the
            // plugin receives an object.
            "context-menu" => json!({
                "id": id,
                "type": "context-menu",
                "menu": serde_json::from_str::<Value>(payload).unwrap_or(Value::Null),
            }),
            // A key the focused page would have eaten: `{action, keys}`, plus
            // the DOM key so the web side can replay it to its key handlers.
            "shortcut" => keys::shortcut_event(id, payload),
            // A page-script answer: `payload` is `{token, result}` as JSON; a
            // find step's `{count, index}`; a print's `{ok, path, error?}`; a
            // snapshot's `{token, ok, url}`.
            // Merged under the event envelope so the plugin sees one object.
            "page-js" | "find" | "printed" | "snapshot" => {
                let parsed = serde_json::from_str::<Value>(payload).unwrap_or(Value::Null);
                let mut event = match parsed {
                    Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                };
                event.insert("id".into(), json!(id));
                event.insert("type".into(), json!(kind));
                Value::Object(event)
            }
            other => json!({ "id": id, "type": other, "payload": payload }),
        }
    }
}

impl Default for ViewBus {
    fn default() -> Self {
        Self::new()
    }
}

/// The Qt side of a page view. Implemented by `host::QtHost` (shim) in
/// the shell; a stub keeps the state machine testable without Qt.
pub trait ViewHost {
    fn create(&mut self, id: &str, url: &str, rect: Option<CssRect>, visible: bool, incognito: bool);
    fn navigate(&mut self, id: &str, url: &str);
    fn set_bounds(&mut self, id: &str, rect: CssRect);
    fn set_visible(&mut self, id: &str, visible: bool);
    fn set_mask(&mut self, id: &str, holes: &[CssRect]);
    fn back(&mut self, id: &str);
    fn forward(&mut self, id: &str);
    fn reload(&mut self, id: &str);
    fn focus(&mut self, id: &str);
    fn paste(&mut self, id: &str, text: &str);
    fn action(&mut self, id: &str, verb: &str);
    fn run_js(&mut self, id: &str, token: &str, script: &str);
    fn snapshot(&mut self, id: &str, token: &str, full: bool, half: bool);
    fn find(&mut self, id: &str, text: &str, backwards: bool, case_sensitive: bool);
    fn zoom(&mut self, id: &str, factor: f64);
    fn print(&mut self, id: &str, path: &str);
    fn set_shortcuts(&mut self, bindings: &[Binding]);
    fn close(&mut self, id: &str);
}

/// Owns the live page views and drains [`ViewBus`] on the shell's pump.
pub struct Views<H: ViewHost> {
    bus: ViewBus,
    host: H,
    live: HashSet<String>,
}

impl<H: ViewHost> Views<H> {
    pub fn new(bus: ViewBus, host: H) -> Self {
        Self {
            bus,
            host,
            live: HashSet::new(),
        }
    }

    /// Drain the queues. `evaluate` runs JS on the main view.
    pub fn pump(&mut self, mut evaluate: impl FnMut(&str)) {
        let commands: Vec<Command> = self.bus.commands.lock().drain(..).collect();
        for command in commands {
            self.apply(command);
        }
        let events: Vec<Value> = self.bus.events.lock().drain(..).collect();
        for event in events {
            // `window.__liteauraViewEvent` is defined by the plugin module; the
            // guard means a missing handler is a no-op, not an error page.
            evaluate(&format!(
                "window.__liteauraViewEvent && window.__liteauraViewEvent({event})"
            ));
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Open {
                id,
                url,
                rect,
                visible,
                incognito,
            } => {
                if self.live.contains(&id) {
                    self.host.navigate(&id, &url);
                    if let Some(rect) = rect {
                        self.host.set_bounds(&id, rect);
                    }
                    self.host.set_visible(&id, visible);
                } else {
                    self.host.create(&id, &url, rect, visible, incognito);
                    self.live.insert(id);
                }
            }
            Command::Navigate { id, url } => {
                if self.live.contains(&id) {
                    self.host.navigate(&id, &url);
                }
            }
            Command::SetBounds { id, rect } => {
                if self.live.contains(&id) {
                    self.host.set_bounds(&id, rect);
                }
            }
            Command::SetVisible { id, visible } => {
                if self.live.contains(&id) {
                    self.host.set_visible(&id, visible);
                }
            }
            Command::SetMask { id, holes } => {
                if self.live.contains(&id) {
                    self.host.set_mask(&id, &holes);
                }
            }
            Command::Back { id } => {
                if self.live.contains(&id) {
                    self.host.back(&id);
                }
            }
            Command::Forward { id } => {
                if self.live.contains(&id) {
                    self.host.forward(&id);
                }
            }
            Command::Reload { id } => {
                if self.live.contains(&id) {
                    self.host.reload(&id);
                }
            }
            Command::Close { id } => {
                if self.live.remove(&id) {
                    self.host.close(&id);
                }
            }
            Command::CloseAll => {
                let mut ids: Vec<String> = self.live.drain().collect();
                ids.sort();
                for id in ids {
                    self.host.close(&id);
                }
            }
            Command::Focus { id } => {
                if self.live.contains(&id) {
                    self.host.focus(&id);
                }
            }
            Command::Paste { id, text } => {
                if self.live.contains(&id) {
                    self.host.paste(&id, &text);
                }
            }
            Command::Action { id, verb } => {
                if self.live.contains(&id) {
                    self.host.action(&id, &verb);
                }
            }
            Command::RunJs { id, token, script } => {
                if self.live.contains(&id) {
                    self.host.run_js(&id, &token, &script);
                }
            }
            Command::Snapshot { id, token, full, half } => {
                if self.live.contains(&id) {
                    self.host.snapshot(&id, &token, full, half);
                } else {
                    // The window waits for an answer; a closed tab gets one.
                    self.bus.push_event(json!({
                        "id": id,
                        "type": "snapshot",
                        "token": token,
                        "ok": false,
                    }));
                }
            }
            Command::Find {
                id,
                text,
                backwards,
                case_sensitive,
            } => {
                if self.live.contains(&id) {
                    self.host.find(&id, &text, backwards, case_sensitive);
                }
            }
            Command::Zoom { id, factor } => {
                if self.live.contains(&id) {
                    self.host.zoom(&id, factor);
                }
            }
            Command::Print { id, path } => {
                if self.live.contains(&id) {
                    self.host.print(&id, &path);
                } else {
                    // The window waits for an answer; a closed tab gets one.
                    self.bus.push_event(json!({
                        "id": id,
                        "type": "printed",
                        "ok": false,
                        "error": "no such view",
                    }));
                }
            }
            Command::SetShortcuts(bindings) => self.host.set_shortcuts(&bindings),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_rect_scales_by_device_ratio() {
        let rect = CssRect {
            x: 10.0,
            y: 20.0,
            w: 300.0,
            h: 200.0,
            dpr: 2.0,
            edge: false,
        };
        assert_eq!(rect.to_logical(), (20, 40, 600, 400));
    }

    #[test]
    fn missing_device_ratio_is_identity() {
        let value: Value = serde_json::from_str(r#"{"rect":{"x":0,"y":0,"w":5,"h":5}}"#).unwrap();
        assert_eq!(CssRect::parse(&value).unwrap().dpr, 1.0);
    }

    #[test]
    fn parses_open_command() {
        let value: Value = serde_json::from_str(
            r#"{"op":"open","id":"t1","url":"https://example.com/","rect":{"x":1,"y":2,"w":3,"h":4,"dpr":1},"visible":true}"#,
        )
        .unwrap();
        match Command::parse(&value).unwrap() {
            Command::Open {
                id,
                url,
                rect,
                visible,
                incognito,
            } => {
                assert_eq!(id, "t1");
                assert_eq!(url, "https://example.com/");
                assert!(visible);
                assert!(!incognito);
                assert_eq!(rect.unwrap().w, 3.0);
            }
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn parses_an_incognito_open_command() {
        let value: Value = serde_json::from_str(
            r#"{"op":"open","id":"t2","url":"https://example.com/","visible":true,"incognito":true}"#,
        )
        .unwrap();
        match Command::parse(&value).unwrap() {
            Command::Open { incognito, .. } => assert!(incognito),
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn unknown_operation_is_ignored() {
        let value: Value = serde_json::from_str(r#"{"op":"destroy","id":"t1"}"#).unwrap();
        assert!(Command::parse(&value).is_none());
    }

    /// A host that records calls, so the state machine is testable without Qt.
    #[derive(Default)]
    struct RecordingHost {
        calls: Vec<String>,
    }

    impl ViewHost for RecordingHost {
        fn create(&mut self, id: &str, url: &str, _rect: Option<CssRect>, visible: bool, incognito: bool) {
            self.calls.push(format!("create {id} {url} {visible} {incognito}"));
        }
        fn navigate(&mut self, id: &str, url: &str) {
            self.calls.push(format!("navigate {id} {url}"));
        }
        fn set_bounds(&mut self, id: &str, rect: CssRect) {
            self.calls.push(format!("bounds {id} {}x{}", rect.w, rect.h));
        }
        fn set_visible(&mut self, id: &str, visible: bool) {
            self.calls.push(format!("visible {id} {visible}"));
        }
        fn set_mask(&mut self, id: &str, holes: &[CssRect]) {
            self.calls.push(format!("mask {id} holes={}", holes.len()));
        }
        fn back(&mut self, id: &str) {
            self.calls.push(format!("back {id}"));
        }
        fn forward(&mut self, id: &str) {
            self.calls.push(format!("forward {id}"));
        }
        fn reload(&mut self, id: &str) {
            self.calls.push(format!("reload {id}"));
        }
        fn focus(&mut self, id: &str) {
            self.calls.push(format!("focus {id}"));
        }
        fn paste(&mut self, id: &str, text: &str) {
            self.calls.push(format!("paste {id} {text}"));
        }
        fn action(&mut self, id: &str, verb: &str) {
            self.calls.push(format!("action {id} {verb}"));
        }
        fn run_js(&mut self, id: &str, token: &str, script: &str) {
            self.calls.push(format!("runJs {id} {token} {script}"));
        }
        fn snapshot(&mut self, id: &str, token: &str, full: bool, half: bool) {
            self.calls.push(format!("snapshot {id} {token} {full} {half}"));
        }
        fn find(&mut self, id: &str, text: &str, backwards: bool, case_sensitive: bool) {
            self.calls.push(format!("find {id} {text:?} {backwards} {case_sensitive}"));
        }
        fn zoom(&mut self, id: &str, factor: f64) {
            self.calls.push(format!("zoom {id} {factor}"));
        }
        fn print(&mut self, id: &str, path: &str) {
            self.calls.push(format!("print {id} {path}"));
        }
        fn set_shortcuts(&mut self, bindings: &[Binding]) {
            self.calls.push(format!("shortcuts {}", bindings.len()));
        }
        fn close(&mut self, id: &str) {
            self.calls.push(format!("close {id}"));
        }
    }

    #[test]
    fn a_reloaded_app_closes_the_views_it_left_behind() {
        let bus = ViewBus::new();
        bus.handle_ipc(r#"liteaura:view:{"op":"open","id":"t1","url":"https://a/","visible":true}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"open","id":"t2","url":"https://b/","visible":false}"#);
        // The app view starts loading again; the new document opens its own.
        bus.close_all();
        bus.handle_ipc(r#"liteaura:view:{"op":"open","id":"t1","url":"https://c/","visible":true}"#);
        let mut views = Views::new(bus, RecordingHost::default());
        views.pump(|_| {});
        assert_eq!(
            views.host.calls,
            vec![
                "create t1 https://a/ true false",
                "create t2 https://b/ false false",
                "close t1",
                "close t2",
                // A fresh view, not the old one navigated.
                "create t1 https://c/ true false",
            ]
        );
    }

    #[test]
    fn commands_reach_the_host_in_order() {
        let bus = ViewBus::new();
        assert!(bus.handle_ipc(
            r#"liteaura:view:{"op":"open","id":"t1","url":"https://a/","rect":{"x":1,"y":2,"w":3,"h":4,"dpr":1},"visible":true}"#
        ));
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"navigate","id":"t1","url":"https://b/"}"#));
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"paste","id":"t1","text":"clip"}"#));
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"action","id":"t1","verb":"Copy"}"#));
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"close","id":"t1"}"#));
        // A command for a closed view is dropped.
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"back","id":"t1"}"#));

        let mut views = Views::new(bus, RecordingHost::default());
        views.pump(|_| {});
        assert_eq!(
            views.host.calls,
            vec![
                "create t1 https://a/ true false",
                "navigate t1 https://b/",
                "paste t1 clip",
                "action t1 Copy",
                "close t1",
            ]
        );
    }

    #[test]
    fn parses_a_paste_command() {
        let value: Value =
            serde_json::from_str(r#"{"op":"paste","id":"t1","text":"hello"}"#).unwrap();
        match Command::parse(&value).unwrap() {
            Command::Paste { id, text } => {
                assert_eq!(id, "t1");
                assert_eq!(text, "hello");
            }
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn a_paste_without_text_is_an_empty_paste() {
        let value: Value = serde_json::from_str(r#"{"op":"paste","id":"t1"}"#).unwrap();
        match Command::parse(&value).unwrap() {
            Command::Paste { text, .. } => assert!(text.is_empty()),
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn parses_an_action_command() {
        let value: Value =
            serde_json::from_str(r#"{"op":"action","id":"t1","verb":"Copy"}"#).unwrap();
        match Command::parse(&value).unwrap() {
            Command::Action { id, verb } => {
                assert_eq!(id, "t1");
                assert_eq!(verb, "Copy");
            }
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn parses_a_run_js_command() {
        let value: Value = serde_json::from_str(
            r#"{"op":"runJs","id":"t1","token":"agent-1","script":"1+1"}"#,
        )
        .unwrap();
        match Command::parse(&value).unwrap() {
            Command::RunJs { id, token, script } => {
                assert_eq!(id, "t1");
                assert_eq!(token, "agent-1");
                assert_eq!(script, "1+1");
            }
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn a_page_js_event_merges_its_token_and_result() {
        let event = ViewBus::view_event("t1", "page-js", r#"{"token":"agent-1","result":"{\"ok\":true}"}"#);
        assert_eq!(event["type"], "page-js");
        assert_eq!(event["id"], "t1");
        assert_eq!(event["token"], "agent-1");
        assert_eq!(event["result"], "{\"ok\":true}");
    }

    #[test]
    fn a_page_fullscreen_event_says_whether_it_began() {
        let event = ViewBus::view_event("t1", "fullscreen", "on");
        assert_eq!(event, json!({ "id": "t1", "type": "fullscreen", "on": true }));
        let event = ViewBus::view_event("t1", "fullscreen", "off");
        assert_eq!(event["on"], false);
    }

    #[test]
    fn a_context_menu_event_carries_its_payload() {
        let event = ViewBus::view_event("t1", "context-menu", r#"{"x":1,"y":2,"editable":true}"#);
        assert_eq!(event["type"], "context-menu");
        assert_eq!(event["menu"]["editable"], true);
        assert_eq!(event["menu"]["x"], 1.0);
    }

    #[test]
    fn page_menus_and_script_answers_reach_the_plugin() {
        // A right-click on a page and a page script's answer (the password
        // fill) are both view events: dropping either leaves the Browser
        // without its page menu or its autofill.
        for kind in [
            "context-menu", "page-js", "load", "url", "title", "icon", "new-window", "fullscreen",
            "find", "printed", "shortcut", "snapshot",
        ] {
            assert!(ViewBus::forwards(kind), "{kind} is dropped");
        }
        assert!(!ViewBus::forwards("crashed"));
    }

    #[test]
    fn parses_a_mask_with_holes() {
        let value: Value = serde_json::from_str(
            r#"{"op":"setMask","id":"t1","holes":[{"x":10,"y":20,"w":30,"h":40,"dpr":1}]}"#,
        )
        .unwrap();
        match Command::parse(&value).unwrap() {
            Command::SetMask { holes, .. } => assert_eq!(holes.len(), 1),
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn a_mask_without_holes_is_an_empty_clip() {
        let value: Value =
            serde_json::from_str(r#"{"op":"setMask","id":"t1"}"#).unwrap();
        match Command::parse(&value).unwrap() {
            Command::SetMask { holes, .. } => assert!(holes.is_empty()),
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn parses_find_zoom_and_print() {
        let find: Value = serde_json::from_str(
            r#"{"op":"find","id":"t1","text":"foo","backwards":true,"caseSensitive":false}"#,
        )
        .unwrap();
        assert_eq!(
            Command::parse(&find).unwrap(),
            Command::Find {
                id: "t1".into(),
                text: "foo".into(),
                backwards: true,
                case_sensitive: false,
            }
        );
        let stop: Value = serde_json::from_str(r#"{"op":"stopFind","id":"t1"}"#).unwrap();
        match Command::parse(&stop).unwrap() {
            Command::Find { text, .. } => assert!(text.is_empty()),
            other => panic!("wrong command: {other:?}"),
        }
        let zoom = |raw: &str| match Command::parse(&serde_json::from_str(raw).unwrap()).unwrap() {
            Command::Zoom { factor, .. } => factor,
            other => panic!("wrong command: {other:?}"),
        };
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1","factor":1.25}"#), 1.25);
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1","level":150}"#), 1.5);
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1","factor":2,"reset":true}"#), 1.0);
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1"}"#), 1.0);
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1","factor":40}"#), ZOOM_MAX);
        assert_eq!(zoom(r#"{"op":"zoom","id":"t1","factor":-1}"#), 1.0);
        let print: Value =
            serde_json::from_str(r#"{"op":"print","id":"t1","path":"/home/u/Downloads/a.pdf"}"#).unwrap();
        assert_eq!(
            Command::parse(&print).unwrap(),
            Command::Print { id: "t1".into(), path: "/home/u/Downloads/a.pdf".into() }
        );
    }

    #[test]
    fn set_shortcuts_needs_no_view() {
        let bus = ViewBus::new();
        assert!(bus.handle_ipc(
            r#"liteaura:view:{"op":"setShortcuts","shortcuts":[{"keys":"Ctrl+K","action":"palette"}]}"#
        ));
        assert!(bus.handle_ipc(r#"liteaura:view:{"op":"setShortcuts"}"#));
        let mut views = Views::new(bus, RecordingHost::default());
        views.pump(|_| {});
        let defaults = keys::default_bindings().len();
        assert_eq!(views.host.calls, vec!["shortcuts 1".to_string(), format!("shortcuts {defaults}")]);
    }

    #[test]
    fn page_tools_reach_live_views_and_a_dead_print_is_answered() {
        let bus = ViewBus::new();
        bus.handle_ipc(r#"liteaura:view:{"op":"open","id":"t1","url":"https://a/","visible":true}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"find","id":"t1","text":"x"}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"zoom","id":"t1","factor":1.1}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"print","id":"t1","path":"p.pdf"}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"find","id":"t9","text":"x"}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"print","id":"t9","path":"p.pdf"}"#);
        let mut views = Views::new(bus, RecordingHost::default());
        let mut evaluated = Vec::new();
        views.pump(|js| evaluated.push(js.to_string()));
        assert_eq!(
            views.host.calls,
            vec![
                "create t1 https://a/ true false",
                "find t1 \"x\" false false",
                "zoom t1 1.1",
                "print t1 p.pdf",
            ]
        );
        assert_eq!(evaluated.len(), 1);
        assert!(evaluated[0].contains("\"printed\""), "{}", evaluated[0]);
        assert!(evaluated[0].contains("\"t9\""));
    }

    #[test]
    fn a_snapshot_reaches_a_live_view_and_a_dead_one_is_answered() {
        let bus = ViewBus::new();
        bus.handle_ipc(r#"liteaura:view:{"op":"open","id":"t1","url":"https://a/","visible":true}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"snapshot","id":"t1","token":"s1"}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"snapshot","id":"t1","token":"s3","full":true}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"snapshot","id":"t1","token":"s4","half":true}"#);
        bus.handle_ipc(r#"liteaura:view:{"op":"snapshot","id":"t9","token":"s2"}"#);
        let mut views = Views::new(bus, RecordingHost::default());
        let mut evaluated = Vec::new();
        views.pump(|js| evaluated.push(js.to_string()));
        assert!(views.host.calls.contains(&"snapshot t1 s1 false false".to_string()));
        assert!(views.host.calls.contains(&"snapshot t1 s3 true false".to_string()));
        assert!(views.host.calls.contains(&"snapshot t1 s4 false true".to_string()));
        assert!(!views.host.calls.iter().any(|call| call.contains("t9")));
        assert_eq!(evaluated.len(), 1);
        assert!(evaluated[0].contains(r#""token":"s2""#) && evaluated[0].contains(r#""ok":false"#));
        let event = ViewBus::view_event("t1", "snapshot", r#"{"token":"s1","ok":true,"url":"data:x"}"#);
        assert_eq!(event, json!({ "id": "t1", "type": "snapshot", "token": "s1", "ok": true, "url": "data:x" }));
    }

    #[test]
    fn find_and_printed_events_merge_their_payloads() {
        let event = ViewBus::view_event("t1", "find", r#"{"count":4,"index":2}"#);
        assert_eq!(event, json!({ "id": "t1", "type": "find", "count": 4, "index": 2 }));
        let event = ViewBus::view_event("t1", "printed", r#"{"ok":true,"path":"/d/a.pdf"}"#);
        assert_eq!(event["type"], "printed");
        assert_eq!(event["ok"], true);
        assert_eq!(event["path"], "/d/a.pdf");
        let event = ViewBus::view_event("t1", "shortcut", r#"{"action":"find","keys":"ctrl+f"}"#);
        assert_eq!(event["action"], "find");
        assert_eq!(event["key"], "f");
        assert_eq!(event["ctrlKey"], true);
    }
}
