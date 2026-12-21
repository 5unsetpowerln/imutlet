//! Reaching a vault on another machine with ssh, the way Zed does: the server binary
//! lives in the remote home directory under `.imutlet/server/`, named after its
//! version and a hash of its bytes; when it is missing and the remote machine has the
//! same OS and CPU as this one, the local binary is uploaded through ssh's stdin.
//! Then `ssh -T` starts it, and its stdin and stdout become the connection.
//!
//! What ssh asks (a password, a key's passphrase, whether to trust a host key) goes to
//! the askpass program given in the options; without one, ssh runs with BatchMode and
//! only keys, an agent and `~/.ssh/config` can authenticate.

use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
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
    /// The server binary to upload to a machine like this one. By default,
    /// `imutlet-server` next to the running executable.
    pub server_binary: Option<PathBuf>,
    /// Where servers for other machines are, as `imutlet-server-<rust target>` (see
    /// `server_target`). By default, the folder of the running executable.
    pub server_dir: Option<PathBuf>,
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

/// The Rust target to build a server for a machine with, from its `uname -sm`.
/// Linux servers are linked statically against musl, so that they run whatever C
/// library, and whatever version of it, the machine has.
pub fn server_target(platform: &str) -> Option<&'static str> {
    Some(match platform.trim() {
        "Linux x86_64" => "x86_64-unknown-linux-musl",
        "Linux aarch64" | "Linux arm64" => "aarch64-unknown-linux-musl",
        "Linux armv7l" => "armv7-unknown-linux-musleabihf",
        "Darwin arm64" => "aarch64-apple-darwin",
        "Darwin x86_64" => "x86_64-apple-darwin",
        "FreeBSD amd64" => "x86_64-unknown-freebsd",
        _ => return None,
    })
}

/// The server binaries that may run on a machine of `platform`, best first: the one
/// given for a machine like this one, one built for that platform, and the server this
/// app was built with (which needs the C library it was linked against).
fn server_candidates(platform: &str, options: &SshOptions, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let same = platform.trim() == local_platform();
    let dir = options.server_dir.as_deref().or(exe_dir);
    let mut candidates = Vec::new();
    if same && let Some(path) = &options.server_binary {
        candidates.push(path.clone());
    }
    if let (Some(dir), Some(target)) = (dir, server_target(platform)) {
        candidates.push(dir.join(format!("imutlet-server-{target}")));
    }
    if same && options.server_binary.is_none() && let Some(dir) = exe_dir {
        candidates.push(dir.join(format!("imutlet-server{}", std::env::consts::EXE_SUFFIX)));
    }
    candidates
}

/// What the remote machine says about a server at `path`: None when there is none,
/// otherwise whether it ran (its `--version`, or why it did not run).
fn probe(target: &SshTarget, options: &SshOptions, path: &str) -> Result<Option<std::result::Result<String, String>>> {
    // sh, not the login shell, which may be fish.
    let script = format!("test -x {path} || {{ echo absent; exit 0; }}; {path} --version 2>&1 || echo {CANNOT_RUN}");
    let answer = run(target, options, &format!("sh -c {}", shell_quote(&script)), None)?;
    let answer = answer.trim();
    Ok(if answer == "absent" {
        None
    } else if let Some(reason) = answer.strip_suffix(CANNOT_RUN) {
        Some(Err(reason.trim().to_string()))
    } else {
        Some(Ok(answer.to_string()))
    })
}

const CANNOT_RUN: &str = "imutlet-server-cannot-run";

/// Makes sure the remote machine has a server that runs there and returns its path.
fn ensure_server(target: &SshTarget, options: &SshOptions) -> Result<String> {
    let platform = run(target, options, "uname -sm", None)?.trim().to_string();
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let mut tried = Vec::new();
    for candidate in server_candidates(&platform, options, exe_dir.as_deref()) {
        let Ok(binary) = std::fs::read(&candidate) else {
            continue;
        };
        let path = format!(".imutlet/server/{}", server_name(&binary));
        let mut answer = probe(target, options, &path)?;
        if answer.is_none() {
            let install = format!(
                "mkdir -p .imutlet/server && cat > {path}.tmp && chmod 755 {path}.tmp && mv {path}.tmp {path}"
            );
            run(target, options, &install, Some(&binary))?;
            answer = probe(target, options, &path)?;
            // Servers uploaded before this one are no longer used by this app.
            let clean = format!("for f in .imutlet/server/imutlet-server-*; do [ \"$f\" = {path} ] || rm -f \"$f\"; done");
            run(target, options, &format!("sh -c {}", shell_quote(&clean)), None)?;
        }
        match answer {
            Some(Ok(_)) => return Ok(path),
            Some(Err(reason)) => tried.push(format!("{} does not run there: {reason}", candidate.display())),
            None => tried.push(format!("{} could not be uploaded", candidate.display())),
        }
    }
    // No binary of ours runs there: use one installed there by hand.
    let found = run(target, options, "command -v imutlet-server || true", None)?;
    let found = found.trim();
    if !found.is_empty() {
        return Ok(found.to_string());
    }
    let build = match server_target(&platform) {
        Some(rust_target) => format!(
            "build one with scripts/build-servers.sh {rust_target} and put imutlet-server-{rust_target} next to this app"
        ),
        None => "build imutlet-server there".to_string(),
    };
    tried.insert(0, format!("{} ({platform}) has no imutlet-server that runs", target.label()));
    Err(Error::Disconnected(format!("{}. To fix it, {build}, or install imutlet-server on its PATH", tried.join("; "))))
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
    fn maps_platforms_to_server_targets() {
        assert_eq!(server_target("Linux x86_64\n"), Some("x86_64-unknown-linux-musl"));
        assert_eq!(server_target("Linux aarch64"), Some("aarch64-unknown-linux-musl"));
        assert_eq!(server_target("Darwin arm64"), Some("aarch64-apple-darwin"));
        assert_eq!(server_target("Plan9 mips"), None);
    }

    #[test]
    fn orders_server_candidates() {
        let exe = Path::new("/app");
        let options = SshOptions::default();
        let other = server_candidates("Linux aarch64", &options, Some(exe));
        assert_eq!(other, [PathBuf::from("/app/imutlet-server-aarch64-unknown-linux-musl")]);

        let here = local_platform();
        let same = server_candidates(&here, &options, Some(exe));
        assert_eq!(same.last(), Some(&exe.join(format!("imutlet-server{}", std::env::consts::EXE_SUFFIX))));
        if let Some(target) = server_target(&here) {
            assert_eq!(same[0], exe.join(format!("imutlet-server-{target}")));
        }

        let given = SshOptions { server_binary: Some("/built/imutlet-server".into()), ..Default::default() };
        assert_eq!(server_candidates(&here, &given, Some(exe))[0], PathBuf::from("/built/imutlet-server"));
        assert!(!server_candidates("Linux aarch64", &given, Some(exe)).contains(&PathBuf::from("/built/imutlet-server")));
    }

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
