use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::{Fs, LocalFs, Message, PROTOCOL_VERSION, Request, Response, read_message, write_message};

type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// Serves the vault at `root` on stdin and stdout until the client goes away: what
/// `imutlet --server ROOT` does on the remote machine. A root starting with `~/` is
/// taken relative to $HOME, as the client sends it unexpanded.
pub fn serve_root(root: &str) -> Result<(), String> {
    let fs = LocalFs::new(expand_home(root)).map_err(|error| error.to_string())?;
    serve(fs, io::stdin(), io::stdout()).map_err(|error| error.to_string())
}

fn expand_home(path: &str) -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    match path.strip_prefix('~') {
        Some("") => home().unwrap_or_else(|| PathBuf::from(path)),
        Some(rest) if rest.starts_with('/') => home().map_or_else(|| PathBuf::from(path), |home| home.join(&rest[1..])),
        _ => PathBuf::from(path),
    }
}

/// Serves a vault to one client until its input ends. Each request is handled on a
/// thread of its own, so a large read does not hold up a listing; responses carry
/// the id of their request.
pub fn serve(fs: LocalFs, input: impl Read, output: impl Write + Send + 'static) -> io::Result<()> {
    let fs = Arc::new(fs);
    let output: Output = Arc::new(Mutex::new(Box::new(BufWriter::new(output))));
    let mut input = BufReader::new(input);
    while let Some(message) = read_message(&mut input)? {
        let Message::Request { id, request } = message else {
            continue;
        };
        let fs = fs.clone();
        let output = output.clone();
        thread::spawn(move || {
            let response = handle(&fs, request, &output);
            let mut writer = output.lock().unwrap();
            // A client that went away is noticed by the read loop.
            let _ = write_message(&mut *writer, &Message::Response { id, response });
        });
    }
    Ok(())
}

fn handle(fs: &LocalFs, request: Request, output: &Output) -> Response {
    let result = match request {
        Request::Hello { .. } => Ok(Response::Hello {
            protocol: PROTOCOL_VERSION,
            location: fs.location(),
        }),
        Request::List { path } => fs.list(&path).map(Response::Entries),
        Request::Stat { path } => fs.stat(&path).map(Response::Stat),
        Request::Read { path } => fs.read(&path).map(Response::File),
        Request::Write { path, bytes, expected } => fs
            .write(&path, &bytes, expected)
            .map(|modified| Response::Written { modified }),
        Request::CreateDir { path } => fs.create_dir(&path).map(|()| Response::Done),
        Request::Rename { from, to } => fs.rename(&from, &to).map(|()| Response::Done),
        Request::Remove { path } => fs.remove(&path).map(|()| Response::Done),
        Request::Watch => {
            let output = output.clone();
            fs.watch(Box::new(move |paths| {
                let mut writer = output.lock().unwrap();
                let _ = write_message(&mut *writer, &Message::Changed { paths });
            }))
            .map(|()| Response::Done)
        }
    };
    result.unwrap_or_else(Response::Error)
}
