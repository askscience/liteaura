//! Screen pixels on a wlroots compositor (the session's sway).
//!
//! A Wayland client cannot read the screen the way an X11 client reads the
//! root window. wlroots compositors offer `wlr-screencopy-unstable-v1`
//! instead: per output, the client asks for a frame, the compositor says
//! which buffer it wants (format, size, stride), the client hands it a
//! shared-memory buffer and the compositor copies the output into it.
//!
//! [`Capture`] keeps one composite picture of the whole layout (every output
//! at its place, packed BGRX, 4 bytes a pixel, like an X11 `ZPixmap`):
//!
//! - [`Capture::snapshot`] copies every output once (screenshots, previews);
//! - [`Capture::poll`] keeps a `copy_with_damage` request in flight on every
//!   output and returns the rectangles that changed since the last call, so a
//!   recording only touches what moved and an idle screen costs nothing.
//!
//! Outputs run at scale 1 in the LiteAura session (the shell zooms its own
//! pages), so output pixels and layout coordinates are the same; rotated
//! outputs are not handled. Pure Rust: no libwayland-client.

use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self as frame, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

pub type Error = String;

/// A rectangle in layout pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Area {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    fn clip(&self, w: u32, h: u32) -> Area {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = (self.x + self.w as i32).min(w as i32);
        let y1 = (self.y + self.h as i32).min(h as i32);
        if x1 <= x0 || y1 <= y0 {
            return Area::default();
        }
        Area::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32)
    }
}

fn uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", uid())))
}

/// `wayland-N` → N (not the `.lock` files next to the sockets).
fn socket_number(name: &str) -> Option<u32> {
    name.strip_prefix("wayland-")?.parse().ok()
}

/// The compositor's socket: `$WAYLAND_DISPLAY` when it exists, else the
/// lowest `wayland-N` in the runtime directory. Plugins run under the server,
/// a systemd user service that does not always inherit the session's
/// environment.
pub fn socket() -> Option<PathBuf> {
    let dir = runtime_dir();
    if let Some(name) = std::env::var_os("WAYLAND_DISPLAY").filter(|n| !n.is_empty()) {
        let p = PathBuf::from(&name);
        let p = if p.is_absolute() { p } else { dir.join(p) };
        if p.exists() {
            return Some(p);
        }
    }
    let n = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| socket_number(&e.file_name().to_string_lossy()))
        .min()?;
    Some(dir.join(format!("wayland-{n}")))
}

/// Is there a Wayland compositor to read? (Cheap: no connection.)
pub fn available() -> bool {
    socket().is_some()
}

struct Output {
    wl: wl_output::WlOutput,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// A shared-memory buffer the compositor copies an output into.
struct Shm {
    ptr: *mut u8,
    len: usize,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    format: wl_shm::Format,
    w: u32,
    h: u32,
    stride: u32,
    _fd: OwnedFd,
}

impl Drop for Shm {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        // SAFETY: `ptr`/`len` come from mmap and are unmapped exactly once.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

// The mapping is only touched by the thread that owns the Capture.
unsafe impl Send for Shm {}

impl Shm {
    fn new(shm: &wl_shm::WlShm, qh: &QueueHandle<State>, format: wl_shm::Format, w: u32, h: u32, stride: u32) -> Result<Shm, Error> {
        let len = stride as usize * h as usize;
        // SAFETY: plain memfd + mmap; the fd is owned and closed on drop.
        let (fd, ptr) = unsafe {
            let raw = libc::memfd_create(c"liteaura-screencopy".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                return Err("memfd_create failed".into());
            }
            let fd = OwnedFd::from_raw_fd(raw);
            if libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) != 0 {
                return Err("ftruncate failed".into());
            }
            let ptr = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0);
            if ptr == libc::MAP_FAILED {
                return Err("mmap failed".into());
            }
            (fd, ptr.cast::<u8>())
        };
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, qh, ());
        Ok(Shm { ptr, len, pool, buffer, format, w, h, stride, _fd: fd })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the compositor finished writing (the frame is ready) and the
        // mapping lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Status {
    Idle,
    Waiting,
    Ready,
    Failed,
}

