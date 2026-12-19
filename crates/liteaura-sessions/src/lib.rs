//! The desktop sessions installed on this machine.
//!
//! LiteAura's login screen can start another desktop (GNOME, KDE Plasma,
//! Xfce…) instead of LiteAura. Desktops announce themselves the way every
//! display manager expects: a `.desktop` file in `wayland-sessions/` or
//! `xsessions/` under `/usr/share` (or `/usr/local/share`). This crate reads
//! those files for three callers:
//!
//! - the greeter's server lists them for the picker (names only);
//! - `shiny-auth`, as root, checks the session a login asks for: the request
//!   names a session id, never a command, and the id must be one of these
//!   files;
//! - `liteaura-desktop-session`, as the account that signed in, starts it.
//!
//! An id is `<kind>/<file>`: `wayland/gnome` is
//! `/usr/share/wayland-sessions/gnome.desktop`. LiteAura itself is the id
//! [`LITEAURA`], always present and never read from a file.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// LiteAura's own session: the default, and not a `.desktop` file here.
pub const LITEAURA: &str = "liteaura";

/// Wayland session or X11 session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Wayland,
    X11,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Wayland => "wayland",
            Kind::X11 => "x11",
        }
    }

    fn from_dir(dir: &Path) -> Option<Kind> {
        match dir.file_name()?.to_str()? {
            "wayland-sessions" => Some(Kind::Wayland),
            "xsessions" => Some(Kind::X11),
            _ => None,
        }
    }
}

/// One desktop the login screen can start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// `<kind>/<file>`, e.g. `wayland/gnome`.
    pub id: String,
    pub kind: Kind,
    /// The file name without `.desktop`.
    pub file: String,
    /// `Name=`.
    pub name: String,
    /// `Name[<locale>]=`, by locale (`it`, `pt_BR`…).
    pub names: BTreeMap<String, String>,
    /// `Exec=`, without field codes.
    pub exec: String,
    /// `DesktopNames=`, for `XDG_CURRENT_DESKTOP`.
    pub desktop_names: Vec<String>,
}

impl Session {
    /// What the session's processes are told about it. Every value is
    /// limited to characters an environment file and a shell never treat
    /// specially.
    pub fn environment(&self) -> Vec<(&'static str, String)> {
        let current = if self.desktop_names.is_empty() {
            self.file.clone()
        } else {
            self.desktop_names.join(":")
        };
        vec![
            ("LITEAURA_SESSION", self.id.clone()),
            ("XDG_SESSION_TYPE", self.kind.as_str().to_string()),
            ("XDG_SESSION_DESKTOP", self.file.clone()),
            ("DESKTOP_SESSION", self.file.clone()),
            ("XDG_CURRENT_DESKTOP", current),
        ]
    }
}

