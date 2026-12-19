//! The screen to record: the Wayland session's compositor (sway, through
//! `wlr-screencopy`) or, on hosts from before it, the X11 display.
//!
//! Both give the same thing to the recorder: the layout's bounds, the
//! rectangles that changed since the last look, and packed BGRX pixels of a
//! rectangle. On Wayland the compositor draws the pointer into the frames
//! (when the recording wants it), so [`Screen::cursor`] has nothing to add.

use std::time::Duration;

use shiny_wlcapture::{Area, Capture};

pub use crate::x11::{merge, Changes, CursorState};
use crate::{x11, Rect, Result};

pub enum Screen {
    Wayland(Capture),
    X11(x11::Screen),
}

impl Screen {
    /// Open the session's screen. `max` sizes X11's shared segment (the
    /// whole screen when `None`); `track_damage` asks for change tracking;
    /// `cursor` puts the pointer into Wayland frames.
    pub fn open(max: Option<Rect>, track_damage: bool, cursor: bool) -> Result<Self> {
        if shiny_wlcapture::available() {
            let mut cap = Capture::open(cursor)?;
            // The first picture, whole: damage only reports what changes later.
            cap.snapshot()?;
            return Ok(Screen::Wayland(cap));
        }
        Ok(Screen::X11(x11::Screen::open(max, track_damage)?))
    }

    pub fn bounds(&self) -> Rect {
        match self {
            Screen::Wayland(c) => Rect::new(0, 0, c.width, c.height),
            Screen::X11(s) => s.bounds(),
        }
    }

    /// Changed areas since the previous call (never blocks).
    pub fn changes(&mut self) -> Result<Changes> {
        match self {
            Screen::Wayland(c) => {
                let rects: Vec<Rect> = c
                    .poll(Duration::ZERO)?
                    .into_iter()
                    .map(|a| Rect::new(a.x, a.y, a.w, a.h))
                    .filter(|r| !r.is_empty())
                    .collect();
                Ok(if rects.is_empty() { Changes::None } else { Changes::Rects(merge(rects)) })
            }
            Screen::X11(s) => s.changes(),
        }
    }

    /// `r` (inside the screen) as packed BGRX, `r.w * 4` bytes a row.
    pub fn grab(&mut self, r: Rect) -> Result<&[u8]> {
        match self {
            Screen::Wayland(c) => Ok(c.region(Area::new(r.x, r.y, r.w, r.h))),
            Screen::X11(s) => s.grab(r),
        }
    }

    /// The pointer to draw over the frame: `None` when the frames already
    /// have it (Wayland).
    pub fn cursor(&mut self, known_serial: u32) -> Result<Option<CursorState>> {
        match self {
            Screen::Wayland(_) => Ok(None),
            Screen::X11(s) => s.cursor(known_serial).map(Some),
        }
    }
}
