//! `ViewHost` implementation on top of the Qt shim.

use crate::browse::{CssRect, ViewHost};
use crate::keys::{self, Binding};
use crate::shim;

pub struct QtHost;

impl ViewHost for QtHost {
    fn create(&mut self, id: &str, url: &str, rect: Option<CssRect>, visible: bool, incognito: bool) {
        let (x, y, w, h) = rect.map(CssRect::to_logical).unwrap_or((0, 0, 0, 0));
        shim::view_create(id, url, x, y, w, h, visible, incognito);
    }

    fn navigate(&mut self, id: &str, url: &str) {
        shim::view_navigate(id, url);
    }

    fn set_bounds(&mut self, id: &str, rect: CssRect) {
        let (x, y, w, h) = rect.to_logical();
        shim::view_bounds(id, x, y, w, h);
    }

    fn set_visible(&mut self, id: &str, visible: bool) {
        shim::view_visible(id, visible);
    }

    fn set_mask(&mut self, id: &str, holes: &[CssRect]) {
        shim::view_mask(id, holes);
    }

    fn back(&mut self, id: &str) {
        shim::view_back(id);
    }

    fn forward(&mut self, id: &str) {
        shim::view_forward(id);
    }

    fn reload(&mut self, id: &str) {
        shim::view_reload(id);
    }

    fn focus(&mut self, id: &str) {
        shim::view_focus(id);
    }

    fn paste(&mut self, id: &str, text: &str) {
        shim::view_paste(id, text);
    }

    fn action(&mut self, id: &str, verb: &str) {
        shim::view_action(id, verb);
    }

    fn run_js(&mut self, id: &str, token: &str, script: &str) {
        shim::view_run_js(id, token, script);
    }

    fn snapshot(&mut self, id: &str, token: &str, full: bool, half: bool) {
        shim::view_snapshot(id, token, full, half);
    }

    fn find(&mut self, id: &str, text: &str, backwards: bool, case_sensitive: bool) {
        shim::view_find(id, text, backwards, case_sensitive);
    }

    fn zoom(&mut self, id: &str, factor: f64) {
        shim::view_zoom(id, factor);
    }

    fn print(&mut self, id: &str, path: &str) {
        shim::view_print(id, path);
    }

    fn set_shortcuts(&mut self, bindings: &[Binding]) {
        shim::set_shortcuts(&keys::bindings_json(bindings));
    }

    fn close(&mut self, id: &str) {
        shim::view_close(id);
    }
}
