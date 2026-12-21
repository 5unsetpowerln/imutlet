use std::path::PathBuf;

use imutlet_remote::{Fs, SshOptions, SshTarget, connect_ssh};

/// Edits a file in a vault over a real ssh connection. It needs an ssh server that
/// accepts a key without a prompt, so it runs only when asked:
///
/// IMUTLET_SSH_TEST=ssh://user@host:port/path IMUTLET_SSH_ARGS="-i KEY ..." \
///     cargo test -p imutlet_remote --test ssh -- --ignored
#[test]
#[ignore = "needs an ssh server; see the comment"]
fn edits_a_file_over_ssh() {
    let url = std::env::var("IMUTLET_SSH_TEST").expect("IMUTLET_SSH_TEST is not set");
    let target = SshTarget::parse(&url).expect("IMUTLET_SSH_TEST is not an ssh:// URL");
    let extra_args = std::env::var("IMUTLET_SSH_ARGS")
        .map(|args| args.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    let options = SshOptions {
        extra_args,
        server_binary: Some(PathBuf::from(env!("CARGO_BIN_EXE_imutlet-server"))),
        ..Default::default()
    };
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
