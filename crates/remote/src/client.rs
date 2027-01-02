use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::{
    ChangeHandler, DisconnectHandler, Entry, Error, FileData, Fs, Message, PROTOCOL_VERSION, Request, Response,
    Result, read_message, write_message,
};

/// How long a request waits for its response before the connection is given up on.
const TIMEOUT: Duration = Duration::from_secs(120);
/// How much of the server's (or ssh's) stderr is kept to explain a failure.
const STDERR_KEPT: usize = 4096;
/// How long the end of a connection waits for the last of the stderr of the process
/// it talked to, which says why it ended.
const STDERR_WAIT: Duration = Duration::from_millis(500);

#[derive(Default)]
struct State {
    pending: HashMap<u64, mpsc::Sender<Response>>,
    /// Why the connection ended, once it has, with what the process wrote to stderr.
    closed: Option<String>,
    /// Who is told when the connection ends.
    on_disconnect: Option<DisconnectHandler>,
}

/// A reason a connection failed, with what the process on the other end wrote to
/// its stderr.
fn explain(reason: &str, stderr: &str) -> String {
    let stderr = stderr.trim();
    if stderr.is_empty() { reason.to_string() } else { format!("{reason}\n{stderr}") }
}

/// One connection to a server. Requests may be made from any thread; each blocks
/// until its response arrives, matched by id, so several can be in flight.
pub struct Client {
    writer: Mutex<Box<dyn Write + Send>>,
    state: Arc<Mutex<State>>,
    next_id: AtomicU64,
    on_change: Arc<Mutex<Option<ChangeHandler>>>,
    stderr: Arc<Mutex<String>>,
    /// Whether the stderr of the process is still being read.
    stderr_open: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
}

