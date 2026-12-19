//! One still frame of the screen.
//!
//! - **Wayland** (the LiteAura session runs sway): `wlr-screencopy` through
//!   `shiny-wlcapture`, every output copied once into one picture of the
//!   layout.
//! - **X11** (hosts from before the Wayland session): one plain `GetImage` of
//!   the root window, with the connection and pixel-format rules Capture uses.
//!
//! Either way everything the compositor shows is in it, the shell's native
//! views (the Browser's page) included. With neither (no session at all)
//! [`grab`] fails with [`UNSUPPORTED`].

use image::RgbaImage;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat};

use crate::Rect;

/// The message shown when there is no screen to read.
pub const UNSUPPORTED: &str = "screenshots need the LiteAura session: there is no screen to read";

/// The X display to read: `$DISPLAY` when set, otherwise the lowest local
/// display with a socket. The server runs as a systemd user service, which
/// does not inherit the graphical session's environment (same rule as
/// Capture's `display_name`).
pub fn display_name() -> Option<String> {
    if let Some(d) = std::env::var_os("DISPLAY").filter(|d| !d.is_empty()) {
        return Some(d.to_string_lossy().into_owned());
    }
    let names = std::fs::read_dir("/tmp/.X11-unix")
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned());
    lowest_display(names)
}

/// `:N` for the lowest `XN` socket name.
fn lowest_display(names: impl Iterator<Item = String>) -> Option<String> {
    names
        .filter_map(|n| n.strip_prefix('X')?.parse::<u32>().ok())
        .min()
        .map(|n| format!(":{n}"))
}

/// Is there a Wayland compositor to read? It wins over an X display.
fn wayland() -> bool {
    shiny_wlcapture::available()
}

/// Is there a screen this process can read? (Cheap: no connection.)
pub fn available() -> bool {
    wayland() || display_name().is_some()
}

/// What the window shows as "display": the Wayland socket or the X display.
pub fn display_label() -> Option<String> {
    if let Some(p) = shiny_wlcapture::socket() {
        return p.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    display_name()
}

/// The session kind, for the window's message (`x11`, `wayland`, ...).
pub fn session_type() -> String {
    if wayland() {
        return "wayland".into();
    }
    std::env::var("XDG_SESSION_TYPE").unwrap_or_default()
}

/// The screen size in pixels.
pub fn screen_size() -> Result<(u32, u32), String> {
    if wayland() {
        let c = shiny_wlcapture::Capture::open(false)?;
        return Ok((c.width, c.height));
    }
    let display = display_name().ok_or(UNSUPPORTED)?;
    let (conn, n) = x11rb::connect(Some(&display)).map_err(|e| format!("{UNSUPPORTED} ({display}: {e})"))?;
    let s = &conn.setup().roots[n];
    Ok((s.width_in_pixels as u32, s.height_in_pixels as u32))
}

/// Grab `want` (screen pixels; the whole screen when `None`) as RGBA.
pub fn grab(want: Option<Rect>) -> Result<RgbaImage, String> {
    if wayland() {
        return grab_wayland(want);
    }
    let display = display_name().ok_or(UNSUPPORTED)?;
    let (conn, n) = x11rb::connect(Some(&display)).map_err(|e| format!("{UNSUPPORTED} ({display}: {e})"))?;
    let screen = &conn.setup().roots[n];
    let (root, sw, sh, depth) = (
        screen.root,
        screen.width_in_pixels as u32,
        screen.height_in_pixels as u32,
        screen.root_depth,
    );
    let bpp = conn
        .setup()
        .pixmap_formats
        .iter()
        .find(|f| f.depth == depth)
        .map(|f| f.bits_per_pixel)
        .unwrap_or(0);
    if bpp != 32 {
        return Err(format!("unsupported X pixel format: depth {depth}, {bpp} bpp"));
    }
    // Red in the low byte (RGBX) instead of the usual BGRX?
    let red_low = screen
        .allowed_depths
        .iter()
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.visual_id == screen.root_visual)
        .map(|v| v.red_mask == 0xff)
        .unwrap_or(false);
    let bounds = Rect::new(0, 0, sw, sh);
    let r = match want {
        Some(w) => w.intersect(&bounds),
        None => bounds,
    };
    if r.is_empty() {
        return Err("the area is outside the screen".into());
    }
    let reply = conn
        .get_image(ImageFormat::Z_PIXMAP, root, r.x as i16, r.y as i16, r.w as u16, r.h as u16, !0)
        .map_err(|e| format!("X GetImage failed: {e}"))?
        .reply()
        .map_err(|e| format!("X GetImage failed: {e}"))?;
    let rgba = bgrx_to_rgba(&reply.data, r.w as usize, r.h as usize, red_low)?;
    RgbaImage::from_raw(r.w, r.h, rgba).ok_or_else(|| "the X server sent a short image".to_string())
}

