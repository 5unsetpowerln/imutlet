use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use crate::{Entry, Error, FileData};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Hello { protocol: u32 },
    List { path: String },
    Stat { path: String },
    Read { path: String },
    Write {
        path: String,
        #[serde(with = "serde_bytes")]
        bytes: Vec<u8>,
        expected: Option<i64>,
    },
    CreateDir { path: String },
    Rename { from: String, to: String },
    Remove { path: String },
    /// Start sending `Message::Changed` for changes in the vault.
    Watch,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Hello { protocol: u32, location: String },
    Entries(Vec<Entry>),
    Stat(Option<Entry>),
    File(FileData),
    Written { modified: i64 },
    Done,
    Error(Error),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Message {
    Request { id: u64, request: Request },
    Response { id: u64, response: Response },
    /// Sent by the server without a request: these vault paths changed.
    Changed { paths: Vec<String> },
}

/// Frames larger than this are refused as corrupt rather than allocated.
const MAX_FRAME: usize = 1 << 30;

/// Writes one frame: the length of the body as a little-endian u32, then the body
/// in MessagePack, and flushes.
pub fn write_message(writer: &mut impl Write, message: &Message) -> io::Result<()> {
    let body = rmp_serde::to_vec_named(message).map_err(io::Error::other)?;
    let length = u32::try_from(body.len()).map_err(|_| io::Error::other("message too large"))?;
    writer.write_all(&length.to_le_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one frame. A stream that ends before a frame starts gives `None`.
pub fn read_message(reader: &mut impl Read) -> io::Result<Option<Message>> {
    let mut length = [0u8; 4];
    match reader.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a frame of {length} bytes")));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    rmp_serde::from_slice(&body)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
