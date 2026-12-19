//! `shiny-auth` — the privileged Linux-PAM verification helper for Shiny.
//!
//! Runs as **root** (systemd socket-activated) and does exactly two things:
//! answer "is this the right password for this Linux user?" over a local Unix
//! socket, and — when the greeter asks — start that user's kiosk session. It
//! opens no session itself, touches no files, and never logs or returns the
//! password. The Shiny web server — which must never run as root — talks to it
//! through `src/services/auth_helper.rs`.
//!
//! Hardening:
//!   * the socket is mode 0660 root:shiny and `SO_PEERCRED` restricts callers
//!     to the uids in `SHINY_AUTH_ALLOW_UID` (comma-separated; root always);
//!   * a caller may only check **its own** account's password; only root and
//!     the login screen's account (`SHINY_AUTH_GREETER_USER`, default
//!     `shiny-greeter`) may check any account and start sessions — every
//!     account that signs in is in the `shiny` group, so the socket's
//!     permissions alone would let one user test or lock out another;
//!   * per-user and global rate limits bound password guessing (the login
//!     screen has its own global budget, so other callers cannot exhaust it);
//!   * a request is read up to `max_line` bytes within one overall deadline,
//!     and at most `MAX_CONNECTIONS` are served at once: slow or oversized
//!     clients cannot grow memory or threads;
//!   * names written to the log are stripped of control characters;
//!   * only `verify`, `login-session` and `ping` are implemented;
//!   * `login-session` starts `shiny-kiosk@<user>.service` for the account PAM
//!     just verified — never for an account named in the request it did not
//!     verify — and only for real login accounts (uid 1000..65533, login
//!     shell). `SHINY_AUTH_DRY_RUN=1` reports the unit instead of starting it.
//!   * a child's account (family rules in `/etc/liteaura/family`) is refused
//!     at bedtime (`bedtime`) and once the day's time is used (`time_up`);
//!     this only reads the rules and counters `shiny-users-helper` keeps.
//!   * `login-session` may name another desktop (`session`, an id such as
//!     `wayland/gnome`, never a command). It must be one of the system's
//!     session files (`crates/liteaura-sessions`); the choice goes to
//!     `/run/shiny/sessions/<user>.env` and `shiny-desktop@<user>.service`
//!     starts it. A child always gets LiteAura, whose filters the other
//!     desktops do not have.
//!
//! Build/install with `scripts/install-linux-auth.sh`. Run by hand for a test:
//!   SHINY_AUTH_SOCK=/tmp/auth.sock SHINY_AUTH_ALLOW_UID=$(id -u) \
//!     target/debug/shiny-auth

// The family rules, shared with shiny-users-helper (which writes them).
#[allow(dead_code)]
#[path = "../../shiny-users-helper/src/family.rs"]
mod family;
// Trophies: a refused sign-in at bedtime and the days people sign in.
#[allow(dead_code)]
#[path = "../../shiny-users-helper/src/trophies.rs"]
mod trophies;
mod pam;
mod protocol;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pam::PamError;
use protocol::{Request, Response};

fn log(message: impl AsRef<str>) {
    eprintln!("[shiny-auth] {}", message.as_ref());
}

