//! Reaching a vault on another machine with ssh, the way Zed does: the server binary
//! lives in the remote home directory under `.imutlet/server/`, named after its
//! version and a hash of its bytes; when it is missing and the remote machine has the
//! same OS and CPU as this one, the local binary is uploaded through ssh's stdin.
//! Then `ssh -T` starts it, and its stdin and stdout become the connection.
//!
//! ssh runs with BatchMode, so it never waits on a password prompt that a GUI cannot
//! show: keys (or an agent) and `~/.ssh/config` do the authentication.

use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::{Client, Error, RemoteFs, Result};

/// A vault on another machine: `ssh://[user@]host[:port]/path`. A path starting with
/// `/~/` is relative to the remote home directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTarget {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
}

impl SshTarget {
    pub fn parse(url: &str) -> Option<SshTarget> {
        let rest = url.strip_prefix("ssh://")?;
        let (authority, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, ""),
        };
        let (user, host_port) = match authority.rsplit_once('@') {
            Some((user, host_port)) => (Some(user.to_string()), host_port),
            None => (None, authority),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((host, port)) => (host, Some(port.parse().ok()?)),
            None => (host_port, None),
        };
        if host.is_empty() || user.as_deref() == Some("") {
            return None;
        }
        let path = match path {
            "" | "/" | "/~" => "~".to_string(),
            path if path.starts_with("/~/") => path[1..].to_string(),
            path => path.to_string(),
        };
        Some(SshTarget { user, host: host.to_string(), port, path })
    }

    /// What ssh is given as the destination.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// How the machine is named to the user.
    pub fn label(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.destination()),
            None => self.destination(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SshOptions {
    /// More arguments for every ssh command, such as `-i KEY` or `-F CONFIG`.
    pub extra_args: Vec<String>,
    /// The server binary to upload when the remote machine has none. By default,
    /// `imutlet-server` next to the running executable.
    pub server_binary: Option<PathBuf>,
}

/// Quotes a word for a POSIX shell.
pub fn shell_quote(word: &str) -> String {
    if !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./~=:,@%+".contains(&b)) {
        // `~` is only special at the start of a word; the server expands `~/` itself.
        if !word.starts_with('~') {
            return word.to_string();
        }
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// This machine as `uname -sm` prints it, to compare with the remote machine.
pub fn local_platform() -> String {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "freebsd" => "FreeBSD",
        other => other,
    };
    let arch = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "arm64",
        (_, arch) => arch,
    };
    format!("{os} {arch}")
}

fn ssh_command(target: &SshTarget, options: &SshOptions, remote_command: &str) -> Command {
    let mut command = Command::new("ssh");
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    command.args(&options.extra_args);
    command.args(["-o", "BatchMode=yes", "-T"]);
    // One authenticated connection is shared by the commands below. OpenSSH on
    // Windows has no ControlMaster. The socket goes in /tmp because macOS's
    // temporary directory is too long a path for a Unix socket.
    if cfg!(unix) {
        command.args([
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPath=/tmp/imutlet-ssh-%C",
            "-o",
            "ControlPersist=60",
        ]);
    }
    command.arg("--").arg(target.destination()).arg(remote_command);
    command
}

/// Runs one command on the remote machine and returns its stdout.
fn run(target: &SshTarget, options: &SshOptions, remote_command: &str, input: Option<&[u8]>) -> Result<String> {
    let mut command = ssh_command(target, options, remote_command);
    command
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| Error::Disconnected(format!("cannot run ssh: {error}")))?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("stdin is piped");
        stdin
            .write_all(input)
            .map_err(|error| Error::Disconnected(format!("sending to {} failed: {error}", target.label())))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| Error::Disconnected(format!("ssh failed: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Disconnected(format!(
            "ssh {} failed ({}): {}",
            target.label(),
            output.status,
            stderr.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The file name of a server binary: its version and a hash of its bytes, so a
/// rebuilt server never runs as a stale copy.
fn server_name(binary: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    hasher.write(binary);
    format!("imutlet-server-{}-{:016x}", env!("CARGO_PKG_VERSION"), hasher.finish())
}

/// Makes sure the remote machine has a server and returns the command that runs it.
fn ensure_server(target: &SshTarget, options: &SshOptions) -> Result<String> {
    let local = match &options.server_binary {
        Some(path) => Some(path.clone()),
        None => std::env::current_exe()
            .ok()
            .map(|exe| exe.with_file_name(format!("imutlet-server{}", std::env::consts::EXE_SUFFIX))),
    };
    let binary = local.as_ref().and_then(|path| std::fs::read(path).ok());
    if let Some(binary) = &binary {
        let path = format!(".imutlet/server/{}", server_name(binary));
        let probe = format!("test -x {path} && echo present; uname -sm");
        let answer = run(target, options, &probe, None)?;
        if answer.lines().next() == Some("present") {
            return Ok(path);
        }
        let platform = answer.lines().last().unwrap_or_default().trim().to_string();
        if platform == local_platform() {
            let install = format!(
                "mkdir -p .imutlet/server && cat > {path}.tmp && chmod 755 {path}.tmp && mv {path}.tmp {path}"
            );
            run(target, options, &install, Some(binary))?;
            return Ok(path);
        }
    }
    // No binary to upload for that machine: use one installed there by hand.
    let found = run(target, options, "command -v imutlet-server || true", None)?;
    let found = found.trim();
    if found.is_empty() {
        return Err(Error::Disconnected(format!(
            "{} has no imutlet-server, and this app cannot upload one for it. Build imutlet-server there and put it on PATH",
            target.label()
        )));
    }
    Ok(found.to_string())
}

/// Connects to a vault over ssh.
pub fn connect(target: &SshTarget, options: &SshOptions) -> Result<RemoteFs> {
    let server = ensure_server(target, options)?;
    let command = format!("{} serve --root {}", shell_quote(&server), shell_quote(&target.path));
    let client = Client::spawn(ssh_command(target, options, &command))?;
    RemoteFs::new(client, &target.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_targets() {
        assert_eq!(
            SshTarget::parse("ssh://me@box:2222/home/me/notes"),
            Some(SshTarget { user: Some("me".into()), host: "box".into(), port: Some(2222), path: "/home/me/notes".into() })
        );
        let home = SshTarget::parse("ssh://box/~/vault").unwrap();
        assert_eq!((home.user, home.port, home.path.as_str()), (None, None, "~/vault"));
        assert_eq!(SshTarget::parse("ssh://box").unwrap().path, "~");
        assert_eq!(SshTarget::parse("ssh://me@box:22/x").unwrap().label(), "me@box:22");
        assert_eq!(SshTarget::parse("/local/path"), None);
        assert_eq!(SshTarget::parse("ssh://box:notaport/x"), None);
        assert_eq!(SshTarget::parse("ssh:///x"), None);
    }

    #[test]
    fn quotes_for_the_remote_shell() {
        assert_eq!(shell_quote("/home/me/notes"), "/home/me/notes");
        assert_eq!(shell_quote("~/my notes"), "'~/my notes'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn names_the_local_platform_like_uname() {
        let platform = local_platform();
        assert_eq!(platform.split(' ').count(), 2, "{platform}");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(platform, "Linux x86_64");
        }
    }

    #[test]
    fn server_names_change_with_the_binary() {
        assert_ne!(server_name(b"one"), server_name(b"two"));
        assert_eq!(server_name(b"one"), server_name(b"one"));
    }
}
