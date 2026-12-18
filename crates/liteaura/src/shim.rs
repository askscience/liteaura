//! The C ABI declared in `shim/liteaura_qt.h`, plus small safe wrappers.
//!
//! Every function here must be called on the Qt main thread — except
//! [`pump_rate`], which is safe from any thread. The shell's callbacks
//! (extern "C" fns in `main.rs`) are invoked on that thread too.

use std::ffi::{c_char, c_void, CString};

pub type IpcCallback = extern "C" fn(*mut c_void, *const c_char);
pub type ViewCallback = extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char);
pub type PumpCallback = extern "C" fn(*mut c_void);
pub type JsCallback = extern "C" fn(*mut c_void, i32, *const c_char);
/// Returns 1 to block the request, 0 to allow it.
pub type FilterCallback =
    extern "C" fn(*mut c_void, *const c_char, *const c_char, i32, *const c_char) -> i32;
/// A child's web filter: null allows, `"!"` blocks, anything else redirects.
pub type FamilyCallback = extern "C" fn(*mut c_void, *const c_char, i32) -> *const c_char;
/// Returns a User-Agent to force for this host, or null.
pub type UaCallback = extern "C" fn(*mut c_void, *const c_char) -> *const c_char;
/// One download lifecycle event: `(userdata, id, kind, payload_json)`.
pub type DownloadCallback =
    extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char);
/// One clipboard event from a page view: `(userdata, kind, text)`.
pub type ClipboardCallback = extern "C" fn(*mut c_void, *const c_char, *const c_char);

/// One Touch Bar frame: `(userdata, pixels, width, height, stride)`, 32-bit
/// XRGB rows, valid only for the duration of the call.
pub type BarFrameCallback = extern "C" fn(*mut c_void, *const u8, i32, i32, i32);

extern "C" {
    pub fn liteaura_qt_run(
        url: *const c_char,
        data_dir: *const c_char,
        probe: i32,
        ipc: IpcCallback,
        view: ViewCallback,
        pump: PumpCallback,
        js: JsCallback,
        userdata: *mut c_void,
    ) -> i32;
    pub fn liteaura_qt_inject_script(name: *const c_char, source: *const c_char);
    pub fn liteaura_qt_set_filter_scripts(on: i32);
    pub fn liteaura_qt_set_window(title: *const c_char, width: i32, height: i32);
    pub fn liteaura_qt_set_fullscreen(fullscreen: i32);
    pub fn liteaura_qt_set_strings(strings_json: *const c_char);
    pub fn liteaura_qt_quit();
    pub fn liteaura_qt_main_load(url: *const c_char);
    pub fn liteaura_qt_main_zoom(factor: f64);
    pub fn liteaura_qt_main_run_js(script: *const c_char, callback_id: i32);
    pub fn liteaura_qt_main_renderer_pid() -> i64;
    pub fn liteaura_qt_print_html(id: *const c_char, html: *const c_char, options_json: *const c_char);
    pub fn liteaura_qt_pump_rate(interval_ms: i32, wake: i32);
    pub fn liteaura_qt_set_color_scheme(scheme: *const c_char);
    pub fn liteaura_qt_set_tooltip_colors(bg: *const c_char, fg: *const c_char, border: *const c_char);
    pub fn liteaura_qt_screen_dpi() -> f64;
    pub fn liteaura_qt_screen_size(width: *mut i32, height: *mut i32);
    pub fn liteaura_qt_view_create(
        id: *const c_char,
        url: *const c_char,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        visible: i32,
        incognito: i32,
    );
    pub fn liteaura_qt_view_navigate(id: *const c_char, url: *const c_char);
    pub fn liteaura_qt_view_bounds(id: *const c_char, x: i32, y: i32, w: i32, h: i32);
    pub fn liteaura_qt_view_visible(id: *const c_char, visible: i32);
    pub fn liteaura_qt_view_mask(id: *const c_char, holes_json: *const c_char);
    pub fn liteaura_qt_view_snapshot(id: *const c_char, token: *const c_char, full: i32, half: i32);
    pub fn liteaura_qt_view_back(id: *const c_char);
    pub fn liteaura_qt_view_forward(id: *const c_char);
    pub fn liteaura_qt_view_reload(id: *const c_char);
    pub fn liteaura_qt_view_focus(id: *const c_char);
    pub fn liteaura_qt_view_paste(id: *const c_char, text: *const c_char);
    pub fn liteaura_qt_view_action(id: *const c_char, verb: *const c_char);
    pub fn liteaura_qt_view_run_js(id: *const c_char, token: *const c_char, script: *const c_char);
    pub fn liteaura_qt_view_find(id: *const c_char, text: *const c_char, backwards: i32, case_sensitive: i32);
    pub fn liteaura_qt_view_zoom(id: *const c_char, factor: f64);
    pub fn liteaura_qt_view_print(id: *const c_char, path: *const c_char);
    pub fn liteaura_qt_set_shortcuts(bindings_json: *const c_char);
    pub fn liteaura_qt_view_close(id: *const c_char);
    pub fn liteaura_qt_set_filter_cb(cb: FilterCallback, userdata: *mut c_void);
    pub fn liteaura_qt_set_family(cb: FamilyCallback, youtube_restrict: i32, doh_template: *const c_char);
    pub fn liteaura_qt_set_ua_cb(cb: UaCallback, userdata: *mut c_void);
    pub fn liteaura_qt_set_download_cb(cb: DownloadCallback, userdata: *mut c_void);
    pub fn liteaura_qt_set_download_dir(dir: *const c_char);
    pub fn liteaura_qt_download_action(id: *const c_char, action: *const c_char);
    pub fn liteaura_qt_set_clipboard_cb(cb: ClipboardCallback, userdata: *mut c_void);
    pub fn liteaura_qt_bar_create(
        url: *const c_char,
        width: i32,
        height: i32,
        cb: BarFrameCallback,
        userdata: *mut c_void,
    ) -> i32;
    pub fn liteaura_qt_bar_run_js(script: *const c_char);
    pub fn liteaura_qt_bar_reload();
    pub fn liteaura_qt_send_function_key(number: i32);
}