/// A caller-supplied name made safe for the log: control characters (a newline
/// would forge a whole log line) become `?`, and it is cut to 64 characters.
fn shown(name: &str) -> String {
    name.chars()
        .take(64)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// Connections served at the same time; more are refused right away.
const MAX_CONNECTIONS: usize = 32;

/// Bounds how often one username (and the socket as a whole) may be tried.
struct Limiter {    per_user: Mutex<HashMap<String, Vec<Instant>>>,
    global: Mutex<Vec<Instant>>,
    /// The login screen's own global budget, so other callers cannot use it up.
    global_priv: Mutex<Vec<Instant>>,
    window: Duration,
    per_user_max: usize,
    global_max: usize,
}

impl Limiter {
    fn new(window: Duration, per_user_max: usize, global_max: usize) -> Self {
        Self {
            per_user: Mutex::new(HashMap::new()),
            global: Mutex::new(Vec::new()),
            global_priv: Mutex::new(Vec::new()),
            window,
            per_user_max,
            global_max,
        }
    }

    fn allow(&self, user: &str, privileged: bool) -> bool {
        let now = Instant::now();
        {
            let mut map = self.per_user.lock().unwrap_or_else(|e| e.into_inner());
            // Keep the map from growing without bound if a caller sends
            // arbitrary usernames: drop stale keys when it gets large.
            if map.len() > 4096 {
                map.retain(|_, times| {
                    times.retain(|t| now.duration_since(*t) < self.window);
                    !times.is_empty()
                });
            }
            let times = map.entry(user.to_string()).or_default();
            times.retain(|t| now.duration_since(*t) < self.window);
            if times.len() >= self.per_user_max {
                return false;
            }
            times.push(now);
        }
        let bucket = if privileged { &self.global_priv } else { &self.global };
        let mut global = bucket.lock().unwrap_or_else(|e| e.into_inner());
        global.retain(|t| now.duration_since(*t) < self.window);
        if global.len() >= self.global_max {
            return false;
        }
        global.push(now);
        true
    }
}

struct Config {
    sock: String,
    service: String,
    /// Uids allowed to call the socket (`SHINY_AUTH_ALLOW_UID`, comma list).
    /// Empty means "socket permissions only". Root is always allowed.
    allow_uids: Vec<u32>,
    /// systemd unit started by `login-session`, `%s` = the verified account.
    kiosk_unit: String,
    /// The unit that starts another desktop picked on the login screen.
    desktop_unit: String,
    /// Where the picked desktop is written for that unit (`<user>.env`).
    session_env_dir: String,
    systemctl: String,
    /// Marker written before a session unit starts. The greeter's stop script
    /// checks it: a stop with the marker present is a handover (leave the seat
    /// alone), a stop without it is a failure (restore the console).
    handover_file: String,
    /// Report the unit instead of starting it — installer/test use.
    dry_run: bool,
    /// The login screen's account: with root, the only caller that may check
    /// any account's password and start sessions.
    greeter_user: String,
    timeout: Duration,
    max_line: usize,
    limiter: Limiter,
}

impl Config {
    fn from_env() -> Self {
        Self {
            sock: std::env::var("SHINY_AUTH_SOCK")
                .unwrap_or_else(|_| "/run/shiny/auth.sock".into()),
            service: std::env::var("SHINY_AUTH_PAM_SERVICE")
                .unwrap_or_else(|_| "shiny".into()),
            allow_uids: std::env::var("SHINY_AUTH_ALLOW_UID")
                .map(|v| parse_allow_uids(&v))
                .unwrap_or_default(),
            kiosk_unit: std::env::var("SHINY_AUTH_KIOSK_UNIT")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "shiny-kiosk@%s.service".into()),
            desktop_unit: std::env::var("SHINY_AUTH_DESKTOP_UNIT")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "shiny-desktop@%s.service".into()),
            session_env_dir: std::env::var("SHINY_AUTH_SESSION_ENV_DIR")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "/run/shiny/sessions".into()),
            systemctl: std::env::var("SHINY_AUTH_SYSTEMCTL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "/usr/bin/systemctl".into()),
            handover_file: std::env::var("SHINY_AUTH_HANDOVER_FILE")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "/run/shiny/handover".into()),
            dry_run: std::env::var("SHINY_AUTH_DRY_RUN")
                .map(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            greeter_user: std::env::var("SHINY_AUTH_GREETER_USER")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| "shiny-greeter".into()),
            timeout: Duration::from_secs(
                std::env::var("SHINY_AUTH_TIMEOUT_SECS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(10),
            ),
            max_line: 8 * 1024,
            limiter: Limiter::new(
                Duration::from_secs(
                    std::env::var("SHINY_AUTH_WINDOW_SECS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(60),
                ),
                std::env::var("SHINY_AUTH_MAX_ATTEMPTS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(10),
                std::env::var("SHINY_AUTH_GLOBAL_MAX_ATTEMPTS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(120),
            ),
        }
    }
}

/// Parse `SHINY_AUTH_ALLOW_UID`: one uid or a comma-separated list.
fn parse_allow_uids(value: &str) -> Vec<u32> {
    value
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect()
}

fn uid_allowed(allow: &[u32], uid: u32) -> bool {
    uid == 0 || allow.contains(&uid)
}

/// Use the systemd-passed listening socket when socket-activated, otherwise
/// bind `SHINY_AUTH_SOCK` ourselves (manual runs / testing).
fn build_listener(cfg: &Config) -> io::Result<UnixListener> {
    if let Some(listener) = systemd_listener() {
        return Ok(listener);
    }
    let _ = std::fs::remove_file(&cfg.sock);
    if let Some(parent) = Path::new(&cfg.sock).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let listener = UnixListener::bind(&cfg.sock)?;
    let _ = std::fs::set_permissions(&cfg.sock, std::fs::Permissions::from_mode(0o660));
    Ok(listener)
}

/// The socket systemd passes as fd 3 when `Accept=no` and the unit is
/// socket-activated (`LISTEN_FDS=1`).
fn systemd_listener() -> Option<UnixListener> {
    let pid: i32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    if pid != std::process::id() as i32 {
        return None;
    }
    let fds: i32 = std::env::var("LISTEN_FDS").ok()?.parse().ok()?;
    if fds < 1 {
        return None;
    }
    Some(unsafe { UnixListener::from_raw_fd(3) })
}

/// The uid of the process on the other end of `stream` (`SO_PEERCRED`).
fn peer_uid(stream: &UnixStream) -> Option<u32> {
    let fd = stream.as_raw_fd();
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    if rc == 0 {
        Some(cred.uid)
    } else {
        None
    }
}

/// Who is calling: its uid, its account name and whether it may act for any
/// account (root or the login screen).
struct Caller {
    uid: u32,
    name: Option<String>,
    privileged: bool,
}

fn caller(uid: u32, cfg: &Config) -> Caller {
    let name = account_name(uid);
    let privileged = uid == 0 || account_uid(&cfg.greeter_user) == Some(uid);
    Caller { uid, name, privileged }
}

/// May `caller` act for `user`? Root and the login screen may act for anyone;
/// everyone else only for their own account.
fn may_act_for(caller: &Caller, user: &str) -> bool {
    caller.privileged || caller.name.as_deref() == Some(user)
}

/// Read one request line: at most `max` bytes, all within `deadline`. Returns
/// `Ok(None)` when the line is longer than `max` (nothing more is read).
fn read_request(stream: &UnixStream, max: usize, deadline: Instant) -> io::Result<Option<String>> {
    let mut buf = Vec::with_capacity(256);
    let mut chunk = [0u8; 512];
    let mut s = stream;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "request deadline"));
        }
        s.set_read_timeout(Some(left))?;
        let n = s.read(&mut chunk)?;
        if n == 0 {
            break; // client closed: whatever arrived is the request
        }
        if let Some(i) = chunk[..n].iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&chunk[..i]);
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > max {
            return Ok(None);
        }
    }
    if buf.len() > max {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn write_response(stream: &UnixStream, resp: &Response) -> io::Result<()> {
    let mut s = stream;
    s.write_all(resp.to_line().as_bytes())?;
    s.flush()
}

fn handle(stream: UnixStream, cfg: &Config) -> io::Result<()> {
    let uid = match peer_uid(&stream) {
        Some(uid) => {
            if !cfg.allow_uids.is_empty() && !uid_allowed(&cfg.allow_uids, uid) {
                let _ = write_response(
                    &stream,
                    &Response::error("forbidden", "caller is not permitted"),
                );
                log(format!("rejected connection from uid {uid}"));
                return Ok(());
            }
            uid
        }
        None => {
            let _ = write_response(
                &stream,
                &Response::error("forbidden", "cannot read peer credentials"),
            );
            return Ok(());
        }
    };
    let who = caller(uid, cfg);

    stream.set_write_timeout(Some(cfg.timeout)).ok();
    // One deadline for the whole request: a client dripping a byte at a time
    // cannot keep the connection (and its thread) for longer than this.
    let line = match read_request(&stream, cfg.max_line, Instant::now() + cfg.timeout)? {
        Some(line) => line,
        None => return write_response(&stream, &Response::error("too_large", "request too large")),
    };
    if line.trim().is_empty() {
        return Ok(());
    }

    let req: Request = match serde_json::from_str(line.trim()) {
        Ok(req) => req,
        Err(_) => return write_response(&stream, &Response::error("bad_request", "invalid JSON")),
    };

    let response = match req.op.as_deref().unwrap_or("verify") {
        "ping" => {
            if pam::available() {
                Response::ok()
            } else {
                Response::unavailable(pam::unavailable_reason().unwrap_or_default())
            }
        }
        "verify" => verify(&req, cfg, &who),
        "login-session" => login_session(&req, cfg, &who),
        other => Response::error("unknown_op", format!("unknown op `{other}`")),
    };
    write_response(&stream, &response)
}

fn verify(req: &Request, cfg: &Config, who: &Caller) -> Response {
    let user = req.user.as_deref().unwrap_or("").trim().to_string();
    let password = req.password.as_deref().unwrap_or("");

    if user.is_empty() || user.len() > 64 {
        return Response::error("invalid_user", "missing or invalid user name");
    }
    if password.len() > 1024 {
        return Response::error("invalid_password", "password too long");
    }
    if !may_act_for(who, &user) {
        log(format!("refused: uid {} asked to check another account ({})", who.uid, shown(&user)));
        return Response::error("forbidden", "only your own account can be checked");
    }
    if !cfg.limiter.allow(&user, who.privileged) {
        log(format!("rate limited: {}", shown(&user)));
        return Response::error("rate_limited", "too many attempts — wait and retry");
    }

    match pam::verify(&cfg.service, &user, password) {
        Ok(()) => {
            log(format!("verified: {}", shown(&user)));
            Response::ok()
        }
        Err(PamError::Denied(code, message)) => {
            log(format!("denied: {} (pam {code}: {message})", shown(&user)));
            Response::denied(message)
        }
        Err(PamError::Unavailable(message)) => {
            log(format!("unavailable: {message}"));
            Response::unavailable(message)
        }
    }
}

/// `login-session` — verify the password, then start that account's kiosk
/// session. This is the one place a session is *created*, and it is always the
/// account PAM just verified: the caller cannot name a unit, only a user.
/// Family trophies only: a child's refused sign-in at bedtime ("Wise owl").
fn note_bedtime_try(root: &Path, user: &str) {
    let path = trophies::tries_path(root, user);
    let mut tries = trophies::read_tries(root, user);
    trophies::note_bedtime_try(&mut tries, family::now());
    write_private(&path, &serde_json::to_vec(&tries).unwrap_or_default());
}

/// Family trophies only ("Team"): the days each person signed in, kept
/// while some account is a child's.
fn note_login(root: &Path, user: &str) {
    let has_child = std::fs::read_dir(root.join(family::RULES_DIR))
        .map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "json")))
        .unwrap_or(false);
    if !has_child {
        return;
    }
    let mut logins = trophies::read_logins(root);
    trophies::note_login(&mut logins, user, &family::local(family::now()));
    write_private(&trophies::logins_path(root), &serde_json::to_vec(&logins).unwrap_or_default());
}