fn grab_wayland(want: Option<Rect>) -> Result<RgbaImage, String> {
    let mut c = shiny_wlcapture::Capture::open(false)?;
    c.snapshot()?;
    let bounds = Rect::new(0, 0, c.width, c.height);
    let r = match want {
        Some(w) => w.intersect(&bounds),
        None => bounds,
    };
    if r.is_empty() {
        return Err("the area is outside the screen".into());
    }
    let px = c.region(shiny_wlcapture::Area::new(r.x, r.y, r.w, r.h));
    let rgba = bgrx_to_rgba(px, r.w as usize, r.h as usize, false)?;
    RgbaImage::from_raw(r.w, r.h, rgba).ok_or_else(|| "the compositor sent a short image".to_string())
}

/// Packed 32-bit pixels (BGRX, or RGBX when `red_low`) to opaque RGBA.
pub fn bgrx_to_rgba(px: &[u8], w: usize, h: usize, red_low: bool) -> Result<Vec<u8>, String> {
    let n = w * h * 4;
    if px.len() < n {
        return Err("the X server sent a short image".into());
    }
    let mut out = vec![0u8; n];
    let (dst, _) = out.as_chunks_mut::<4>();
    let (src, _) = px[..n].as_chunks::<4>();
    for (o, i) in dst.iter_mut().zip(src) {
        if red_low {
            o[0] = i[0];
            o[2] = i[2];
        } else {
            o[0] = i[2];
            o[2] = i[0];
        }
        o[1] = i[1];
        o[3] = 255;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lowest_display_socket_wins() {
        let names = ["X1", "X0", "lock", "X10"].map(String::from);
        assert_eq!(lowest_display(names.into_iter()), Some(":0".into()));
        assert_eq!(lowest_display(std::iter::empty()), None);
    }

    #[test]
    fn bgrx_becomes_opaque_rgba() {
        let px = [10, 20, 30, 0, 1, 2, 3, 0];
        assert_eq!(bgrx_to_rgba(&px, 2, 1, false).unwrap(), vec![30, 20, 10, 255, 3, 2, 1, 255]);
        assert_eq!(bgrx_to_rgba(&px, 2, 1, true).unwrap(), vec![10, 20, 30, 255, 1, 2, 3, 255]);
        assert!(bgrx_to_rgba(&px, 3, 1, false).is_err());
    }

    /// Against a real screen, never the live one: a headless sway
    /// (`XDG_RUNTIME_DIR`/`WAYLAND_DISPLAY` of it) or `Xvfb :99` with
    /// `DISPLAY=:99`, then `cargo test -p shiny-screenshot-plugin -- --ignored`.
    #[test]
    #[ignore]
    fn grabs_a_real_display() {
        let (w, h) = screen_size().unwrap();
        let full = grab(None).unwrap();
        assert_eq!((full.width(), full.height()), (w, h));
        let part = grab(Some(Rect::new(-10, 5, 50, 40))).unwrap();
        assert_eq!((part.width(), part.height()), (40, 40));
        assert!(full.pixels().all(|p| p.0[3] == 255));
    }
}
