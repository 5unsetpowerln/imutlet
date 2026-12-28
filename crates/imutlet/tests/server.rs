//! imutlet started as a server, `imutlet --server ROOT`, as an imutlet on another
//! machine starts it over ssh.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use imutlet_remote::{Client, Error, Fs, RemoteFs, SshOptions, SshTarget, connect_ssh};

/// A fresh directory under the system's temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("imutlet-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn imutlet_as_a_server_reports_changes() {
    let dir = TempDir::new("child");
    std::fs::write(dir.0.join("existing.md"), "hello").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_imutlet"));
    command.arg("--server").arg(&dir.0);
    let remote = RemoteFs::new(Client::spawn(command).unwrap(), "child").unwrap();
    assert_eq!(remote.read("existing.md").unwrap().bytes, b"hello");

    let (sender, receiver) = mpsc::channel();
    let sender = std::sync::Mutex::new(sender);
    remote.watch(Box::new(move |paths| {
        let _ = sender.lock().unwrap().send(paths);
    }))
    .unwrap();
    std::fs::write(dir.0.join("changed.md"), "new").unwrap();
    let changed = (0..50)
        .filter_map(|_| receiver.recv_timeout(Duration::from_millis(100)).ok())
        .any(|paths| paths.iter().any(|path| path == "changed.md"));
    assert!(changed, "no change notification for changed.md");
}


#[test]
fn a_server_that_cannot_start_explains_why() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_imutlet"));
    command.args(["--server", "/nonexistent/imutlet/vault"]);
    let error = RemoteFs::new(Client::spawn(command).unwrap(), "child").err().unwrap();
    let Error::Disconnected(reason) = error else {
        panic!("expected a disconnection, got {error:?}");
    };
    assert!(reason.contains("does not exist") || reason.contains("No such file"), "{reason}");
}

/// Edits a file in a vault over a real ssh connection. It needs an ssh server that
/// accepts a key without a prompt, with this build of imutlet on its PATH or in
/// ~/.cargo/bin or ~/.local/bin, so it runs only when asked:
///
/// IMUTLET_SSH_TEST=ssh://user@host:port/path IMUTLET_SSH_ARGS="-i KEY ..." \
///     cargo test -p imutlet --test server -- --ignored
#[test]
#[ignore = "needs an ssh server; see the comment"]
fn edits_a_file_over_ssh() {
    let url = std::env::var("IMUTLET_SSH_TEST").expect("IMUTLET_SSH_TEST is not set");
    let target = SshTarget::parse(&url).expect("IMUTLET_SSH_TEST is not an ssh:// URL");
    let extra_args = std::env::var("IMUTLET_SSH_ARGS")
        .map(|args| args.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let options = SshOptions { extra_args, ..Default::default() };
    let fs = connect_ssh(&target, &options).unwrap();
    assert!(fs.location().starts_with(&target.label()), "{}", fs.location());

    let name = format!("imutlet-ssh-test-{}.md", std::process::id());
    let modified = fs.write(&name, "over ssh \u{65e5}\u{672c}".as_bytes(), None).unwrap();
    let file = fs.read(&name).unwrap();
    assert_eq!(file.bytes, "over ssh \u{65e5}\u{672c}".as_bytes());
    assert_eq!(file.modified, modified);
    assert!(fs.list("").unwrap().iter().any(|entry| entry.name == name));
    fs.remove(&name).unwrap();
    assert_eq!(fs.stat(&name).unwrap(), None);
}