fn cs(value: &str) -> CString {
    CString::new(value).expect("shell strings carry no NUL")
}

pub fn inject_script(name: &str, source: &str) {
    unsafe { liteaura_qt_inject_script(cs(name).as_ptr(), cs(source).as_ptr()) }
}

/// Include (or leave out) the ad-filter scriptlets — currently the YouTube one —
/// in every view's document-start collection, and re-apply the collection to the
/// live views.
///
/// The collection is read when a document is created, so a change here lands on
/// the next navigation of an already-open tab and immediately on new ones.
pub fn set_filter_scripts(on: bool) {
    unsafe { liteaura_qt_set_filter_scripts(i32::from(on)) }
}

pub fn set_window(title: &str, width: f64, height: f64) {
    unsafe {
        liteaura_qt_set_window(
            cs(title).as_ptr(),
            width.round() as i32,
            height.round() as i32,
        )
    }
}

pub fn set_fullscreen(fullscreen: bool) {
    unsafe { liteaura_qt_set_fullscreen(i32::from(fullscreen)) }
}

/// Hand the C++ side its strings (file-dialog titles, name filters) as one
/// `{ "key": "text" }` JSON map; unknown keys keep the literals in `liteaura.cpp`.
pub fn set_strings(strings_json: &str) {
    unsafe { liteaura_qt_set_strings(cs(strings_json).as_ptr()) }
}

pub fn quit() {
    unsafe { liteaura_qt_quit() }
}

pub fn main_load(url: &str) {
    unsafe { liteaura_qt_main_load(cs(url).as_ptr()) }
}

pub fn main_zoom(factor: f64) {
    unsafe { liteaura_qt_main_zoom(factor) }
}

/// Run JS on the main view; `callback_id` labels the result for [`JsCallback`].
pub fn main_run_js(script: &str, callback_id: i32) {
    unsafe { liteaura_qt_main_run_js(cs(script).as_ptr(), callback_id) }
}

/// The pid of the app view's renderer process, 0 when it has none.
pub fn main_renderer_pid() -> i64 {
    unsafe { liteaura_qt_main_renderer_pid() }
}

/// Print an HTML document to PDF (see `liteaura_qt_print_html`); the bytes come
/// back to the app view as `window.__liteauraPrinted`.
pub fn print_html(id: &str, html: &str, options_json: &str) {
    unsafe { liteaura_qt_print_html(cs(id).as_ptr(), cs(html).as_ptr(), cs(options_json).as_ptr()) }
}

