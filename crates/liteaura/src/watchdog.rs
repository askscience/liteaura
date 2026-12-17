//! The app view's watchdog: a renderer that stopped answering is restarted.
//!
//! The app view's renderer can end up half alive: its timers still run and
//! its console messages still reach the shell, but nothing the browser sends
//! it lands any more. Its requests never get an answer, it paints no frame,
//! it takes no key or touch, and the screen keeps the last picture (a lock
//! screen clock stuck for hours). The process does not die, so
//! `onRenderProcessTerminated` never fires and the crash path never reloads
//! it. Killing that renderer by hand brought the app straight back.
//!
//! So the shell asks: every [`PING_EVERY`] it runs a trivial script in the
//! app view, and the answer comes back through the same browser→renderer
//! path that input and network replies take. When nothing has come back for
//! [`SILENT_LIMIT`] (and at least [`MIN_UNANSWERED`] pings went out), the
//! watchdog asks for a recovery: the shell kills the app view's renderer and
//! the ordinary crash path loads the app again (locked, as the server keeps
//! the lock).
//!
//! This module is the policy alone (no Qt, no clock of its own), so it can be
//! tested; `main.rs` feeds it the pump's ticks, the answers and the view's
//! load events.

use std::time::{Duration, Instant};

/// How often the app view is asked.
pub const PING_EVERY: Duration = Duration::from_secs(10);
/// How long without any answer before the renderer counts as hung. Generous:
/// a busy page answers within a second, and a reload in progress resets it.
pub const SILENT_LIMIT: Duration = Duration::from_secs(60);
/// Unanswered pings needed on top of the silence, so one late tick never
/// decides alone.
pub const MIN_UNANSWERED: u32 = 3;
/// A gap between two pump ticks this long means the shell itself was not
/// running (a suspend, a stalled GUI thread): the page could not have
/// answered either, so the count starts again.
pub const SHELL_STALL: Duration = Duration::from_secs(20);
/// At most one recovery per this long, so a renderer that comes back hung
/// is not killed in a tight loop.
pub const RECOVERY_COOLDOWN: Duration = Duration::from_secs(180);

/// The callback id of the ping script's result (`shim::main_run_js`).
pub const PING_CALLBACK_ID: i32 = 2;
/// The script itself: no side effects, nothing the page can see.
pub const PING_SCRIPT: &str = "1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing to do on this tick.
    Idle,
    /// Run [`PING_SCRIPT`] in the app view with [`PING_CALLBACK_ID`].
    Ping,
    /// The app view has not answered for this long: restart its renderer.
    Recover { silent_for: Duration },
}

#[derive(Debug)]
pub struct Watchdog {
    /// Off until the app view has finished its first load.
    armed: bool,
    last_tick: Option<Instant>,
    last_ping: Option<Instant>,
    /// The last answer, or the moment counting (re)started.
    last_answer: Option<Instant>,
    unanswered: u32,
    last_recovery: Option<Instant>,
}

impl Default for Watchdog {
    fn default() -> Self {
        Self::new()
    }
}

impl Watchdog {
    pub const fn new() -> Self {
        Self {
            armed: false,
            last_tick: None,
            last_ping: None,
            last_answer: None,
            unanswered: 0,
            last_recovery: None,
        }
    }

    /// The app view finished loading a document: start (or keep) watching.
    pub fn arm(&mut self, now: Instant) {
        self.armed = true;
        self.restart(now);
    }

    /// The app view's document changed (a load started or finished, the
    /// renderer was replaced): answers to the old one may never come.
    pub fn restart(&mut self, now: Instant) {
        self.last_answer = Some(now);
        self.last_ping = None;
        self.unanswered = 0;
    }

    /// The app view answered a ping.
    pub fn answered(&mut self, now: Instant) {
        self.last_answer = Some(now);
        self.unanswered = 0;
    }

