//! Put a PNG on the session's clipboard.
//!
//! The app's clipboard service (web/js/clipboard.js) only carries text, and
//! a kiosk webview may refuse the async Clipboard API's image write, so the
//! local copy goes through a helper that takes the bytes on stdin, forks into
//! the background and serves the clipboard as `image/png` until something
//! else is copied: `wl-copy` on the Wayland session, `xclip` on an older X11
//! one. The window falls back to the browser API when this is not possible
//! (no helper, a remote client).

use std::io::Write;
use std::process::{Command, Stdio};

/// Is the helper for this session on the PATH?
pub fn available() -> bool {
    if shiny_wlcapture::available() {
        which("wl-copy")
    } else {
        which("xclip")
    }
}

fn which(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

/// Copy `png` to the session's clipboard.
pub fn copy_png(png: &[u8]) -> Result<(), String> {
    let mut cmd = if let Some(socket) = shiny_wlcapture::socket() {
        if !which("wl-copy") {
            return Err("wl-copy is not installed".into());
        }
        let mut c = Command::new("wl-copy");
        c.args(["--type", "image/png"]).env("WAYLAND_DISPLAY", socket);
        c
    } else {
        if !which("xclip") {
            return Err("xclip is not installed".into());
        }
        let display = crate::grab::display_name().ok_or(crate::grab::UNSUPPORTED)?;
        let mut c = Command::new("xclip");
        c.args(["-selection", "clipboard", "-t", "image/png", "-i"]).env("DISPLAY", display);
        c
    };
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        // Not piped: the forked selection server keeps its copy of the
        // descriptors open, so reading a pipe to its end would block here.
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    child
        .stdin
        .take()
        .ok_or_else(|| format!("{name} has no stdin"))?
        .write_all(png)
        .map_err(|e| format!("{name}: {e}"))?;
    // Both exit once they have forked their selection server.
    let status = child.wait().map_err(|e| format!("{name}: {e}"))?;
    if !status.success() {
        return Err(format!("{name} failed ({status})"));
    }
    Ok(())
}
