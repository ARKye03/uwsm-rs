//! `aux waitpid`: wait for a PID to exit.

use anyhow::{Context as _, anyhow};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use rustix::process::{Pid, PidfdFlags, pidfd_open};

use crate::output;

/// Waits for `pid` to exit; a missing PID is not an error.
///
/// # Errors
/// Out-of-range PID, `pidfd_open`/`poll` failures.
pub fn waitpid(pid: i64) -> anyhow::Result<()> {
    let raw = i32::try_from(pid).context("PID out of range")?;
    let p = Pid::from_raw(raw).ok_or_else(|| anyhow!("PID must be positive, got {pid}"))?;
    let fd = match pidfd_open(p, PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(Errno::SRCH) => {
            output::normal(format_args!("Process with PID {pid} not found."));
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    loop {
        match poll(&mut [PollFd::new(&fd, PollFlags::IN)], None) {
            Ok(_) => break,
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    output::normal(format_args!("Process with PID {pid} has ended."));
    Ok(())
}

/// `aux waitpid`: 0, or 1 after printing the error.
///
/// # Errors
/// Never.
pub fn run(pid: i64) -> anyhow::Result<u8> {
    Ok(match waitpid(pid) {
        Ok(()) => 0,
        Err(e) => {
            output::error(e);
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::capture;

    #[test]
    fn waitpid_returns_after_child_exits() {
        let mut child = std::process::Command::new("sleep")
            .arg("0.1")
            .spawn()
            .unwrap();
        let pid = i64::from(child.id());
        let (r, c) = capture(|| waitpid(pid));
        r.unwrap();
        assert_eq!(c.stdout, format!("Process with PID {pid} has ended.\n"));
        child.wait().unwrap();
    }

    #[test]
    fn waitpid_missing_pid_is_ok() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i64::from(child.id());
        child.wait().unwrap();
        let (r, c) = capture(|| waitpid(pid));
        r.unwrap();
        assert_eq!(c.stdout, format!("Process with PID {pid} not found.\n"));
    }

    #[test]
    fn waitpid_rejects_out_of_range_pid() {
        assert!(waitpid(0).is_err());
        assert!(waitpid(i64::from(i32::MAX) + 1).is_err());
    }
}
