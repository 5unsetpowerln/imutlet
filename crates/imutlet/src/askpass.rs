//! Answering what ssh asks (a password, a key's passphrase, whether to trust a host
//! key) in the app. ssh runs this same executable as its SSH_ASKPASS program, with the
//! question as its argument; finding `IMUTLET_ASKPASS` in its environment, the program
//! passes the question over a loopback connection to the app that started ssh, and
//! prints the answer given there. A loopback socket works alike on every OS; a token
//! per connection keeps other programs from asking in the app's name.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Mutex, OnceLock};

use futures::channel::{mpsc, oneshot};
use serde::{Deserialize, Serialize};

/// The variable that tells the program it runs for ssh: the app's address and the
/// token of the connection, separated by a space.
const ENV: &str = "IMUTLET_ASKPASS";

/// A question from ssh, waiting for the user's answer; `None` cancels.
pub struct Question {
    pub prompt: String,
    pub reply: oneshot::Sender<Option<String>>,
}

#[derive(Serialize, Deserialize)]
struct Asked {
    token: String,
    prompt: String,
}

#[derive(Serialize, Deserialize)]
struct Answered {
    answer: Option<String>,
}

struct Listener {
    address: SocketAddr,
    sessions: Mutex<HashMap<String, mpsc::UnboundedSender<Question>>>,
}

fn listener() -> Option<&'static Listener> {
    static LISTENER: OnceLock<Option<&'static Listener>> = OnceLock::new();
    *LISTENER.get_or_init(|| {
        let socket = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let listener: &'static Listener =
            Box::leak(Box::new(Listener { address: socket.local_addr().ok()?, sessions: Mutex::new(HashMap::new()) }));
        std::thread::spawn(move || {
            for stream in socket.incoming().flatten() {
                std::thread::spawn(move || serve(listener, stream));
            }
        });
        Some(listener)
    })
}

/// Passes one question to the window it is for, and its answer back.
fn serve(listener: &Listener, stream: TcpStream) -> Option<()> {
    let mut line = String::new();
    BufReader::new(stream.try_clone().ok()?).read_line(&mut line).ok()?;
    let asked: Asked = serde_json::from_str(&line).ok()?;
    let sender = listener.sessions.lock().ok()?.get(&asked.token).cloned()?;
    let (reply, answer) = oneshot::channel();
    sender.unbounded_send(Question { prompt: asked.prompt, reply }).ok()?;
    let answer = futures::executor::block_on(answer).ok().flatten();
    let mut stream = stream;
    writeln!(stream, "{}", serde_json::to_string(&Answered { answer }).ok()?).ok()
}

/// Questions for one window: while it lives, the ssh it starts asks there.
pub struct Session {
    token: String,
}

impl Session {
    /// What ssh is given to ask through this session.
    pub fn askpass(&self) -> Option<imutlet_remote::Askpass> {
        let program = std::env::current_exe().ok()?;
        let address = listener()?.address;
        Some(imutlet_remote::Askpass { program, env: vec![(ENV.to_string(), format!("{address} {}", self.token))] })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(listener) = listener()
            && let Ok(mut sessions) = listener.sessions.lock()
        {
            sessions.remove(&self.token);
        }
    }
}

/// Starts a session, and the questions that come to it.
pub fn session() -> Option<(Session, mpsc::UnboundedReceiver<Question>)> {
    let listener = listener()?;
    let mut token = String::new();
    for _ in 0..2 {
        // Each RandomState is keyed from the OS's random numbers.
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos()));
        token.push_str(&format!("{:016x}", hasher.finish()));
    }
    let (sender, receiver) = mpsc::unbounded();
    listener.sessions.lock().ok()?.insert(token.clone(), sender);
    Some((Session { token }, receiver))
}

/// When this process runs as ssh's askpass program, asks the app and prints the
/// answer; the exit code, 1 when the user cancelled or the app is gone.
pub fn run_if_asked() -> Option<i32> {
    let session = std::env::var(ENV).ok()?;
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let ask = || -> Option<String> {
        let (address, token) = session.split_once(' ')?;
        let mut stream = TcpStream::connect(address).ok()?;
        writeln!(stream, "{}", serde_json::to_string(&Asked { token: token.to_string(), prompt }).ok()?).ok()?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).ok()?;
        serde_json::from_str::<Answered>(&line).ok()?.answer
    };
    Some(match ask() {
        Some(answer) => {
            println!("{answer}");
            0
        }
        None => 1,
    })
}
