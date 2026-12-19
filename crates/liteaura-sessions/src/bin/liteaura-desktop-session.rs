//! Start the desktop picked on LiteAura's login screen.
//!
//! Run by `shiny-desktop@<user>.service` as the account that signed in, on the
//! seat's VT, inside the logind session the unit's `PAMName=login` opened.
//! `shiny-auth` checked the choice as root and wrote it to the unit's
//! environment file (`LITEAURA_SESSION` and the `XDG_*` variables, which
//! pam_systemd also uses for the session's type). This program looks the
//! session up again in the system's session files (the environment carries an
//! id, never a command), then replaces itself with the desktop:
//!
//! - a Wayland desktop runs through the account's login shell
//!   (`$SHELL -l -c 'exec …'`), as GDM does, so `~/.profile` applies;
//! - an X11 desktop runs under `xinit` on the seat's VT, through Debian's
//!   `/etc/X11/Xsession` when there is one.
//!
//! When the desktop ends, the unit stops and the login screen comes back
//! (`shiny-seat-stop.sh desktop`).

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use liteaura_sessions::{dirs_from_env, find, x_available, Kind};

fn main() -> ExitCode {
    let id = std::env::var("LITEAURA_SESSION").unwrap_or_default();
    let Some(session) = find(&dirs_from_env(), x_available(), id.trim()) else {
        eprintln!("liteaura-desktop-session: no installed session {id:?}");
        return ExitCode::from(1);
    };
    for (key, value) in session.environment() {
        std::env::set_var(key, value);
    }
    let shell = std::env::var("SHELL").ok().filter(|s| s.starts_with('/') && Path::new(s).is_file());
    let shell = shell.unwrap_or_else(|| "/bin/sh".into());
    eprintln!("liteaura-desktop-session: starting {} ({}): {}", session.name, session.id, session.exec);

    let err = match session.kind {
        Kind::Wayland => Command::new(&shell).arg("-l").arg("-c").arg(format!("exec {}", session.exec)).exec(),
        Kind::X11 => {
            let display = free_display();
            let vt = std::env::var("XDG_VTNR").ok().filter(|v| v.parse::<u32>().is_ok()).unwrap_or_else(|| "1".into());
            let mut cmd = Command::new("/usr/bin/xinit");
            if Path::new("/etc/X11/Xsession").is_file() {
                // Xsession takes the whole command line as one argument.
                cmd.arg("/etc/X11/Xsession").arg(&session.exec);
            } else {
                cmd.arg(&shell).arg("-l").arg("-c").arg(format!("exec {}", session.exec));
            }
            cmd.arg("--")
                .arg(format!(":{display}"))
                .arg(format!("vt{vt}"))
                .args(["-keeptty", "-nolisten", "tcp"])
                .exec()
        }
    };
    eprintln!("liteaura-desktop-session: could not start {}: {err}", session.id);
    ExitCode::from(1)
}

/// The first X display with no server: no lock file and no socket.
fn free_display() -> u32 {
    (0..64)
        .find(|n| {
            !Path::new(&format!("/tmp/.X{n}-lock")).exists()
                && !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
        })
        .unwrap_or(0)
}