    /// One pump tick: what the shell should do now.
    pub fn tick(&mut self, now: Instant) -> Action {
        let stalled = self
            .last_tick
            .is_some_and(|last| now.saturating_duration_since(last) >= SHELL_STALL);
        self.last_tick = Some(now);
        if !self.armed {
            return Action::Idle;
        }
        if stalled {
            self.restart(now);
        }
        let since_answer = now.saturating_duration_since(*self.last_answer.get_or_insert(now));
        let cooled = self
            .last_recovery
            .is_none_or(|at| now.saturating_duration_since(at) >= RECOVERY_COOLDOWN);
        if since_answer >= SILENT_LIMIT && self.unanswered >= MIN_UNANSWERED && cooled {
            self.last_recovery = Some(now);
            self.restart(now);
            return Action::Recover {
                silent_for: since_answer,
            };
        }
        let due = self
            .last_ping
            .is_none_or(|at| now.saturating_duration_since(at) >= PING_EVERY);
        if due {
            self.last_ping = Some(now);
            self.unanswered = self.unanswered.saturating_add(1);
            return Action::Ping;
        }
        Action::Idle
    }
}

/// Is this `/proc/<pid>/cmdline` a QtWebEngine renderer? The shell only ever
/// kills a process that is one, never whatever a stale pid points to now.
pub fn cmdline_is_renderer(cmdline: &[u8]) -> bool {
    let mut args = cmdline.split(|b| *b == 0).filter(|a| !a.is_empty());
    let Some(program) = args.next() else {
        return false;
    };
    let program = String::from_utf8_lossy(program);
    if !program
        .rsplit('/')
        .next()
        .is_some_and(|name| name == "QtWebEngineProcess")
    {
        return false;
    }
    args.any(|arg| arg == b"--type=renderer")
}

/// Kill the renderer `pid` if it is one of this shell's QtWebEngine renderers.
/// Returns whether a signal was sent.
#[cfg(target_os = "linux")]
pub fn kill_renderer(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 1 || pid == std::process::id() as i32 {
        return false;
    }
    let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    if !cmdline_is_renderer(&cmdline) {
        return false;
    }
    // The renderers are this process's descendants (through the zygote).
    if !descends_from(pid, std::process::id() as i32) {
        return false;
    }
    unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
}

/// Is `ancestor` among the first few parents of `pid`? The renderers hang
/// under the zygote, which hangs under the shell.
#[cfg(target_os = "linux")]
fn descends_from(pid: i32, ancestor: i32) -> bool {
    let mut current = pid;
    for _ in 0..4 {
        let Some(parent) = std::fs::read_to_string(format!("/proc/{current}/stat"))
            .ok()
            .and_then(|stat| parent_of_stat(&stat))
        else {
            return false;
        };
        if parent == ancestor {
            return true;
        }
        if parent <= 1 {
            return false;
        }
        current = parent;
    }
    false
}

#[cfg(not(target_os = "linux"))]
pub fn kill_renderer(_pid: i64) -> bool {
    false
}

