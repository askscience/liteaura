//! A client for sway's IPC socket: the session's compositor.
//!
//! The seat runs sway as a kiosk compositor (`scripts/liteaura-compositor.sh`).
//! The host settings that live in the compositor (keyboard layout and repeat,
//! touchpad and mouse options) are applied through its IPC socket: the i3
//! protocol, a 14-byte header (`i3-ipc`, payload length, message type, both
//! little-endian u32) and a JSON payload. No `swaymsg` binary is involved.
//!
//! The server is a systemd user service and outlives every session, so the
//! socket is looked up afresh each time: `$SWAYSOCK` when it points at a live
//! socket (the session imports it into the user manager), else the newest
//! `sway-ipc.<uid>.<pid>.sock` in the runtime directory whose sway is alive.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

const MAGIC: &[u8; 6] = b"i3-ipc";
const RUN_COMMAND: u32 = 0;
const SUBSCRIBE: u32 = 2;
const GET_INPUTS: u32 = 100;
/// Event types have the high bit set; `input` is event 21.
pub const EVENT_INPUT: u32 = 0x8000_0000 | 21;

/// This process's uid, from `/proc/self` (no libc needed off Linux, where
/// there is no sway to find anyway).
fn uid() -> u32 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX)
}

/// The runtime directory: `$XDG_RUNTIME_DIR`, else `/run/user/<uid>`.
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", uid())))
}

/// `sway-ipc.<uid>.<pid>.sock` → pid, for this uid only.
fn socket_pid(name: &str, uid: u32) -> Option<u32> {
    let rest = name.strip_prefix("sway-ipc.")?.strip_suffix(".sock")?;
    let (owner, pid) = rest.split_once('.')?;
    (owner.parse::<u32>().ok()? == uid).then_some(())?;
    pid.parse().ok()
}

fn alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// The IPC socket of the running sway, if there is one.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SWAYSOCK").map(PathBuf::from) {
        if p.exists() {
            let live = p
                .file_name()
                .and_then(|n| socket_pid(&n.to_string_lossy(), uid()))
                .map_or(true, alive);
            if live {
                return Some(p);
            }
        }
    }
    let uid = uid();
    std::fs::read_dir(runtime_dir())
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let pid = socket_pid(&e.file_name().to_string_lossy(), uid)?;
            alive(pid).then_some(())?;
            let modified = e.metadata().ok()?.modified().ok()?;
            Some((modified, e.path()))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

/// One connection to sway.
pub struct Ipc {
    stream: UnixStream,
    path: PathBuf,
}

impl Ipc {
    pub fn connect() -> Result<Self, String> {
        let path = socket_path().ok_or("no compositor (sway) is running")?;
        Self::connect_to(&path)
    }

