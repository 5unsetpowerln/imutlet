//! The files of a vault, wherever the vault is.
//!
//! `Fs` is what the app sees: vault-relative paths, separated by '/', on any OS.
//! `LocalFs` keeps them on this machine. For a vault on another machine, a small
//! server (the `imutlet-server` binary, without any GUI) runs there next to the files
//! and speaks length-prefixed MessagePack over its stdin and stdout, which ssh
//! carries; `RemoteFs` is the client side. File contents only ever reach the client's
//! memory: nothing of a remote vault is written to the local disk.

mod client;
mod fs;
mod proto;
mod server;
mod ssh;

pub use client::{Client, RemoteFs};
pub use ssh::{Askpass, SshOptions, SshTarget, connect as connect_ssh, home_dir as remote_home, shell_quote};
pub use fs::{ChangeHandler, DisconnectHandler, Entry, Error, FileData, Fs, LocalFs, Result, check_path};
pub use proto::{Message, Request, Response, read_message, write_message};
pub use server::{serve, serve_root};

/// Bumped whenever the messages change, so a client and a server of different
/// versions refuse each other instead of misreading.
pub const PROTOCOL_VERSION: u32 = 1;
