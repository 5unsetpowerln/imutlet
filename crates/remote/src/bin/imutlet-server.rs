//! The server a client starts on a remote host, over ssh, to work on a vault there.
//! It speaks the protocol of `imutlet_remote` on stdin and stdout and logs to stderr.
//!
//! Usage: `imutlet-server serve --root PATH` or `imutlet-server --version`.
//! A root starting with `~/` is taken relative to $HOME.

use std::env;
use std::io::{stdin, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use imutlet_remote::{LocalFs, serve};

fn expand_home(path: &str) -> PathBuf {
    let home = || env::var_os("HOME").map(PathBuf::from);
    match path.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(path)),
        Some(rest) if rest.starts_with('/') => home().map_or_else(|| PathBuf::from(path), |home| home.join(&rest[1..])),
        _ => PathBuf::from(path),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["--version"] => {
            println!("imutlet-server {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["serve", "--root", root] => {
            let fs = match LocalFs::new(expand_home(root)) {
                Ok(fs) => fs,
                Err(error) => {
                    eprintln!("imutlet-server: {error}");
                    return ExitCode::FAILURE;
                }
            };
            match serve(fs, stdin(), stdout()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("imutlet-server: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("usage: imutlet-server serve --root PATH | imutlet-server --version");
            ExitCode::from(2)
        }
    }
}