/// The parent pid in a `/proc/<pid>/stat` line (the field after the state,
/// which follows the command name in parentheses — a name may hold spaces).
fn parent_of_stat(stat: &str) -> Option<i32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    fields.next()?; // state
    fields.next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// Ticks every 100 ms from `from` for `span`, answering nothing; returns
    /// the actions that were not `Idle`, with their offset.
    fn run(
        dog: &mut Watchdog,
        start: Instant,
        from: Duration,
        span: Duration,
    ) -> Vec<(Duration, Action)> {
        let mut out = Vec::new();
        let mut t = from;
        while t < from + span {
            let action = dog.tick(start + t);
            if action != Action::Idle {
                out.push((t, action));
            }
            t += Duration::from_millis(100);
        }
        out
    }

    #[test]
    fn stays_quiet_until_the_first_load() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        assert!(run(&mut dog, start, secs(0), secs(300)).is_empty());
    }

    #[test]
    fn an_answering_page_is_never_recovered() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        let mut t = Duration::ZERO;
        while t < secs(600) {
            if dog.tick(start + t) == Action::Ping {
                // The answer comes back a moment later.
                dog.answered(start + t + Duration::from_millis(30));
            }
            assert!(!matches!(dog.tick(start + t), Action::Recover { .. }));
            t += Duration::from_millis(100);
        }
    }

    #[test]
    fn a_silent_page_is_recovered_once_after_the_limit() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        let actions = run(&mut dog, start, secs(0), secs(120));
        let recoveries: Vec<_> = actions
            .iter()
            .filter(|(_, a)| matches!(a, Action::Recover { .. }))
            .collect();
        assert_eq!(recoveries.len(), 1, "{actions:?}");
        let (at, action) = recoveries[0];
        assert_eq!(*at, SILENT_LIMIT);
        assert_eq!(
            *action,
            Action::Recover {
                silent_for: SILENT_LIMIT
            }
        );
        // Pinged every ten seconds before that.
        let pings = actions
            .iter()
            .filter(|(t, a)| *a == Action::Ping && *t < SILENT_LIMIT)
            .count();
        assert_eq!(pings, 6);
    }

    #[test]
    fn a_page_that_stays_hung_is_not_killed_in_a_loop() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        let actions = run(&mut dog, start, secs(0), secs(400));
        let at: Vec<_> = actions
            .iter()
            .filter(|(_, a)| matches!(a, Action::Recover { .. }))
            .map(|(t, _)| *t)
            .collect();
        assert_eq!(at.len(), 2, "{at:?}");
        assert!(at[1] - at[0] >= RECOVERY_COOLDOWN);
    }

    #[test]
    fn a_reload_restarts_the_count() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        run(&mut dog, start, secs(0), secs(50));
        // The document changes at 50 s: pings to the old one are forgotten.
        dog.restart(start + secs(50));
        let actions = run(&mut dog, start, secs(50), secs(50));
        assert!(
            actions.iter().all(|(_, a)| *a == Action::Ping),
            "{actions:?}"
        );
    }

    #[test]
    fn a_stalled_shell_does_not_blame_the_page() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        run(&mut dog, start, secs(0), secs(50));
        // No tick for five minutes (a suspend, a stuck GUI thread), then on.
        let actions = run(&mut dog, start, secs(350), secs(30));
        assert!(
            actions.iter().all(|(_, a)| *a == Action::Ping),
            "{actions:?}"
        );
    }

    #[test]
    fn a_late_answer_rescues_the_page() {
        let start = Instant::now();
        let mut dog = Watchdog::new();
        dog.arm(start);
        run(&mut dog, start, secs(0), secs(55));
        dog.answered(start + secs(55));
        let actions = run(&mut dog, start, secs(55), secs(30));
        assert!(
            actions.iter().all(|(_, a)| *a == Action::Ping),
            "{actions:?}"
        );
    }

    #[test]
    fn only_a_qtwebengine_renderer_matches() {
        assert!(cmdline_is_renderer(
            b"/usr/lib/qt6/libexec/QtWebEngineProcess\0--type=renderer\0--lang=it\0"
        ));
        assert!(!cmdline_is_renderer(
            b"/usr/lib/qt6/libexec/QtWebEngineProcess\0--type=gpu-process\0"
        ));
        assert!(!cmdline_is_renderer(b"/usr/bin/shiny\0--type=renderer\0"));
        assert!(!cmdline_is_renderer(
            b"/tmp/QtWebEngineProcessX\0--type=renderer\0"
        ));
        assert!(!cmdline_is_renderer(b""));
    }

    #[test]
    fn parent_pid_survives_spaces_in_the_name() {
        assert_eq!(
            parent_of_stat("1234 (QtWebEngineProc) S 77 1234 77 0"),
            Some(77)
        );
        assert_eq!(parent_of_stat("1234 (a b) c)) R 5 1 1"), Some(5));
        assert_eq!(parent_of_stat("garbage"), None);
    }
}
