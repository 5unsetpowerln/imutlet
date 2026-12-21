//! Starting the app again apart from the terminal, for `--fork`.

use std::io;
use std::process::{Command, Stdio};

/// Runs this executable again with `args` in a process the terminal neither waits
/// for nor ends when it closes. Its output goes nowhere: a closed terminal would
/// fail its writes.
pub fn spawn_detached(args: &[String]) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    detach(&mut command);
    command.spawn().map(drop)
}

#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // A new session has no controlling terminal, so closing the terminal sends the
    // app no hangup, and the shell does not count it as one of its jobs.
    // SAFETY: setsid is async-signal-safe, the only kind of call allowed between
    // fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

#[cfg(not(any(unix, windows)))]
fn detach(_command: &mut Command) {}