/// Where desktops install their session files, searched in this order (a
/// file in `/usr/local` hides the one of the same name in `/usr`).
pub fn system_dirs() -> Vec<PathBuf> {
    [
        "/usr/local/share/wayland-sessions",
        "/usr/share/wayland-sessions",
        "/usr/local/share/xsessions",
        "/usr/share/xsessions",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect()
}

/// The directories to read: `LITEAURA_SESSION_DIRS` (colon separated, each
/// one ending in `wayland-sessions` or `xsessions`) for tests, else
/// [`system_dirs`]. Only unprivileged callers use this; `shiny-auth` always
/// reads the system directories.
pub fn dirs_from_env() -> Vec<PathBuf> {
    match std::env::var("LITEAURA_SESSION_DIRS") {
        Ok(v) if !v.trim().is_empty() => v.split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect(),
        _ => system_dirs(),
    }
}

/// Can an X11 session start here? It needs `xinit` and an X server; without
/// them X11 desktops are left out of the list.
pub fn x_available() -> bool {
    Path::new("/usr/bin/xinit").exists()
        && (Path::new("/usr/bin/Xorg").exists() || Path::new("/usr/lib/xorg/Xorg").exists())
}

/// A well-formed session id: `wayland/<file>` or `x11/<file>`, the file a
/// plain name. Nothing else is ever looked up.
pub fn valid_id(id: &str) -> bool {
    let Some((kind, file)) = id.split_once('/') else { return false };
    matches!(kind, "wayland" | "x11") && valid_file(file)
}

fn valid_file(file: &str) -> bool {
    !file.is_empty()
        && file.len() <= 64
        && !file.starts_with('.')
        && file.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn plain_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Every usable session in `dirs`, sorted by name.
pub fn list(dirs: &[PathBuf], x_ok: bool) -> Vec<Session> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Some(kind) = Kind::from_dir(dir) else { continue };
        if kind == Kind::X11 && !x_ok {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files {
            let Some(file) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            if !valid_file(file) {
                continue;
            }
            let id = format!("{}/{file}", kind.as_str());
            if seen.contains(&id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            if let Some(session) = parse(&text, kind, file) {
                seen.insert(id);
                out.push(session);
            }
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

/// The session with this id, if it is installed and usable.
pub fn find(dirs: &[PathBuf], x_ok: bool, id: &str) -> Option<Session> {
    if !valid_id(id) {
        return None;
    }
    list(dirs, x_ok).into_iter().find(|s| s.id == id)
}

/// Read one session file. `None` when it is hidden, broken, LiteAura's own,
/// or names a program that is not installed.
pub fn parse(text: &str, kind: Kind, file: &str) -> Option<Session> {
    let mut in_entry = false;
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            fields.entry(key.trim().to_string()).or_insert_with(|| unescape(value.trim()));
        }
    }
    let truthy = |k: &str| fields.get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if truthy("Hidden") || truthy("NoDisplay") {
        return None;
    }
    if fields.get("Type").is_some_and(|t| t != "Application" && t != "XSession") {
        return None;
    }
    let exec = strip_field_codes(fields.get("Exec")?);
    if exec.is_empty() {
        return None;
    }
    if let Some(try_exec) = fields.get("TryExec") {
        if !installed(try_exec) {
            return None;
        }
    }
    let name = fields.get("Name").cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| file.to_string());
    if own(file, &exec) {
        return None;
    }
    let names = fields
        .iter()
        .filter_map(|(k, v)| {
            let locale = k.strip_prefix("Name[")?.strip_suffix(']')?;
            (!v.is_empty()).then(|| (locale.to_string(), v.clone()))
        })
        .collect();
    let desktop_names = fields
        .get("DesktopNames")
        .map(|v| v.split(';').map(str::trim).filter(|n| plain_name(n)).map(String::from).collect())
        .unwrap_or_default();
    Some(Session {
        id: format!("{}/{file}", kind.as_str()),
        kind,
        file: file.to_string(),
        name,
        names,
        exec,
        desktop_names,
    })
}

/// LiteAura's own entries: the LightDM session entry (it runs
/// `shiny-session`) and sway's, which every LiteAura install has because sway
/// is LiteAura's compositor, not a desktop the user picked.
fn own(file: &str, exec: &str) -> bool {
    matches!(file, "shiny" | "liteaura" | "sway")
        || exec.contains("shiny-session")
        || exec.contains("liteaura-live-session")
}

/// `\s`, `\n`, `\t`, `\r` and `\\` of the desktop entry format.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Drop the `%f`, `%U`… field codes (a session gets no files) and turn `%%`
/// into `%`.
fn strip_field_codes(exec: &str) -> String {
    let mut out = String::with_capacity(exec.len());
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                Some(_) | None => {}
            }
            continue;
        }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `TryExec`: an absolute path that exists, or a program on the system path.
fn installed(program: &str) -> bool {
    if program.starts_with('/') {
        return Path::new(program).is_file();
    }
    ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"]
        .iter()
        .any(|d| Path::new(d).join(program).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GNOME: &str = "[Desktop Entry]\nName=GNOME\nName[it]=GNOME\nComment=This session logs you into GNOME\nExec=/usr/bin/gnome-session\nTryExec=/bin/sh\nType=Application\nDesktopNames=GNOME\n";

    #[test]
    fn reads_a_session_file() {
        let s = parse(GNOME, Kind::Wayland, "gnome").unwrap();
        assert_eq!(s.id, "wayland/gnome");
        assert_eq!(s.name, "GNOME");
        assert_eq!(s.names.get("it").map(String::as_str), Some("GNOME"));
        assert_eq!(s.exec, "/usr/bin/gnome-session");
        assert_eq!(s.desktop_names, ["GNOME"]);
        let env = s.environment();
        assert!(env.contains(&("XDG_SESSION_TYPE", "wayland".into())));
        assert!(env.contains(&("XDG_CURRENT_DESKTOP", "GNOME".into())));
        assert!(env.contains(&("LITEAURA_SESSION", "wayland/gnome".into())));
    }

    #[test]
    fn leaves_out_hidden_missing_and_own_sessions() {
        assert!(parse("[Desktop Entry]\nName=X\nExec=x\nHidden=true\n", Kind::Wayland, "x").is_none());
        assert!(parse("[Desktop Entry]\nName=X\nExec=x\nNoDisplay=true\n", Kind::Wayland, "x").is_none());
        assert!(parse("[Desktop Entry]\nName=X\nExec=x\nTryExec=/nonexistent/x\n", Kind::Wayland, "x").is_none());
        assert!(parse("[Desktop Entry]\nName=X\n", Kind::Wayland, "x").is_none());
        assert!(parse("[Desktop Entry]\nName=Sway\nExec=sway\n", Kind::Wayland, "sway").is_none());
        assert!(parse("[Desktop Entry]\nName=Shiny\nExec=/usr/local/bin/shiny-session\n", Kind::Wayland, "shiny").is_none());
        // Keys of another group do not count.
        assert!(parse("[Other]\nExec=x\n[Desktop Entry]\nName=X\n", Kind::Wayland, "x").is_none());
    }

    #[test]
    fn exec_loses_field_codes_and_keeps_its_arguments() {
        let s = parse("[Desktop Entry]\nName=Plasma\nExec=/usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland %U\n", Kind::Wayland, "plasma").unwrap();
        assert_eq!(s.exec, "/usr/lib/plasma-dbus-run-session-if-needed /usr/bin/startplasma-wayland");
        assert_eq!(strip_field_codes("a 100%% %f"), "a 100%");
        assert_eq!(unescape(r"a\sb\\c"), r"a b\c");
    }

    #[test]
    fn ids_are_plain_names() {
        assert!(valid_id("wayland/gnome"));
        assert!(valid_id("x11/xfce"));
        assert!(valid_id("wayland/gnome-wayland.1_x"));
        for bad in ["gnome", "wayland/", "wayland/../x", "wayland/.x", "x11/a b", "tty/gnome", "wayland/a/b", "liteaura", "wayland/a;b"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn lists_both_kinds_and_finds_by_id() {
        let root = std::env::temp_dir().join(format!("liteaura-sessions-{}", std::process::id()));
        let w = root.join("wayland-sessions");
        let x = root.join("xsessions");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::create_dir_all(&x).unwrap();
        std::fs::write(w.join("gnome.desktop"), GNOME).unwrap();
        std::fs::write(w.join("sway.desktop"), "[Desktop Entry]\nName=Sway\nExec=sway\n").unwrap();
        std::fs::write(w.join("bad name.desktop"), GNOME).unwrap();
        std::fs::write(x.join("xfce.desktop"), "[Desktop Entry]\nName=Xfce Session\nExec=startxfce4\nDesktopNames=XFCE\n").unwrap();
        let dirs = vec![w.clone(), x.clone()];

        let all = list(&dirs, true);
        assert_eq!(all.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["wayland/gnome", "x11/xfce"]);
        // Without an X server, X11 desktops are not offered.
        assert_eq!(list(&dirs, false).len(), 1);
        assert_eq!(find(&dirs, true, "x11/xfce").unwrap().exec, "startxfce4");
        assert!(find(&dirs, false, "x11/xfce").is_none());
        assert!(find(&dirs, true, "wayland/sway").is_none());
        assert!(find(&dirs, true, "wayland/../xsessions/xfce").is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