impl Client {
    /// Starts a server process (directly, or through ssh) and talks to it over its
    /// stdin and stdout. Its stderr is kept to explain failures.
    pub fn spawn(mut command: Command) -> Result<Client> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command
            .spawn()
            .map_err(|error| Error::Disconnected(format!("cannot start {:?}: {error}", command.get_program())))?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let client = Client::from_streams(stdout, stdin);
        let kept = client.stderr.clone();
        let open = client.stderr_open.clone();
        open.store(true, Ordering::Release);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                let mut kept = kept.lock().unwrap();
                kept.push_str(&line);
                kept.push('\n');
                if kept.len() > STDERR_KEPT {
                    let cut = kept.len() - STDERR_KEPT;
                    let cut = (cut..kept.len()).find(|&i| kept.is_char_boundary(i)).unwrap_or(kept.len());
                    kept.drain(..cut);
                }
            }
            open.store(false, Ordering::Release);
        });
        *client.child.lock().unwrap() = Some(child);
        Ok(client)
    }

    pub fn from_streams(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Client {
        let state = Arc::new(Mutex::new(State::default()));
        let on_change: Arc<Mutex<Option<ChangeHandler>>> = Arc::new(Mutex::new(None));
        let stderr = Arc::new(Mutex::new(String::new()));
        let stderr_open = Arc::new(AtomicBool::new(false));
        let reader_state = state.clone();
        let reader_on_change = on_change.clone();
        let reader_stderr = stderr.clone();
        let reader_stderr_open = stderr_open.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(reader);
            let reason = loop {
                match read_message(&mut reader) {
                    Ok(Some(Message::Response { id, response })) => {
                        let sender = reader_state.lock().unwrap().pending.remove(&id);
                        if let Some(sender) = sender {
                            let _ = sender.send(response);
                        }
                    }
                    Ok(Some(Message::Changed { paths })) => {
                        if let Some(handler) = reader_on_change.lock().unwrap().as_ref() {
                            handler(paths);
                        }
                    }
                    Ok(Some(Message::Request { .. })) => {}
                    Ok(None) => break "the server closed the connection".to_string(),
                    Err(error) => break format!("reading from the server failed: {error}"),
                }
            };
            // A process that ended has usually just said why on its stderr.
            let waited = Instant::now();
            while reader_stderr_open.load(Ordering::Acquire) && waited.elapsed() < STDERR_WAIT {
                thread::sleep(Duration::from_millis(20));
            }
            let reason = explain(&reason, &reader_stderr.lock().unwrap());
            let mut state = reader_state.lock().unwrap();
            state.closed = Some(reason.clone());
            // Dropping the senders wakes every waiting request.
            state.pending.clear();
            let handler = state.on_disconnect.take();
            drop(state);
            if let Some(handler) = handler {
                handler(reason);
            }
        });
        Client {
            writer: Mutex::new(Box::new(writer)),
            state,
            next_id: AtomicU64::new(1),
            on_change,
            stderr,
            stderr_open,
            child: Mutex::new(None),
        }
    }

    fn disconnected(&self, reason: String) -> Error {
        Error::Disconnected(explain(&reason, &self.stderr.lock().unwrap()))
    }

    /// Calls `handler` once when the connection ends, with why, or at once if it
    /// already has.
    pub fn on_disconnect(&self, handler: DisconnectHandler) {
        let mut state = self.state.lock().unwrap();
        match state.closed.clone() {
            Some(reason) => {
                drop(state);
                handler(reason);
            }
            None => state.on_disconnect = Some(handler),
        }
    }

    pub fn request(&self, request: Request) -> Result<Response> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        {
            let mut state = self.state.lock().unwrap();
            if let Some(reason) = state.closed.clone() {
                return Err(Error::Disconnected(reason));
            }
            state.pending.insert(id, sender);
        }
        let written = write_message(&mut *self.writer.lock().unwrap(), &Message::Request { id, request });
        if let Err(error) = written {
            self.state.lock().unwrap().pending.remove(&id);
            return Err(self.disconnected(format!("writing to the server failed: {error}")));
        }
        match receiver.recv_timeout(TIMEOUT) {
            Ok(Response::Error(error)) => Err(error),
            Ok(response) => Ok(response),
            Err(_) => {
                match self.state.lock().unwrap().closed.clone() {
                    Some(reason) => Err(Error::Disconnected(reason)),
                    None => Err(self.disconnected("the server did not answer in time".to_string())),
                }
            }
        }
    }

    pub fn set_change_handler(&self, handler: ChangeHandler) {
        *self.on_change.lock().unwrap() = Some(handler);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A vault on another machine, reached through a `Client`.
pub struct RemoteFs {
    client: Client,
    location: String,
}

impl RemoteFs {
    /// Greets the server and checks that it speaks the same protocol. `label` names
    /// the machine (such as `user@host`) in the location shown to the user.
    pub fn new(client: Client, label: &str) -> Result<Self> {
        match client.request(Request::Hello { protocol: PROTOCOL_VERSION })? {
            Response::Hello { protocol, location } if protocol == PROTOCOL_VERSION => Ok(Self {
                client,
                location: format!("{label}:{location}"),
            }),
            Response::Hello { protocol, .. } => Err(Error::Disconnected(format!(
                "the server speaks protocol {protocol}, and this app speaks {PROTOCOL_VERSION}"
            ))),
            other => Err(unexpected(other)),
        }
    }
}

fn unexpected(response: Response) -> Error {
    Error::Io(format!("unexpected response from the server: {response:?}"))
}

impl Fs for RemoteFs {
    fn location(&self) -> String {
        self.location.clone()
    }

    fn list(&self, path: &str) -> Result<Vec<Entry>> {
        match self.client.request(Request::List { path: path.to_string() })? {
            Response::Entries(entries) => Ok(entries),
            other => Err(unexpected(other)),
        }
    }

    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        match self.client.request(Request::Stat { path: path.to_string() })? {
            Response::Stat(entry) => Ok(entry),
            other => Err(unexpected(other)),
        }
    }

    fn read(&self, path: &str) -> Result<FileData> {
        match self.client.request(Request::Read { path: path.to_string() })? {
            Response::File(file) => Ok(file),
            other => Err(unexpected(other)),
        }
    }

    fn write(&self, path: &str, bytes: &[u8], expected: Option<i64>) -> Result<i64> {
        let request = Request::Write { path: path.to_string(), bytes: bytes.to_vec(), expected };
        match self.client.request(request)? {
            Response::Written { modified } => Ok(modified),
            other => Err(unexpected(other)),
        }
    }

    fn create_dir(&self, path: &str) -> Result<()> {
        match self.client.request(Request::CreateDir { path: path.to_string() })? {
            Response::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        match self.client.request(Request::Rename { from: from.to_string(), to: to.to_string() })? {
            Response::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    fn remove(&self, path: &str) -> Result<()> {
        match self.client.request(Request::Remove { path: path.to_string() })? {
            Response::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    fn watch(&self, handler: ChangeHandler) -> Result<()> {
        self.client.set_change_handler(handler);
        match self.client.request(Request::Watch)? {
            Response::Done => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    fn on_disconnect(&self, handler: DisconnectHandler) {
        self.client.on_disconnect(handler);
    }
}
