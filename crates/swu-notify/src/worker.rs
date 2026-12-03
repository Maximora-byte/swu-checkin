//! Launch exactly one notification worker and retain only its exit status.

use std::fmt;
use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::NotifyChannel;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const TERMINATE_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug)]
enum Failure {
    Spawn,
    Timeout,
    CleanupTimeout,
    CleanupError,
    Nonzero(u32),
    #[cfg(unix)]
    Signal(i32),
}

#[derive(Debug)]
pub(crate) struct WorkerFailure {
    cause: Failure,
    elapsed_ms: u32,
}

impl fmt::Display for WorkerFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.cause {
            Failure::Spawn => {
                f.write_str("notify stage=spawn reason=spawn_error outcome=not_sent")?
            }
            Failure::Timeout => {
                f.write_str("notify stage=send reason=timeout outcome=unknown_after_send")?
            }
            Failure::CleanupTimeout => {
                f.write_str("notify stage=send reason=cleanup_timeout outcome=unknown_after_send")?
            }
            Failure::CleanupError => {
                f.write_str("notify stage=send reason=cleanup_error outcome=unknown_after_send")?
            }
            Failure::Nonzero(code) => write!(
                f,
                "notify stage=send reason=nonzero_exit outcome=unknown_after_send exit={code}"
            )?,
            #[cfg(unix)]
            Failure::Signal(signal) => write!(
                f,
                "notify stage=send reason=signal_exit outcome=unknown_after_send signal={signal}"
            )?,
        }
        write!(f, " elapsed_ms={}", self.elapsed_ms)
    }
}

fn worker_command(self_exe: &Path, channel: NotifyChannel, body: &str) -> Command {
    let (name, key) = match channel {
        NotifyChannel::Telegram => ("telegram", "SWUDK_TELEGRAM_BODY"),
        NotifyChannel::Email => ("email", "SWUDK_EMAIL_BODY"),
    };
    let mut cmd = Command::new(self_exe);
    cmd.args(["notify", "--send-child", name]).env(key, body);
    cmd
}

pub(crate) fn run(
    self_exe: &Path,
    channel: NotifyChannel,
    body: &str,
    timeout: Duration,
) -> Result<(), WorkerFailure> {
    supervise(
        &mut worker_command(self_exe, channel, body),
        timeout,
        TERMINATE_GRACE,
    )
}

fn wait_until_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Err(err) if err.kind() != io::ErrorKind::Interrupted => return Err(err),
            _ => {}
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        thread::sleep(POLL_INTERVAL.min(remaining));
    }
}

fn reap(child: &mut Child, grace: Duration) -> Result<(), Failure> {
    match wait_until_exit(child, grace) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(Failure::CleanupTimeout),
        Err(_) => Err(Failure::CleanupError),
    }
}