/// Write a root-only file next to the family counters (best effort).
fn write_private(path: &Path, body: &[u8]) {
    use std::os::unix::fs::OpenOptionsExt;
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    let tmp = path.with_extension("json.tmp");
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(body));
    if written.is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn login_session(req: &Request, cfg: &Config, who: &Caller) -> Response {
    let user = req.user.as_deref().unwrap_or("").trim().to_string();
    let password = req.password.as_deref().unwrap_or("");

    // Only the login screen (and root) put a session on the seat.
    if !who.privileged {
        log(format!("refused: uid {} is not the login screen and cannot start sessions", who.uid));
        return Response::error("forbidden", "only the login screen can start a session");
    }
    if user.is_empty() || user.len() > 64 {
        return Response::error("invalid_user", "missing or invalid user name");
    }
    if password.len() > 1024 {
        return Response::error("invalid_password", "password too long");
    }
    if !cfg.limiter.allow(&user, who.privileged) {
        log(format!("rate limited: {}", shown(&user)));
        return Response::error("rate_limited", "too many attempts — wait and retry");
    }

    match pam::verify(&cfg.service, &user, password) {
        Ok(()) => {}
        Err(PamError::Denied(code, message)) => {
            log(format!("denied: {} (pam {code}: {message})", shown(&user)));
            return Response::denied(message);
        }
        Err(PamError::Unavailable(message)) => {
            log(format!("unavailable: {message}"));
            return Response::unavailable(message);
        }
    }

    // Root and service accounts have passwords too; none of them gets a seat.
    if !human_account(&user) {
        log(format!("refused session for non-human account: {}", shown(&user)));
        return Response::denied("not a login account");
    }
    if kiosk_unit_for(&cfg.kiosk_unit, &user).is_none() {
        log(format!("refused session for unusable user name: {}", shown(&user)));
        return Response::denied("not a valid account name");
    }
    if let Some((code, why)) = family::login_block(std::path::Path::new("/"), &user, family::now()) {
        log(format!("refused session for {}: {why}", shown(&user)));
        if code == "bedtime" && !cfg.dry_run {
            note_bedtime_try(Path::new("/"), &user);
        }
        return Response::error(code, why);
    }

    // LiteAura, or the other desktop the login screen picked.
    let child = family::read_rules(Path::new("/"), &user).is_some();
    let desktop = match session_choice(req.session.as_deref(), child, |id| {
        liteaura_sessions::find(&liteaura_sessions::system_dirs(), liteaura_sessions::x_available(), id)
    }) {
        Ok(desktop) => desktop,
        Err(id) => {
            log(format!("refused session {} for {}: not installed", shown(&id), shown(&user)));
            return Response::error("invalid_session", "that desktop is not installed");
        }
    };
    if child && req.session.as_deref().is_some_and(|s| !s.trim().is_empty() && s.trim() != liteaura_sessions::LITEAURA) {
        log(format!("{} is a child's account: starting LiteAura instead of another desktop", shown(&user)));
    }
    let template = if desktop.is_some() { &cfg.desktop_unit } else { &cfg.kiosk_unit };
    let Some(unit) = kiosk_unit_for(template, &user) else {
        return Response::denied("not a valid account name");
    };

    if cfg.dry_run {
        log(format!("dry run: would start {unit}"));
        return Response::ok_with(format!("would start {unit}"));
    }

    if let Some(desktop) = &desktop {
        let path = Path::new(&cfg.session_env_dir).join(format!("{user}.env"));
        if let Err(e) = write_session_env(&path, desktop) {
            log(format!("could not write {}: {e}", path.display()));
            return Response::error("session_start", "could not start the session");
        }
    }

    // Tell the greeter's stop script that the seat is being handed over (it
    // skips its console fallback). The kiosk unit removes the marker when its
    // session ends, so a stale marker cannot outlive a session.
    let _ = std::fs::write(&cfg.handover_file, b"kiosk\n");

    log(format!("starting session: {unit}"));
    match Command::new(&cfg.systemctl)
        .arg("--no-block")
        .arg("start")
        .arg(&unit)
        .status()
    {
        Ok(status) if status.success() => {
            note_login(Path::new("/"), &user);
            Response::ok_with(format!("starting {unit}"))
        }
        Ok(status) => {
            log(format!("failed to start {unit}: systemctl {status}"));
            let _ = std::fs::remove_file(&cfg.handover_file);
            Response::error("session_start", format!("could not start {unit}"))
        }
        Err(e) => {
            log(format!("failed to run {}: {e}", cfg.systemctl));
            let _ = std::fs::remove_file(&cfg.handover_file);
            Response::error("session_start", "could not start the session")
        }
    }
}

