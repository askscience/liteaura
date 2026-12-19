//! Every page's `<select>` opens an in-page list instead of the platform popup.
//!
//! QtWebEngine 6.8 crashes the whole shell when a native `<select>` dropdown
//! opens: on X11 (QTBUG-135036, fixed upstream in Qt 6.9.2) and on Wayland too
//! (a segfault in QtWaylandClient 6.8.2 when the popup opens). The shell's own
//! controls already avoid the popup (web/ui `useSelectMenu()`); this script,
//! injected at document creation into every frame of every view, does the
//! same for web pages in the Browser. See `js/select-menu.js`.

/// The document-start script. Compiled in, like the YouTube scriptlet.
pub const SELECT_MENU_JS: &str = include_str!("../js/select-menu.js");

/// The name it is registered under (never gated by the shield).
pub const SCRIPT_NAME: &str = "liteaura:select-menu";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_the_guarded_script_that_keeps_the_popup_closed() {
        assert!(SELECT_MENU_JS.contains("window.__liteauraSelectMenu"));
        assert!(SELECT_MENU_JS.contains("e.preventDefault()"));
        assert!(SELECT_MENU_JS.contains("selectMenuArmed"));
        assert!(SELECT_MENU_JS.trim_end().ends_with("})();"));
        assert_ne!(SCRIPT_NAME, crate::youtube::SCRIPT_NAME);
    }
}