    pub fn connect_to(path: &Path) -> Result<Self, String> {
        let stream = UnixStream::connect(path).map_err(|e| format!("cannot reach sway at {}: {e}", path.display()))?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        Ok(Self { stream, path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn send(&mut self, kind: u32, payload: &str) -> Result<(), String> {
        let mut msg = Vec::with_capacity(14 + payload.len());
        msg.extend_from_slice(MAGIC);
        msg.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        msg.extend_from_slice(&kind.to_le_bytes());
        msg.extend_from_slice(payload.as_bytes());
        self.stream.write_all(&msg).map_err(|e| format!("sway IPC write: {e}"))
    }

    /// The next message: (type, JSON payload).
    pub fn read(&mut self) -> Result<(u32, Value), String> {
        let mut head = [0u8; 14];
        self.stream.read_exact(&mut head).map_err(|e| format!("sway IPC read: {e}"))?;
        if &head[..6] != MAGIC {
            return Err("sway IPC: bad reply header".into());
        }
        let len = u32::from_le_bytes([head[6], head[7], head[8], head[9]]) as usize;
        let kind = u32::from_le_bytes([head[10], head[11], head[12], head[13]]);
        if len > 16 << 20 {
            return Err("sway IPC: reply too large".into());
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body).map_err(|e| format!("sway IPC read: {e}"))?;
        let value = serde_json::from_slice(&body).map_err(|e| format!("sway IPC: bad JSON: {e}"))?;
        Ok((kind, value))
    }

    fn request(&mut self, kind: u32, payload: &str) -> Result<Value, String> {
        self.send(kind, payload)?;
        // Replies come in order; events only after a subscribe on this stream.
        loop {
            let (got, value) = self.read()?;
            if got == kind {
                return Ok(value);
            }
        }
    }

    /// Run sway commands (`;`-separated); an error names the first that failed.
    pub fn command(&mut self, commands: &str) -> Result<(), String> {
        let reply = self.request(RUN_COMMAND, commands)?;
        let failed = reply
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r.get("success").and_then(Value::as_bool) == Some(false));
        match failed {
            Some(r) => Err(format!(
                "sway refused `{commands}`: {}",
                r.get("error").and_then(Value::as_str).unwrap_or("unknown error")
            )),
            None => Ok(()),
        }
    }

    pub fn inputs(&mut self) -> Result<Vec<Value>, String> {
        match self.request(GET_INPUTS, "")? {
            Value::Array(v) => Ok(v),
            _ => Err("sway IPC: unexpected inputs reply".into()),
        }
    }

    /// Subscribe to events (`["input"]`); then [`Ipc::read`] returns them.
    /// Reads block for as long as the compositor runs.
    pub fn subscribe(&mut self, events: &[&str]) -> Result<(), String> {
        let payload = serde_json::to_string(events).unwrap_or_else(|_| "[]".into());
        let reply = self.request(SUBSCRIBE, &payload)?;
        if reply.get("success").and_then(Value::as_bool) != Some(true) {
            return Err("sway refused the subscription".into());
        }
        self.stream.set_read_timeout(None).ok();
        Ok(())
    }
}

/// Run `apply` once on every sway that comes up, for as long as the process
/// runs: the server outlives sessions, and each sign-in starts a new sway that
/// knows nothing of the user's settings. Settings sent as `input type:…`
/// commands stay in that sway's config and reach devices plugged in later, so
/// one pass per compositor is enough. A plain thread: the reads block.
pub fn watch_sessions(name: &'static str, apply: impl Fn(&mut Ipc) + Send + 'static) {
    let spawned = std::thread::Builder::new().name(format!("{name}-settings")).spawn(move || {
        let mut waiting_logged = false;
        loop {
            match Ipc::connect() {
                Ok(mut ipc) => {
                    waiting_logged = false;
                    tracing::info!("{name}: applying settings on sway ({})", ipc.path().display());
                    apply(&mut ipc);
                    // Block on the event stream until this sway goes away.
                    if ipc.subscribe(&["shutdown"]).is_ok() {
                        while ipc.read().is_ok() {}
                    }
                }
                Err(err) => {
                    if !waiting_logged {
                        tracing::info!("{name}: waiting for the compositor ({err})");
                        waiting_logged = true;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("{name}: could not start the settings watcher: {err}");
    }
}

/// Quote one argument for a sway command.
pub fn quote(arg: &str) -> String {
    format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn socket_names_belong_to_their_uid() {
        assert_eq!(socket_pid("sway-ipc.1000.4321.sock", 1000), Some(4321));
        assert_eq!(socket_pid("sway-ipc.1001.4321.sock", 1000), None);
        assert_eq!(socket_pid("wayland-1", 1000), None);
        assert_eq!(socket_pid("sway-ipc.1000.x.sock", 1000), None);
    }

    #[test]
    fn quotes_survive_sway_parsing() {
        assert_eq!(quote("it"), "\"it\"");
        assert_eq!(quote(""), "\"\"");
        assert_eq!(quote("a\"b"), "\"a\\\"b\"");
    }

    /// A fake compositor: answers one command with a failure, then inputs.
    #[test]
    fn speaks_the_i3_protocol() {
        let dir = std::env::temp_dir().join(format!("sway-ipc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let reply = |s: &mut UnixStream, kind: u32, body: &str| {
                let mut m = MAGIC.to_vec();
                m.extend_from_slice(&(body.len() as u32).to_le_bytes());
                m.extend_from_slice(&kind.to_le_bytes());
                m.extend_from_slice(body.as_bytes());
                s.write_all(&m).unwrap();
            };
            for _ in 0..2 {
                let mut head = [0u8; 14];
                s.read_exact(&mut head).unwrap();
                let len = u32::from_le_bytes(head[6..10].try_into().unwrap()) as usize;
                let kind = u32::from_le_bytes(head[10..14].try_into().unwrap());
                let mut body = vec![0u8; len];
                s.read_exact(&mut body).unwrap();
                match kind {
                    RUN_COMMAND => {
                        assert_eq!(body, b"input type:keyboard xkb_layout \"it\"");
                        // An event first: the reply must still be found.
                        reply(&mut s, EVENT_INPUT, r#"{"change":"added"}"#);
                        reply(&mut s, RUN_COMMAND, r#"[{"success":false,"error":"no"}]"#);
                    }
                    GET_INPUTS => reply(&mut s, GET_INPUTS, r#"[{"type":"keyboard"}]"#),
                    _ => panic!("unexpected {kind}"),
                }
            }
        });
        let mut ipc = Ipc::connect_to(&path).unwrap();
        let err = ipc.command(&format!("input type:keyboard xkb_layout {}", quote("it"))).unwrap_err();
        assert!(err.contains("no"), "{err}");
        assert_eq!(ipc.inputs().unwrap()[0]["type"], "keyboard");
        server.join().unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