/// Set the pump's interval and, with `wake`, run the pump once as soon as the
/// GUI thread is free. Thread-safe: both are queued onto the GUI thread, and
/// the call is a no-op before the event loop is up.
pub fn pump_rate(interval_ms: i32, wake: bool) {
    unsafe { liteaura_qt_pump_rate(interval_ms, i32::from(wake)) }
}

pub fn screen_dpi() -> f64 {
    unsafe { liteaura_qt_screen_dpi() }
}

pub fn screen_size() -> (i32, i32) {
    let (mut width, mut height) = (0, 0);
    unsafe { liteaura_qt_screen_size(&mut width, &mut height) }
    (width, height)
}

pub fn view_create(id: &str, url: &str, x: i32, y: i32, w: i32, h: i32, visible: bool, incognito: bool) {
    unsafe {
        liteaura_qt_view_create(
            cs(id).as_ptr(),
            cs(url).as_ptr(),
            x,
            y,
            w,
            h,
            i32::from(visible),
            i32::from(incognito),
        )
    }
}

pub fn view_navigate(id: &str, url: &str) {
    unsafe { liteaura_qt_view_navigate(cs(id).as_ptr(), cs(url).as_ptr()) }
}

pub fn view_bounds(id: &str, x: i32, y: i32, w: i32, h: i32) {
    unsafe { liteaura_qt_view_bounds(cs(id).as_ptr(), x, y, w, h) }
}

pub fn view_visible(id: &str, visible: bool) {
    unsafe { liteaura_qt_view_visible(cs(id).as_ptr(), i32::from(visible)) }
}

/// Clip a view to everything but `holes` (CSS rects the page wants to show
/// *through* the otherwise always-on-top native page). Serialized by hand: the
/// holes are a flat, fixed shape and pulling in a serde derive for four numbers
/// is not worth the dependency.
pub fn view_mask(id: &str, holes: &[crate::browse::CssRect]) {
    let mut json = String::from("[");
    for (i, hole) in holes.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str(&format!(
            "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"dpr\":{},\"edge\":{}}}",
            hole.x, hole.y, hole.w, hole.h, hole.dpr, hole.edge
        ));
    }
    json.push(']');
    unsafe { liteaura_qt_view_mask(cs(id).as_ptr(), cs(&json).as_ptr()) }
}

/// Tell Qt (and through it, the pages) which colour scheme the app is using,
/// so `prefers-color-scheme` matches the Ink/Dusk theme.
pub fn set_color_scheme(scheme: &str) {
    unsafe { liteaura_qt_set_color_scheme(cs(scheme).as_ptr()) }
}

/// The app theme's colours for Qt's tooltips (`#rrggbb` each; an empty or
/// malformed one leaves the tooltips as they are).
pub fn set_tooltip_colors(bg: &str, fg: &str, border: &str) {
    unsafe { liteaura_qt_set_tooltip_colors(cs(bg).as_ptr(), cs(fg).as_ptr(), cs(border).as_ptr()) }
}

pub fn view_back(id: &str) {
    unsafe { liteaura_qt_view_back(cs(id).as_ptr()) }
}

pub fn view_forward(id: &str) {
    unsafe { liteaura_qt_view_forward(cs(id).as_ptr()) }
}

pub fn view_reload(id: &str) {
    unsafe { liteaura_qt_view_reload(cs(id).as_ptr()) }
}

pub fn view_focus(id: &str) {
    unsafe { liteaura_qt_view_focus(cs(id).as_ptr()) }
}

/// Paste `text` into a child view (the Clipboard menu's pick for a Browser
/// page). Clipboard text is user data, so a stray NUL must not panic the
/// shell — it is truncated instead.
pub fn view_paste(id: &str, text: &str) {
    let text = CString::new(text).unwrap_or_default();
    unsafe { liteaura_qt_view_paste(cs(id).as_ptr(), text.as_ptr()) }
}

/// Run one named engine action on a page view's focused element (the app's
/// context menu over a page: Cut / Copy / Paste / SelectAll).
pub fn view_action(id: &str, verb: &str) {
    unsafe { liteaura_qt_view_action(cs(id).as_ptr(), cs(verb).as_ptr()) }
}

/// Take a picture of a page view; the answer arrives as a `snapshot` view
/// event: the whole picture (`full`, or when the last one cannot be updated),
/// the changed parts, or `same`. `half` takes it at half the resolution.
pub fn view_snapshot(id: &str, token: &str, full: bool, half: bool) {
    unsafe {
        liteaura_qt_view_snapshot(cs(id).as_ptr(), cs(token).as_ptr(), i32::from(full), i32::from(half))
    }
}