#[cfg(unix)]
fn signal_group(group: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    // SAFETY: killpg has no memory arguments. The caller holds the unreaped
    // group leader until the final signal, except for the non-destructive probe.
    if unsafe { libc::killpg(group, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn stop_child(child: &mut Child, grace: Duration) -> Result<(), Failure> {
    let group = child.id() as libc::pid_t;
    match signal_group(group, libc::SIGTERM) {
        Err(err) if err.raw_os_error() != Some(libc::ESRCH) => return Err(Failure::CleanupError),
        _ => {}
    }
    // Reaping the leader during this grace period could let the PGID be reused.
    thread::sleep(grace);
    match signal_group(group, libc::SIGKILL) {
        Ok(()) => {}
        Err(err) if err.raw_os_error() == Some(libc::ESRCH) => {}
        Err(err) if err.raw_os_error() == Some(libc::EPERM) => {
            // Darwin may reject KILL on a zombie-only group. After reaping,
            // accept only proof of disappearance and never signal that PGID again.
            reap(child, grace)?;
            return match signal_group(group, 0) {
                Err(err) if err.raw_os_error() == Some(libc::ESRCH) => Ok(()),
                _ => Err(Failure::CleanupError),
            };
        }
        Err(_) => return Err(Failure::CleanupError),
    }
    reap(child, grace)
}

#[cfg(not(unix))]
fn stop_child(child: &mut Child, grace: Duration) -> Result<(), Failure> {
    child.kill().map_err(|_| Failure::CleanupError)?;
    reap(child, grace)
}

fn supervise(
    command: &mut Command,
    timeout: Duration,
    grace: Duration,
) -> Result<(), WorkerFailure> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and the closure does not allocate
        // or acquire locks between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    let started = Instant::now();
    let fail = |cause| WorkerFailure {
        cause,
        elapsed_ms: started.elapsed().as_millis().min(999_999) as u32,
    };
    let mut child = command.spawn().map_err(|_| fail(Failure::Spawn))?;
    let status = match wait_until_exit(&mut child, timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            let cause = stop_child(&mut child, grace)
                .err()
                .unwrap_or(Failure::Timeout);
            return Err(fail(cause));
        }
        // An unexpected wait error cannot establish ownership of the PID.
        // Keep the replay quarantine rather than signalling an uncertain identity.
        Err(_) => return Err(fail(Failure::CleanupError)),
    };
    if status.success() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Err(fail(Failure::Signal(signal)));
        }
    }
    Err(fail(Failure::Nonzero(status.code().unwrap_or(1) as u32)))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_command_keeps_body_out_of_arguments() {
        for (channel, name, key) in [
            (NotifyChannel::Email, "email", "SWUDK_EMAIL_BODY"),
            (NotifyChannel::Telegram, "telegram", "SWUDK_TELEGRAM_BODY"),
        ] {
            let command = worker_command(Path::new("example"), channel, "sample-private-body");
            assert_eq!(
                command.get_args().collect::<Vec<_>>(),
                ["notify", "--send-child", name]
            );
            assert_eq!(
                command.get_envs().collect::<Vec<_>>(),
                [(key.as_ref(), Some("sample-private-body".as_ref()))]
            );
        }
    }

    #[test]
    fn missing_executable_does_not_disclose_path_or_body() {
        let failure = run(
            Path::new("absent-private-fixture-program"),
            NotifyChannel::Email,
            "sensitive-body",
            Duration::from_secs(2),
        )
        .unwrap_err();
        let text = failure.to_string();
        let ms = text
            .strip_prefix("notify stage=spawn reason=spawn_error outcome=not_sent elapsed_ms=")
            .unwrap();
        assert!(ms.parse::<u32>().unwrap() <= 999_999);
    }

    #[test]
    fn nonzero_worker_exit_is_reported_without_child_output() {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd.exe");
            command.args(["/D", "/C", "echo private-message & exit /b 7"]);
            command
        };
        #[cfg(unix)]
        let mut command = {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "echo private-message >&2; exit 7"]);
            command
        };
        let failure =
            supervise(&mut command, Duration::from_secs(5), Duration::from_secs(2)).unwrap_err();
        assert!(failure.to_string().starts_with(
            "notify stage=send reason=nonzero_exit outcome=unknown_after_send exit=7 elapsed_ms="
        ));
    }

    #[cfg(unix)]
    #[test]
    fn signal_exit_reports_only_signal_number() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "kill -TERM $$"]);
        let failure =
            supervise(&mut command, Duration::from_secs(5), Duration::from_secs(2)).unwrap_err();
        assert!(failure.to_string().starts_with(
            "notify stage=send reason=signal_exit outcome=unknown_after_send signal=15 elapsed_ms="
        ));
    }

    #[cfg(windows)]
    #[test]
    fn timeout_terminates_windows_worker() {
        let mut command = Command::new("cmd.exe");
        // FOR and REM are cmd builtins; the fixture spawns no descendants.
        command.args(["/D", "/C", "for /L %i in (1,1,999999999) do @rem"]);
        let failure = supervise(
            &mut command,
            Duration::from_millis(100),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(failure.to_string().starts_with(
            "notify stage=send reason=timeout outcome=unknown_after_send elapsed_ms="
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn timeout_kills_group_after_leader_exits_on_term() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("survived");
        let mut cmd = Command::new("/bin/sh");
        cmd.env("MARKER", &marker)
            .env("READY", temp.path().join("ready"))
            .args([
                "-c",
                r#"
            trap 'exit 0' TERM
            (trap '' TERM; echo ready > "$READY"; sleep 1.5; echo alive > "$MARKER") &
            wait
        "#,
            ]);
        let failure = supervise(
            &mut cmd,
            Duration::from_millis(450),
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(failure.to_string().starts_with(
            "notify stage=send reason=timeout outcome=unknown_after_send elapsed_ms="
        ));
        std::thread::sleep(Duration::from_millis(1600));
        assert!(
            temp.path().join("ready").exists(),
            "descendant did not start"
        );
        assert!(!marker.exists(), "same-group descendant survived");
    }
}
