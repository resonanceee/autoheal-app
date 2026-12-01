//! The person at the screen: the console user (SCDynamicStoreCopyConsoleUser), and programs run as that user in their
//! login session (osascript, defaults, per-user preferences). The service runs as root in the system bootstrap, so
//! without this a per-user setting would be read or changed for root, and GUI-session services would be out of reach.
//!
//! As root: `launchctl asuser <uid>` puts the program in the user's Mach bootstrap and audit session (it "does not
//! modify the process' credentials", launchctl(1)), and `sudo -u <user>` then switches to the user's uid, gid and
//! groups. `env -i` gives it a clean environment: nothing is inherited from the service.

use objc2_system_configuration::SCDynamicStore;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A program run as the user is killed after this long (a stuck Apple Event must not hang a repair).
pub const TIMEOUT_SECS: u32 = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub uid: u32,
    pub gid: u32,
    pub user: String,
    pub home: String,
}

/// The user signed in at the screen (fast user switching: the one in front), None at the login window.
pub fn console() -> Option<Session> {
    let (mut uid, mut gid) = (0, 0);
    let name = unsafe { SCDynamicStore::console_user(None, &mut uid, &mut gid) }?.to_string();
    // loginwindow owns the console while nobody is signed in; root never is "the user".
    if name.is_empty() || name == "loginwindow" || uid == 0 {
        return None;
    }
    Some(Session { uid, gid, home: home(uid)?, user: name })
}

/// The user's home folder from the directory service (getpwuid_r).
fn home(uid: u32) -> Option<String> {
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out = std::ptr::null_mut();
    let mut buf = vec![0 as libc::c_char; 4096];
    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr(), buf.len(), &mut out) };
    if r != 0 || out.is_null() || pw.pw_dir.is_null() {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned())
}

impl Session {
    /// The whole environment a program gets as this user (nothing inherited from the service).
    pub fn env(&self) -> Vec<String> {
        vec![
            format!("HOME={}", self.home),
            format!("USER={}", self.user),
            format!("LOGNAME={}", self.user),
            "PATH=/usr/bin:/bin:/usr/sbin:/sbin".into(),
            "LC_ALL=C".into(),
            "LANG=C".into(),
        ]
    }

    /// argv that runs `cmd` as this user in their session. `admin` (the caller is root, e.g. the service):
    /// `launchctl asuser` + `sudo -n -u`; false: the caller already is the user. Journal undo records can store this
    /// argv as is (`Undo::Exec`, run with `super::run_all`), so the undo runs as the same user.
    pub fn argv(&self, cmd: &[&str], admin: bool) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        if admin {
            let uid = self.uid.to_string();
            v.extend(["/bin/launchctl", "asuser", &uid, "/usr/bin/sudo", "-n", "-u", &self.user, "--"].map(String::from));
        }
        v.extend(["/usr/bin/env".to_string(), "-i".to_string()]);
        v.extend(self.env());
        v.extend(cmd.iter().map(|s| s.to_string()));
        v
    }

    /// Runs `cmd` as this user (root or the user themself may call it), killed after `secs`. Ok(stdout) on exit 0,
    /// Err(stderr or why) otherwise.
    pub fn run(&self, cmd: &[&str], secs: u32) -> Result<String, String> {
        let argv = self.argv(cmd, super::is_root());
        run_for(&argv, Duration::from_secs(secs.into()))
    }
}

/// Runs `cmd` as the console user: the usual entry point. Err when nobody is signed in at the screen.
pub fn run(cmd: &[&str]) -> Result<String, String> {
    console().ok_or("Nobody is signed in at the screen.")?.run(cmd, TIMEOUT_SECS)
}

/// argv with a deadline (macOS has no timeout(1)): its own process group, killed as a whole when time is up.
pub fn run_for(argv: &[String], limit: Duration) -> Result<String, String> {
    let (prog, args) = argv.split_first().ok_or("empty command")?;
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{prog}: {e}"))?;
    // Readers drain both pipes meanwhile, so a chatty program can't block on a full pipe.
    let reader = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = reader(Box::new(child.stdout.take().ok_or("no stdout")?));
    let err = reader(Box::new(child.stderr.take().ok_or("no stderr")?));
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(s);
        }
        if Instant::now() >= end {
            unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    match status {
        None => Err(format!("{} did not answer within {} s", cmd_name(argv), limit.as_secs())),
        Some(s) if s.success() => Ok(out),
        Some(s) => {
            let e: String = err.trim().chars().take(300).collect();
            Err(if e.is_empty() { format!("{} exit {:?}", cmd_name(argv), s.code()) } else { e })
        }
    }
}

/// The program the user asked for (after the launchctl/sudo/env prefix), for messages.
fn cmd_name(argv: &[String]) -> &str {
    argv.iter().skip_while(|a| *a != "-i").skip(1).find(|a| !a.contains('=')).or(argv.first()).map_or("", |s| s.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Session {
        let uid = unsafe { libc::getuid() };
        Session { uid, gid: unsafe { libc::getgid() }, user: "someone".into(), home: home(uid).unwrap() }
    }

    #[test]
    fn root_runs_through_launchctl_asuser_and_sudo() {
        let s = Session { uid: 501, gid: 20, user: "anna".into(), home: "/Users/anna".into() };
        let a = s.argv(&["/usr/bin/defaults", "read", "-g"], true);
        assert_eq!(a[..8], ["/bin/launchctl", "asuser", "501", "/usr/bin/sudo", "-n", "-u", "anna", "--"]);
        assert_eq!(a[8..10], ["/usr/bin/env", "-i"]);
        assert!(a.contains(&"HOME=/Users/anna".to_string()) && a.ends_with(&["/usr/bin/defaults".into(), "read".into(), "-g".into()]));
        assert_eq!(s.argv(&["/usr/bin/true"], false)[0], "/usr/bin/env", "the user themself: no launchctl/sudo");
        assert_eq!(cmd_name(&a), "/usr/bin/defaults");
    }

    #[test]
    fn runs_with_a_clean_env_and_a_deadline() {
        let s = me();
        let a = s.argv(&["/bin/sh", "-c", "echo $HOME:$LC_ALL:${AUTOHEAL_DATA-unset}"], false);
        assert_eq!(run_for(&a, Duration::from_secs(5)).unwrap().trim(), format!("{}:C:unset", s.home));
        let t = Instant::now();
        let slow = s.argv(&["/bin/sh", "-c", "sleep 30 & sleep 30"], false);
        assert!(run_for(&slow, Duration::from_millis(300)).unwrap_err().contains("did not answer"));
        assert!(t.elapsed() < Duration::from_secs(5), "the whole group is killed, not waited for");
        assert!(run_for(&s.argv(&["/usr/bin/false"], false), Duration::from_secs(5)).unwrap_err().contains("/usr/bin/false exit"));
    }

    #[test]
    fn console_user_is_a_real_user_or_none() {
        // A signed-in Mac (dev machine) has one; a CI runner may not.
        if let Some(s) = console() {
            assert!(s.uid > 0 && !s.user.is_empty() && s.home.starts_with('/'));
        }
    }
}