struct Slot {
    frame: Option<ZwlrScreencopyFrameV1>,
    with_damage: bool,
    offer: Option<(wl_shm::Format, u32, u32, u32)>,
    shm: Option<Shm>,
    y_invert: bool,
    damage: Vec<Area>,
    status: Status,
}

struct State {
    outputs: Vec<Output>,
    slots: Vec<Slot>,
    shm: wl_shm::WlShm,
}

/// The shm formats a frame can arrive in that are 4 bytes a pixel, 8 bits a
/// channel. `true` when red is the low byte (needs swapping to BGRX).
fn layout_of(format: wl_shm::Format) -> Option<bool> {
    match format {
        wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888 => Some(false),
        wl_shm::Format::Abgr8888 | wl_shm::Format::Xbgr8888 => Some(true),
        _ => None,
    }
}

impl State {
    /// The compositor described its buffer: make (or reuse) one and copy.
    fn start_copy(&mut self, i: usize, qh: &QueueHandle<State>) {
        let slot = &mut self.slots[i];
        let (Some(frame), Some((format, w, h, stride))) = (slot.frame.clone(), slot.offer.take()) else {
            return;
        };
        let fits = slot.shm.as_ref().is_some_and(|s| (s.format, s.w, s.h, s.stride) == (format, w, h, stride));
        if !fits {
            slot.shm = None;
            match Shm::new(&self.shm, qh, format, w, h, stride) {
                Ok(s) => slot.shm = Some(s),
                Err(_) => {
                    slot.status = Status::Failed;
                    return;
                }
            }
        }
        let buffer = &slot.shm.as_ref().expect("just made").buffer;
        if slot.with_damage && frame.version() >= 2 {
            frame.copy_with_damage(buffer);
        } else {
            frame.copy(buffer);
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {
        // Outputs plugged in later are not followed: a Capture describes the
        // layout it was opened on.
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(out) = state.outputs.get_mut(*i) else { return };
        match event {
            wl_output::Event::Geometry { x, y, .. } => {
                out.x = x;
                out.y = y;
            }
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. }
                if flags.contains(wl_output::Mode::Current) =>
            {
                out.w = width;
                out.h = height;
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for State {
    fn event(state: &mut Self, proxy: &ZwlrScreencopyFrameV1, event: frame::Event, i: &usize, _: &Connection, qh: &QueueHandle<Self>) {
        let i = *i;
        let Some(slot) = state.slots.get_mut(i) else { return };
        if slot.frame.as_ref() != Some(proxy) {
            return; // a frame destroyed before its events arrived
        }
        match event {
            frame::Event::Buffer { format: WEnum::Value(format), width, height, stride } => {
                // Several offers may come (v3); keep the first we can read.
                if slot.offer.is_none() && layout_of(format).is_some() {
                    slot.offer = Some((format, width, height, stride));
                }
                if proxy.version() < 3 {
                    state.start_copy(i, qh);
                }
            }
            frame::Event::BufferDone => {
                if slot.offer.is_none() {
                    slot.status = Status::Failed;
                } else {
                    state.start_copy(i, qh);
                }
            }
            frame::Event::Flags { flags: WEnum::Value(flags) } => {
                slot.y_invert = flags.contains(frame::Flags::YInvert);
            }
            frame::Event::Damage { x, y, width, height } => {
                slot.damage.push(Area::new(x as i32, y as i32, width, height));
            }
            frame::Event::Ready { .. } => slot.status = Status::Ready,
            frame::Event::Failed => slot.status = Status::Failed,
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(State: ignore wl_shm::WlShm);
wayland_client::delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
wayland_client::delegate_noop!(State: ignore wl_buffer::WlBuffer);
wayland_client::delegate_noop!(State: ignore ZwlrScreencopyManagerV1);

/// Copy `r` (buffer pixels) of a frame into the composite at (`ox`, `oy`).
#[allow(clippy::too_many_arguments)]
fn blit(dst: &mut [u8], dst_w: u32, dst_h: u32, src: &[u8], stride: usize, src_w: u32, src_h: u32, y_invert: bool, swap: bool, ox: i32, oy: i32, r: Area) -> Area {
    // Clip to the buffer, then to the composite.
    let r = r.clip(src_w, src_h);
    let placed = Area::new(r.x + ox, r.y + oy, r.w, r.h).clip(dst_w, dst_h);
    if placed.w == 0 || placed.h == 0 {
        return Area::default();
    }
    let (sx, sy) = (placed.x - ox, placed.y - oy);
    let row_bytes = placed.w as usize * 4;
    for row in 0..placed.h as usize {
        let src_y = sy as usize + row;
        let src_y = if y_invert { src_h as usize - 1 - src_y } else { src_y };
        let s = src_y * stride + sx as usize * 4;
        let d = ((placed.y as usize + row) * dst_w as usize + placed.x as usize) * 4;
        let (from, to) = (&src[s..s + row_bytes], &mut dst[d..d + row_bytes]);
        if swap {
            for (o, p) in to.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
                o[0] = p[2];
                o[1] = p[1];
                o[2] = p[0];
                o[3] = p[3];
            }
        } else {
            to.copy_from_slice(from);
        }
    }
    placed
}

/// A screencopy session on the whole layout.
pub struct Capture {
    _conn: Connection,
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    manager: ZwlrScreencopyManagerV1,
    overlay_cursor: bool,
    origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    pixels: Vec<u8>,
    scratch: Vec<u8>,
}

impl Capture {
    /// Connect to the compositor and learn the layout. `overlay_cursor` puts
    /// the pointer into the frames.
    pub fn open(overlay_cursor: bool) -> Result<Self, Error> {
        let path = socket().ok_or("no Wayland compositor is running")?;
        let stream = UnixStream::connect(&path).map_err(|e| format!("cannot reach {}: {e}", path.display()))?;
        let conn = Connection::from_socket(stream).map_err(|e| format!("cannot reach {}: {e}", path.display()))?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("Wayland registry: {e}"))?;
        let qh = queue.handle();
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|_| "the compositor has no wl_shm")?;
        let manager: ZwlrScreencopyManagerV1 =
            globals.bind(&qh, 1..=3, ()).map_err(|_| "the compositor cannot share the screen (no wlr-screencopy)")?;
        let mut state = State { outputs: Vec::new(), slots: Vec::new(), shm };
        for g in globals.contents().clone_list() {
            if g.interface == wl_output::WlOutput::interface().name {
                let i = state.outputs.len();
                let wl = globals.registry().bind::<wl_output::WlOutput, _, _>(g.name, g.version.min(4), &qh, i);
                state.outputs.push(Output { wl, x: 0, y: 0, w: 0, h: 0 });
                state.slots.push(Slot {
                    frame: None,
                    with_damage: false,
                    offer: None,
                    shm: None,
                    y_invert: false,
                    damage: Vec::new(),
                    status: Status::Idle,
                });
            }
        }
        queue.roundtrip(&mut state).map_err(|e| format!("Wayland: {e}"))?;
        let live: Vec<&Output> = state.outputs.iter().filter(|o| o.w > 0 && o.h > 0).collect();
        if live.is_empty() {
            return Err("the compositor has no screen".into());
        }
        let x0 = live.iter().map(|o| o.x).min().unwrap_or(0);
        let y0 = live.iter().map(|o| o.y).min().unwrap_or(0);
        let x1 = live.iter().map(|o| o.x + o.w).max().unwrap_or(0);
        let y1 = live.iter().map(|o| o.y + o.h).max().unwrap_or(0);
        let (width, height) = ((x1 - x0) as u32, (y1 - y0) as u32);
        Ok(Self {
            _conn: conn,
            queue,
            qh,
            state,
            manager,
            overlay_cursor,
            origin: (x0, y0),
            width,
            height,
            pixels: vec![0; width as usize * height as usize * 4],
            scratch: Vec::new(),
        })
    }

    /// The whole layout, packed BGRX, `width * 4` bytes a row.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// `r` (inside the layout) as packed BGRX, `r.w * 4` bytes a row.
    pub fn region(&mut self, r: Area) -> &[u8] {
        let r = r.clip(self.width, self.height);
        let row = r.w as usize * 4;
        self.scratch.clear();
        self.scratch.reserve(row * r.h as usize);
        for y in r.y as usize..(r.y as usize + r.h as usize) {
            let s = (y * self.width as usize + r.x as usize) * 4;
            self.scratch.extend_from_slice(&self.pixels[s..s + row]);
        }
        &self.scratch
    }

    fn request(&mut self, i: usize, with_damage: bool) {
        let out = &self.state.outputs[i];
        if out.w <= 0 || out.h <= 0 {
            return;
        }
        let frame = self.manager.capture_output(i32::from(self.overlay_cursor), &out.wl, &self.qh, i);
        let slot = &mut self.state.slots[i];
        if let Some(old) = slot.frame.replace(frame) {
            old.destroy();
        }
        slot.with_damage = with_damage;
        slot.offer = None;
        slot.damage.clear();
        slot.y_invert = false;
        slot.status = Status::Waiting;
    }

    /// Read what has arrived, waiting up to `timeout` for something.
    fn pump(&mut self, timeout: Duration) -> Result<(), Error> {
        let err = |e: &dyn std::fmt::Display| format!("Wayland: {e}");
        self.queue.dispatch_pending(&mut self.state).map_err(|e| err(&e))?;
        self.queue.flush().map_err(|e| err(&e))?;
        if let Some(guard) = self.queue.prepare_read() {
            let mut pfd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut pfd, 1, ms) } > 0 {
                match guard.read() {
                    Ok(_) => {}
                    Err(wayland_client::backend::WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => return Err(err(&e)),
                }
            }
        }
        self.queue.dispatch_pending(&mut self.state).map_err(|e| err(&e))?;
        Ok(())
    }

    /// Copy a ready frame into the composite; the changed area in layout
    /// coordinates (everything when the compositor sent no damage).
    fn take(&mut self, i: usize) -> Vec<Area> {
        let slot = &mut self.state.slots[i];
        if let Some(f) = slot.frame.take() {
            f.destroy();
        }
        slot.status = Status::Idle;
        let Some(shm) = slot.shm.as_ref() else { return Vec::new() };
        let out = &self.state.outputs[i];
        let (ox, oy) = (out.x - self.origin.0, out.y - self.origin.1);
        let rects = if slot.with_damage && !slot.damage.is_empty() {
            std::mem::take(&mut slot.damage)
        } else {
            vec![Area::new(0, 0, shm.w, shm.h)]
        };
        let swap = layout_of(shm.format).unwrap_or(false);
        let mut changed = Vec::with_capacity(rects.len());
        for r in rects {
            // Damage is in buffer coordinates: flip it with the rows.
            let r = if slot.y_invert { Area::new(r.x, shm.h as i32 - r.y - r.h as i32, r.w, r.h) } else { r };
            let placed = blit(&mut self.pixels, self.width, self.height, shm.bytes(), shm.stride as usize, shm.w, shm.h, slot.y_invert, swap, ox, oy, r);
            if placed.w > 0 && placed.h > 0 {
                changed.push(placed);
            }
        }
        changed
    }

    /// Copy every output once, waiting up to 3 s.
    pub fn snapshot(&mut self) -> Result<(), Error> {
        let n = self.state.outputs.len();
        for i in 0..n {
            self.request(i, false);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.state.slots.iter().any(|s| s.status == Status::Waiting) {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the compositor did not send the screen in time".into());
            }
            self.pump(left)?;
        }
        let mut failed = false;
        for i in 0..n {
            match self.state.slots[i].status {
                Status::Ready => {
                    self.take(i);
                }
                Status::Failed => {
                    failed = true;
                    self.state.slots[i].status = Status::Idle;
                }
                _ => {}
            }
        }
        if failed {
            return Err("the compositor could not copy the screen".into());
        }
        Ok(())
    }

    /// What changed since the last call, waiting at most `timeout` for a
    /// change. Keeps one damage-tracked request in flight per output: the
    /// compositor answers only when that output changed.
    pub fn poll(&mut self, timeout: Duration) -> Result<Vec<Area>, Error> {
        for i in 0..self.state.slots.len() {
            if self.state.slots[i].status == Status::Idle {
                self.request(i, true);
            }
        }
        self.pump(timeout)?;
        let mut changed = Vec::new();
        for i in 0..self.state.slots.len() {
            match self.state.slots[i].status {
                Status::Ready => {
                    changed.extend(self.take(i));
                    self.request(i, true);
                }
                Status::Failed => self.state.slots[i].status = Status::Idle,
                _ => {}
            }
        }
        self.queue.flush().map_err(|e| format!("Wayland: {e}"))?;
        Ok(changed)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        for slot in &mut self.state.slots {
            if let Some(f) = slot.frame.take() {
                f.destroy();
            }
            slot.shm = None;
        }
        self.manager.destroy();
        let _ = self.queue.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_wayland_sockets_count() {
        assert_eq!(socket_number("wayland-1"), Some(1));
        assert_eq!(socket_number("wayland-1.lock"), None);
        assert_eq!(socket_number("sway-ipc.1000.5.sock"), None);
    }

    #[test]
    fn areas_clip_to_the_screen() {
        assert_eq!(Area::new(-5, 2, 10, 10).clip(8, 8), Area::new(0, 2, 5, 6));
        assert_eq!(Area::new(9, 0, 4, 4).clip(8, 8), Area::default());
    }

    #[test]
    fn blit_places_flips_and_swaps() {
        // A 2x2 RGBX source: red, green / blue, white.
        let src = [255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 255, 255, 0];
        let mut dst = vec![0u8; 3 * 2 * 4];
        let placed = blit(&mut dst, 3, 2, &src, 8, 2, 2, true, true, 1, 0, Area::new(0, 0, 2, 2));
        assert_eq!(placed, Area::new(1, 0, 2, 2));
        // Row 0 of the composite is the source's last row (y-inverted), as BGRX.
        assert_eq!(&dst[4..12], &[255, 0, 0, 0, 255, 255, 255, 0]);
        assert_eq!(&dst[16..24], &[0, 0, 255, 0, 0, 255, 0, 0]);
        assert_eq!(&dst[0..4], &[0, 0, 0, 0]);
    }

    /// Against a running sway: `cargo test -p shiny-wlcapture -- --ignored`
    /// with `XDG_RUNTIME_DIR` / `WAYLAND_DISPLAY` of a headless sway.
    #[test]
    #[ignore]
    fn copies_a_real_compositor() {
        let mut c = Capture::open(false).unwrap();
        c.snapshot().unwrap();
        assert!(c.width > 0 && c.height > 0);
        assert!(c.pixels().iter().any(|b| *b != 0), "an all-black screen");
        let mid = ((c.height as usize / 2) * c.width as usize + c.width as usize / 2) * 4;
        println!("{}x{}, middle pixel BGRX {:?}", c.width, c.height, &c.pixels()[mid..mid + 4]);
        // Nothing moves on an idle screen: no damage.
        let changed = c.poll(Duration::from_millis(200)).unwrap();
        println!("changed while idle: {changed:?}");
        // `WLCAPTURE_POKE` runs a command that changes the screen, then the
        // damage must cover something.
        if let Some(cmd) = std::env::var_os("WLCAPTURE_POKE") {
            std::process::Command::new("sh").arg("-c").arg(cmd).status().unwrap();
            let mut seen = Vec::new();
            for _ in 0..20 {
                seen.extend(c.poll(Duration::from_millis(100)).unwrap());
                if !seen.is_empty() {
                    break;
                }
            }
            println!("changed after the poke: {seen:?}, middle now {:?}", &c.pixels()[mid..mid + 4]);
            assert!(!seen.is_empty());
        }
    }
}