/// Run a page script; the answer arrives as a `page-js` view event. Scripts
/// come from the Browser window's AI bridge, so they are UTF-8 JSON text, not
/// shell-owned literals — a stray NUL truncates instead of panicking.
pub fn view_run_js(id: &str, token: &str, script: &str) {
    let script = CString::new(script).unwrap_or_default();
    unsafe {
        liteaura_qt_view_run_js(
            cs(id).as_ptr(),
            cs(token).as_ptr(),
            script.as_ptr(),
        )
    }
}

/// Find in a page view (empty `text` ends the find); the engine answers with
/// a `find` view event. The text is what the user typed: a stray NUL
/// truncates instead of panicking.
pub fn view_find(id: &str, text: &str, backwards: bool, case_sensitive: bool) {
    let text = CString::new(text).unwrap_or_default();
    unsafe {
        liteaura_qt_view_find(
            cs(id).as_ptr(),
            text.as_ptr(),
            i32::from(backwards),
            i32::from(case_sensitive),
        )
    }
}

/// Set a page view's own zoom (a factor on top of the interface scale).
pub fn view_zoom(id: &str, factor: f64) {
    unsafe { liteaura_qt_view_zoom(cs(id).as_ptr(), factor) }
}

/// Print a page view to a PDF at `path`; answered by a `printed` view event.
/// The name comes from the page title, so a stray NUL truncates.
pub fn view_print(id: &str, path: &str) {
    let path = CString::new(path).unwrap_or_default();
    unsafe { liteaura_qt_view_print(cs(id).as_ptr(), path.as_ptr()) }
}

/// Replace the page-view key filter's accelerators (`keys::bindings_json`).
/// Safe before `liteaura_qt_run`: the shim only records them.
pub fn set_shortcuts(bindings_json: &str) {
    let json = CString::new(bindings_json).unwrap_or_default();
    unsafe { liteaura_qt_set_shortcuts(json.as_ptr()) }
}

pub fn view_close(id: &str) {
    unsafe { liteaura_qt_view_close(cs(id).as_ptr()) }
}

pub fn set_filter_cb(cb: FilterCallback) {
    unsafe { liteaura_qt_set_filter_cb(cb, std::ptr::null_mut()) }
}

/// Turn on a child's web filter. Must run before `liteaura_qt_run`: the DNS
/// mode is set when the application is created. `doh` empty = system DNS.
pub fn set_family(cb: FamilyCallback, youtube_restrict: bool, doh: &str) {
    let doh = std::ffi::CString::new(doh).unwrap_or_default();
    unsafe { liteaura_qt_set_family(cb, i32::from(youtube_restrict), doh.as_ptr()) }
}

pub fn set_ua_cb(cb: UaCallback) {
    unsafe { liteaura_qt_set_ua_cb(cb, std::ptr::null_mut()) }
}

pub fn set_download_cb(cb: DownloadCallback) {
    unsafe { liteaura_qt_set_download_cb(cb, std::ptr::null_mut()) }
}

pub fn set_download_dir(dir: &str) {
    unsafe { liteaura_qt_set_download_dir(cs(dir).as_ptr()) }
}

pub fn download_action(id: &str, action: &str) {
    unsafe { liteaura_qt_download_action(cs(id).as_ptr(), cs(action).as_ptr()) }
}

pub fn set_clipboard_cb(cb: ClipboardCallback) {
    unsafe { liteaura_qt_set_clipboard_cb(cb, std::ptr::null_mut()) }
}

/// Create the off-screen Touch Bar view; false until the scene is ready.
pub fn bar_create(url: &str, width: i32, height: i32, cb: BarFrameCallback) -> bool {
    unsafe { liteaura_qt_bar_create(cs(url).as_ptr(), width, height, cb, std::ptr::null_mut()) != 0 }
}

/// Evaluate a script in the Touch Bar page.
pub fn bar_run_js(script: &str) {
    unsafe { liteaura_qt_bar_run_js(cs(script).as_ptr()) }
}

pub fn bar_reload() {
    unsafe { liteaura_qt_bar_reload() }
}

/// Press and release F1..F12 in whatever has the keyboard focus.
pub fn send_function_key(number: i32) {
    unsafe { liteaura_qt_send_function_key(number) }
}
