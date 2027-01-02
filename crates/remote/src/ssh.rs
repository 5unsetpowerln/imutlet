//! Reaching a vault on another machine with ssh, the way Zed does: the server binary
//! lives in the remote home directory under `.imutlet/server/`, named after its
//! version and a hash of its bytes; when it is missing and the remote machine has the
//! same OS and CPU as this one, the local binary is uploaded through ssh's stdin.
//! Then `ssh -T` starts it, and its stdin and stdout become the connection.
//!
//! What ssh asks (a password, a key's passphrase, whether to trust a host key) goes to
//! the askpass program given in the options; without one, ssh runs with BatchMode and
//! only keys, an agent and `~/.ssh/config` can authenticate.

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

/// A program that ssh runs to ask the user something, with the question as its
/// argument; it prints the answer, or exits with a failure to cancel.
#[derive(Clone, Debug)]
pub struct Askpass {
    pub program: PathBuf,
    /// More environment for ssh and so for the program.
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct SshOptions {
    /// Where ssh's questions go; with none, ssh may not ask anything.
    pub askpass: Option<Askpass>,
    /// More arguments for every ssh command, such as `-i KEY` or `-F CONFIG`.
    pub extra_args: Vec<String>,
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

fn ssh_command(target: &SshTarget, options: &SshOptions, remote_command: &str) -> Command {
    let mut command = Command::new("ssh");
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    command.args(&options.extra_args);
    match &options.askpass {
        Some(askpass) => {
            // Ask through the program even when there is a terminal to ask on.
            command.env("SSH_ASKPASS", &askpass.program).env("SSH_ASKPASS_REQUIRE", "force");
            command.envs(askpass.env.iter().map(|(name, value)| (name, value)));
            command.arg("-T");
        }
        None => {
            command.args(["-o", "BatchMode=yes", "-T"]);
        }
    }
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
    // Without an answer to three keep-alives ten seconds apart, ssh gives up and
    // ends, so a lost network is noticed instead of waiting on TCP. Options the
    // user gave come first and win.
    command.args(["-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3"]);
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

/// Finds imutlet on the remote machine: on its PATH, or where `cargo install` and
/// other installers put it, which the PATH of a non-interactive ssh session often
/// leaves out.
const FIND_IMUTLET: &str = "command -v imutlet || for f in \"$HOME/.cargo/bin/imutlet\" \"$HOME/.local/bin/imutlet\"; do if [ -x \"$f\" ]; then echo \"$f\"; break; fi; done";

/// The path of imutlet on the remote machine, which serves the vault there.
fn find_imutlet(target: &SshTarget, options: &SshOptions) -> Result<String> {
    // sh, not the login shell, which may be fish.
    let found = run(target, options, &format!("sh -c {}", shell_quote(FIND_IMUTLET)), None)?;
    match found.lines().map(str::trim).find(|line| !line.is_empty()) {
        Some(path) => Ok(path.to_string()),
        None => Err(Error::Disconnected(format!(
            "{} has no imutlet. Install imutlet there as here, on its PATH or in ~/.cargo/bin or ~/.local/bin: this app runs `imutlet --server` on it",
            target.label()
        ))),
    }
}

/// The home folder of the remote machine, as an absolute path.
pub fn home_dir(target: &SshTarget, options: &SshOptions) -> Result<String> {
    let home = run(target, options, &format!("sh -c {}", shell_quote("printf %s \"$HOME\"")), None)?;
    Ok(home.trim().to_string())
}

/// Connects to a vault over ssh, serving it with `imutlet --server` on the remote machine.
pub fn connect(target: &SshTarget, options: &SshOptions) -> Result<RemoteFs> {
    let imutlet = find_imutlet(target, options)?;
    let command = format!("{} --server {}", shell_quote(&imutlet), shell_quote(&target.path));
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
}