/// The desktop a login asked for: `Ok(None)` for LiteAura (no choice, the
/// `liteaura` id, or a child's account), `Ok(Some)` for an installed desktop,
/// `Err(id)` for anything else.
fn session_choice(
    choice: Option<&str>,
    child: bool,
    find: impl Fn(&str) -> Option<liteaura_sessions::Session>,
) -> Result<Option<liteaura_sessions::Session>, String> {
    let id = choice.map(str::trim).unwrap_or("");
    if id.is_empty() || id == liteaura_sessions::LITEAURA || child {
        return Ok(None);
    }
    find(id).map(Some).ok_or_else(|| id.to_string())
}

/// The environment file of `shiny-desktop@<user>.service`: root-owned and
/// world-readable (it names a desktop, nothing secret). Values are plain
/// names, checked by `liteaura-sessions`.
fn write_session_env(path: &Path, desktop: &liteaura_sessions::Session) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no directory"))?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
    let body: String = desktop.environment().iter().map(|(k, v)| format!("{k}={v}\n")).collect();
    let tmp = path.with_extension("env.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
    f.write_all(body.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Build the kiosk unit name for a validated account. The username becomes the
/// systemd instance, so nothing but characters systemd accepts may get through
/// (the account already exists in NSS by this point; this is defence in depth).
fn kiosk_unit_for(template: &str, user: &str) -> Option<String> {
    let acceptable = !user.is_empty()
        && user.len() <= 64
        && user
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    acceptable.then(|| template.replace("%s", user))
}

/// The uid/shell predicate for "a real login account", mirroring
/// `UnixUser::is_human` in the server (`src/services/unix_user.rs`).
fn is_human_account(uid: u32, shell: &str) -> bool {
    uid >= 1000
        && uid < 65534
        && !shell.is_empty()
        && !shell.ends_with("nologin")
        && !shell.ends_with("/false")
        && !shell.ends_with("/sync")
}

/// Look the account up in NSS and apply [`is_human_account`]. `getpwnam_r`
/// into a stack buffer, like the server's resolver: fails closed.
fn human_account(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else {
        return false;
    };
    let mut buf = [0 as libc::c_char; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwnam_r(
            name.as_ptr(),
            &mut passwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return false;
    }
    let shell = unsafe { std::ffi::CStr::from_ptr(passwd.pw_shell) }
        .to_string_lossy()
        .into_owned();
    is_human_account(passwd.pw_uid, &shell)
}

/// The account name of `uid` (`getpwuid_r`), or `None`.
fn account_name(uid: u32) -> Option<String> {
    let mut buf = [0 as libc::c_char; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut passwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(passwd.pw_name) }.to_string_lossy().into_owned())
}

/// The uid of account `name` (`getpwnam_r`), or `None`.
fn account_uid(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buf = [0 as libc::c_char; 16 * 1024];
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwnam_r(name.as_ptr(), &mut passwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() {
        return None;
    }
    Some(passwd.pw_uid)
}

/// Releases a connection slot when the connection's thread ends.
struct Slot(Arc<AtomicUsize>);
impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn main() {
    let cfg = Arc::new(Config::from_env());
    let active = Arc::new(AtomicUsize::new(0));

    if pam::available() {
        log("libpam loaded — verification enabled");
    } else {
        log(format!(
            "WARNING: PAM unavailable: {}",
            pam::unavailable_reason().unwrap_or_default()
        ));
    }
    if cfg.allow_uids.is_empty() {
        log("WARNING: SHINY_AUTH_ALLOW_UID is unset — relying on socket permissions only");
    }
    if cfg.dry_run {
        log(format!(
            "dry run: login-session would start `{}`",
            cfg.kiosk_unit
        ));
    }

    let listener = match build_listener(&cfg) {
        Ok(listener) => listener,
        Err(e) => {
            log(format!("fatal: cannot listen: {e}"));
            std::process::exit(1);
        }
    };
    log(format!("listening on {}", cfg.sock));

    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                // Bounded concurrency: refuse at once instead of piling up threads.
                if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    active.fetch_sub(1, Ordering::SeqCst);
                    stream.set_write_timeout(Some(Duration::from_secs(1))).ok();
                    let _ = write_response(&stream, &Response::error("busy", "too many connections — retry"));
                    continue;
                }
                let slot = Slot(active.clone());
                let cfg = cfg.clone();
                let spawned = std::thread::Builder::new().spawn(move || {
                    let _slot = slot;
                    if let Err(e) = handle(stream, &cfg) {
                        log(format!("connection error: {e}"));
                    }
                });
                if let Err(e) = spawned {
                    log(format!("cannot start a connection thread: {e}"));
                }
            }
            Err(e) => {
                log(format!("accept failed: {e}"));
                // e.g. out of file descriptors: do not spin on the error
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gnome() -> liteaura_sessions::Session {
        liteaura_sessions::parse(
            "[Desktop Entry]\nName=GNOME\nExec=gnome-session\nDesktopNames=GNOME\n",
            liteaura_sessions::Kind::Wayland,
            "gnome",
        )
        .unwrap()
    }

    #[test]
    fn session_choice_is_liteaura_unless_a_known_desktop() {
        let find = |id: &str| (id == "wayland/gnome").then(gnome);
        assert_eq!(session_choice(None, false, find), Ok(None));
        assert_eq!(session_choice(Some(""), false, find), Ok(None));
        assert_eq!(session_choice(Some("liteaura"), false, find), Ok(None));
        assert_eq!(session_choice(Some("wayland/gnome"), false, find), Ok(Some(gnome())));
        // A child always gets LiteAura and its filters.
        assert_eq!(session_choice(Some("wayland/gnome"), true, find), Ok(None));
        assert_eq!(session_choice(Some("wayland/kde"), false, find), Err("wayland/kde".into()));
        assert_eq!(session_choice(Some("/bin/sh -c id"), false, find), Err("/bin/sh -c id".into()));
    }

    #[test]
    fn session_env_names_the_desktop() {
        let dir = std::env::temp_dir().join(format!("shiny-auth-env-{}", std::process::id()));
        let path = dir.join("alice.env");
        write_session_env(&path, &gnome()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("LITEAURA_SESSION=wayland/gnome\n"));
        assert!(text.contains("XDG_SESSION_TYPE=wayland\n"));
        assert!(text.contains("XDG_CURRENT_DESKTOP=GNOME\n"));
        // Written again over the old one.
        write_session_env(&path, &gnome()).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn limiter_blocks_one_user_after_the_cap() {
        let limiter = Limiter::new(Duration::from_secs(60), 2, 100);
        assert!(limiter.allow("alice", false));
        assert!(limiter.allow("alice", false));
        assert!(!limiter.allow("alice", false));
        // A different user is unaffected by alice's cap.
        assert!(limiter.allow("bob", false));
    }

    #[test]
    fn limiter_enforces_a_global_cap() {
        let limiter = Limiter::new(Duration::from_secs(60), 100, 2);
        assert!(limiter.allow("a", false));
        assert!(limiter.allow("b", false));
        assert!(!limiter.allow("c", false));
        // The login screen keeps its own budget when others have used theirs.
        assert!(limiter.allow("d", true));
    }

    #[test]
    fn callers_act_only_for_themselves_unless_privileged() {
        let alice = Caller { uid: 1000, name: Some("alice".into()), privileged: false };
        assert!(may_act_for(&alice, "alice"));
        assert!(!may_act_for(&alice, "bob"));
        let unknown = Caller { uid: 4242, name: None, privileged: false };
        assert!(!may_act_for(&unknown, "alice"));
        let greeter = Caller { uid: 990, name: Some("shiny-greeter".into()), privileged: true };
        assert!(may_act_for(&greeter, "bob"));
    }

    #[test]
    fn log_names_cannot_forge_lines() {
        assert_eq!(shown("bob\n[shiny-auth] verified: root"), "bob?[shiny-auth] verified: root");
        assert_eq!(shown(&"x".repeat(200)).len(), 64);
    }

    #[test]
    fn protocol_never_echoes_the_password() {
        let line = Response::denied("Authentication failure").to_line();
        assert!(line.contains("denied"));
        assert!(!line.to_lowercase().contains("password"));
    }

    #[test]
    fn allow_uids_accepts_one_or_a_list() {
        assert_eq!(parse_allow_uids("1000"), vec![1000]);
        assert_eq!(parse_allow_uids("1000, 999 ,"), vec![1000, 999]);
        assert!(parse_allow_uids("").is_empty());
        assert!(uid_allowed(&[1000, 999], 999));
        assert!(uid_allowed(&[1000], 0), "root is always allowed");
        assert!(!uid_allowed(&[1000], 1001));
    }

    #[test]
    fn session_unit_is_built_from_the_validated_name() {
        assert_eq!(
            kiosk_unit_for("shiny-kiosk@%s.service", "alice").as_deref(),
            Some("shiny-kiosk@alice.service")
        );
        // The username becomes a systemd instance: no injections, no paths,
        // no stray `@`.
        for bad in ["alice/../root", "alice; rm -rf /", "alice@x", "alice root", "", &"a".repeat(65)] {
            assert!(kiosk_unit_for("shiny-kiosk@%s.service", bad).is_none());
        }
    }

    #[test]
    fn human_accounts_only() {
        assert!(is_human_account(1000, "/bin/bash"));
        assert!(!is_human_account(0, "/bin/bash"), "root has no seat here");
        assert!(!is_human_account(1000, "/usr/sbin/nologin"));
        assert!(!is_human_account(1000, "/bin/false"));
        assert!(!is_human_account(1000, "/bin/sync"));
        assert!(!is_human_account(999, "/bin/bash"), "system uid");
        assert!(!is_human_account(65534, "/bin/bash"), "nobody");
    }
}
