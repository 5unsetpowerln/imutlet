use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use notify::{EventKind, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileData {
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
    pub modified: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Error {
    NotFound(String),
    /// The file is not the one that was read: its modification time is `modified`
    /// (0 when it no longer exists).
    Conflict { path: String, modified: i64 },
    InvalidPath(String),
    Io(String),
    /// The connection to the server is gone, with what is known about why.
    Disconnected(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(path) => write!(f, "{path} does not exist"),
            Error::Conflict { path, .. } => write!(f, "{path} changed since it was read"),
            Error::InvalidPath(path) => write!(f, "{path:?} is not a path inside the vault"),
            Error::Io(message) => write!(f, "{message}"),
            Error::Disconnected(reason) => write!(f, "disconnected: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Receives the vault-relative paths that changed.
pub type ChangeHandler = Box<dyn Fn(Vec<String>) + Send + Sync>;

/// Receives why the connection to a vault was lost.
pub type DisconnectHandler = Box<dyn FnOnce(String) + Send>;

/// The files of a vault. Paths are relative to the vault and separated by '/';
/// the empty path is the vault itself.
pub trait Fs: Send + Sync {
    /// Where the vault is, to show to the user.
    fn location(&self) -> String;
    fn list(&self, path: &str) -> Result<Vec<Entry>>;
    fn stat(&self, path: &str) -> Result<Option<Entry>>;
    fn read(&self, path: &str) -> Result<FileData>;
    /// Writes a file, creating missing directories, and returns its new modification
    /// time. With `expected`, the write is refused with `Conflict` unless the file is
    /// still the one with that modification time.
    fn write(&self, path: &str, bytes: &[u8], expected: Option<i64>) -> Result<i64>;
    fn create_dir(&self, path: &str) -> Result<()>;
    /// Renames a file or directory; refused if the target exists.
    fn rename(&self, from: &str, to: &str) -> Result<()>;
    fn remove(&self, path: &str) -> Result<()>;
    /// Starts reporting changes made to the vault by anyone, until dropped.
    fn watch(&self, handler: ChangeHandler) -> Result<()>;
    /// Calls `handler` once when the connection to the vault is lost, with why, or
    /// at once if it already has been. A vault on this machine is never lost.
    fn on_disconnect(&self, handler: DisconnectHandler) {
        drop(handler);
    }
}

/// Checks that a path stays inside the vault: no absolute paths, no `.` or `..`,
/// no empty parts and no backslashes, so it means the same on every OS.
pub fn check_path(path: &str) -> Result<()> {
    if path.is_empty() {
        return Ok(());
    }
    let valid = !path.contains(['\\', '\0'])
        && path.split('/').all(|part| {
            let mut components = Path::new(part).components();
            matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
        });
    if valid { Ok(()) } else { Err(Error::InvalidPath(path.to_string())) }
}

pub(crate) fn millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_millis() as i64)
}

fn io_error(path: &str, error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::NotFound(path.to_string())
    } else {
        Error::Io(format!("{path}: {error}"))
    }
}

/// The suffix of the temporary file a write goes through, so a crash never leaves a
/// half-written note. Change notifications leave these files out.
const TEMP_SUFFIX: &str = ".imutlet-tmp";

/// A vault on this machine.
pub struct LocalFs {
    root: PathBuf,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

impl LocalFs {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let shown = root.as_ref().display().to_string();
        let root = root.as_ref().canonicalize().map_err(|error| io_error(&shown, error))?;
        if !root.is_dir() {
            return Err(Error::Io(format!("{shown} is not a directory")));
        }
        Ok(Self { root, watcher: Mutex::new(None) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve(&self, path: &str) -> Result<PathBuf> {
        check_path(path)?;
        let mut resolved = self.root.clone();
        if !path.is_empty() {
            resolved.extend(path.split('/'));
        }
        Ok(resolved)
    }

    fn entry(name: String, metadata: &std::fs::Metadata) -> Entry {
        Entry {
            name,
            is_dir: metadata.is_dir(),
            size: metadata.len(),
            modified: metadata.modified().map_or(0, millis),
        }
    }
}

impl Fs for LocalFs {
    fn location(&self) -> String {
        self.root.display().to_string()
    }

    fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let directory = self.resolve(path)?;
        let mut entries = Vec::new();
        for item in std::fs::read_dir(&directory).map_err(|error| io_error(path, error))? {
            let item = item.map_err(|error| io_error(path, error))?;
            let name = item.file_name().to_string_lossy().into_owned();
            if name.ends_with(TEMP_SUFFIX) {
                continue;
            }
            // Follows symlinks, so a linked folder lists as a folder.
            if let Ok(metadata) = std::fs::metadata(item.path()) {
                entries.push(Self::entry(name, &metadata));
            }
        }
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        Ok(entries)
    }

    fn stat(&self, path: &str) -> Result<Option<Entry>> {
        let resolved = self.resolve(path)?;
        match std::fs::metadata(&resolved) {
            Ok(metadata) => {
                let name = path.rsplit('/').next().unwrap_or_default().to_string();
                Ok(Some(Self::entry(name, &metadata)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(path, error)),
        }
    }

    fn read(&self, path: &str) -> Result<FileData> {
        let resolved = self.resolve(path)?;
        let bytes = std::fs::read(&resolved).map_err(|error| io_error(path, error))?;
        let modified = std::fs::metadata(&resolved).and_then(|m| m.modified()).map_or(0, millis);
        Ok(FileData { bytes, modified })
    }

    fn write(&self, path: &str, bytes: &[u8], expected: Option<i64>) -> Result<i64> {
        let resolved = self.resolve(path)?;
        if path.is_empty() {
            return Err(Error::InvalidPath(path.to_string()));
        }
        if let Some(expected) = expected {
            let current = std::fs::metadata(&resolved).and_then(|m| m.modified()).map_or(0, millis);
            if current != expected {
                return Err(Error::Conflict { path: path.to_string(), modified: current });
            }
        }
        if let Some(parent) = resolved.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(path, error))?;
        }
        let mut temp = resolved.clone().into_os_string();
        temp.push(TEMP_SUFFIX);
        std::fs::write(&temp, bytes).map_err(|error| io_error(path, error))?;
        std::fs::rename(&temp, &resolved).map_err(|error| io_error(path, error))?;
        Ok(std::fs::metadata(&resolved).and_then(|m| m.modified()).map_or(0, millis))
    }

    fn create_dir(&self, path: &str) -> Result<()> {
        let resolved = self.resolve(path)?;
        std::fs::create_dir_all(resolved).map_err(|error| io_error(path, error))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        let source = self.resolve(from)?;
        let target = self.resolve(to)?;
        if from.is_empty() || to.is_empty() {
            return Err(Error::InvalidPath(String::new()));
        }
        if target.exists() {
            return Err(Error::Io(format!("{to} already exists")));
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(to, error))?;
        }
        std::fs::rename(source, target).map_err(|error| io_error(from, error))
    }

    fn remove(&self, path: &str) -> Result<()> {
        let resolved = self.resolve(path)?;
        if path.is_empty() {
            return Err(Error::InvalidPath(String::new()));
        }
        let result = if resolved.is_dir() {
            std::fs::remove_dir_all(&resolved)
        } else {
            std::fs::remove_file(&resolved)
        };
        result.map_err(|error| io_error(path, error))
    }

    fn watch(&self, handler: ChangeHandler) -> Result<()> {
        let root = self.root.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else {
                return;
            };
            // inotify also reports opening, reading and listing, including the reads
            // a client makes in answer to a notice, which would then never stop.
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            let paths: Vec<String> = event
                .paths
                .iter()
                .filter_map(|path| path.strip_prefix(&root).ok())
                .map(|relative| {
                    relative
                        .components()
                        .map(|component| component.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .filter(|path| !path.ends_with(TEMP_SUFFIX) && !path.starts_with(".git/") && path != ".git")
                .collect();
            if !paths.is_empty() {
                handler(paths);
            }
        })
        .map_err(|error| Error::Io(format!("cannot watch the vault: {error}")))?;
        watcher
            .watch(&self.root, RecursiveMode::Recursive)
            .map_err(|error| Error::Io(format!("cannot watch the vault: {error}")))?;
        *self.watcher.lock().unwrap() = Some(watcher);
        Ok(())
    }
}
