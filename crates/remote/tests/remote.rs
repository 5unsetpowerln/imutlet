use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use imutlet_remote::{
    Client, Error, Fs, LocalFs, Message, RemoteFs, Request, Response, check_path, read_message, serve,
    write_message,
};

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
fn frames_round_trip() {
    let messages = [
        Message::Request { id: 7, request: Request::Write { path: "a.md".into(), bytes: vec![0, 255, 10], expected: Some(5) } },
        Message::Changed { paths: vec!["x/\u{65e5}\u{8a18}.md".into()] },
        Message::Response { id: 7, response: Response::Error(Error::NotFound("a.md".into())) },
    ];
    let mut buffer = Vec::new();
    for message in &messages {
        write_message(&mut buffer, message).unwrap();
    }
    let mut reader = buffer.as_slice();
    for message in &messages {
        assert_eq!(read_message(&mut reader).unwrap().as_ref(), Some(message));
    }
    assert_eq!(read_message(&mut reader).unwrap(), None);
}

#[test]
fn paths_must_stay_inside_the_vault() {
    for bad in ["../x", "/etc/passwd", "a/../b", "a//b", "a\\b", ".", "a/./b", "a/"] {
        assert!(check_path(bad).is_err(), "{bad:?} was accepted");
    }
    // "nikki/x.md" in Japanese
    for good in ["", "a", "a/b.md", "\u{65e5}\u{8a18}/x.md", ".imutlet/app.json"] {
        assert!(check_path(good).is_ok(), "{good:?} was refused");
    }
}

#[test]
fn local_fs_operations_and_conflicts() {
    let dir = TempDir::new("local");
    let fs = LocalFs::new(&dir.0).unwrap();
    let modified = fs.write("notes/a.md", b"# A\n", None).unwrap();
    assert_eq!(fs.read("notes/a.md").unwrap().bytes, b"# A\n");
    assert_eq!(fs.read("notes/a.md").unwrap().modified, modified);
    let root: Vec<(String, bool)> = fs.list("").unwrap().into_iter().map(|e| (e.name, e.is_dir)).collect();
    assert_eq!(root, [("notes".to_string(), true)]);
    assert_eq!(fs.list("notes").unwrap()[0].name, "a.md");

    let stale = modified - 1000;
    assert_eq!(
        fs.write("notes/a.md", b"other", Some(stale)),
        Err(Error::Conflict { path: "notes/a.md".into(), modified })
    );
    fs.write("notes/a.md", b"# A2\n", Some(modified)).unwrap();

    fs.rename("notes/a.md", "b.md").unwrap();
    assert_eq!(fs.stat("notes/a.md").unwrap(), None);
    assert!(fs.rename("b.md", "notes").is_err(), "renaming onto an existing folder must fail");
    fs.remove("b.md").unwrap();
    assert!(matches!(fs.read("b.md"), Err(Error::NotFound(_))));
    assert!(matches!(fs.read("../outside"), Err(Error::InvalidPath(_))));
}

#[test]
fn client_and_server_over_pipes() {
    let dir = TempDir::new("pipes");
    let (server_in, client_out) = std::io::pipe().unwrap();
    let (client_in, server_out) = std::io::pipe().unwrap();
    let local = LocalFs::new(&dir.0).unwrap();
    std::thread::spawn(move || serve(local, server_in, server_out));
    let remote = RemoteFs::new(Client::from_streams(client_in, client_out), "test").unwrap();
    assert!(remote.location().starts_with("test:"));

    let modified = remote.write("daily/today.md", "\u{65e5}\u{8a18}".as_bytes(), None).unwrap();
    assert_eq!(std::fs::read_to_string(dir.0.join("daily/today.md")).unwrap(), "\u{65e5}\u{8a18}");
    assert_eq!(remote.read("daily/today.md").unwrap().modified, modified);
    assert_eq!(remote.list("daily").unwrap()[0].name, "today.md");
    assert!(matches!(remote.read("missing.md"), Err(Error::NotFound(_))));
    assert!(matches!(remote.write("x.md", b"", Some(1)), Err(Error::Conflict { .. })));
}

#[test]
fn server_binary_as_a_child_process_reports_changes() {
    let dir = TempDir::new("child");
    std::fs::write(dir.0.join("existing.md"), "hello").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_imutlet-server"));
    command.args(["serve", "--root"]).arg(&dir.0);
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_imutlet-server"));
    command.args(["serve", "--root", "/nonexistent/imutlet/vault"]);
    let error = RemoteFs::new(Client::spawn(command).unwrap(), "child").err().unwrap();
    let Error::Disconnected(reason) = error else {
        panic!("expected a disconnection, got {error:?}");
    };
    assert!(reason.contains("does not exist") || reason.contains("No such file"), "{reason}");
}

#[test]
fn reading_a_watched_vault_is_not_a_change() {
    let dir = TempDir::new("watch-reads");
    std::fs::create_dir(dir.0.join("notes")).unwrap();
    std::fs::write(dir.0.join("notes/a.md"), "a").unwrap();
    let fs = LocalFs::new(&dir.0).unwrap();
    let (tx, rx) = mpsc::channel();
    fs.watch(Box::new(move |paths| tx.send(paths).unwrap())).unwrap();

    // Opening, reading and listing are reported by inotify as access events.
    fs.list("").unwrap();
    fs.list("notes").unwrap();
    fs.read("notes/a.md").unwrap();
    fs.stat("notes/a.md").unwrap();
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());

    std::fs::write(dir.0.join("notes/a.md"), "changed").unwrap();
    let paths = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(paths, ["notes/a.md"]);
}
