//! Client side of the protocol, used by ZeroTivi (and by the demo example).

use std::{fmt, io, os::unix::net::UnixStream, path::Path, time::Duration};

use crate::{read_msg, write_msg, ErrCode, Msg, ProtoError, VERSION};

#[derive(Debug)]
pub enum ClientError {
    Io(io::Error),
    Proto(ProtoError),
    /// The service answered with an error: show the text, fall back on the built-in screen.
    Remote(ErrCode, String),
    /// The service answered something that is not OK or an error.
    Unexpected,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Proto(e) => write!(f, "{e}"),
            Self::Remote(c, t) => write!(f, "{c:?}: {t}"),
            Self::Unexpected => write!(f, "unexpected answer"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ProtoError> for ClientError {
    fn from(e: ProtoError) -> Self {
        Self::Proto(e)
    }
}

pub struct Client {
    stream: UnixStream,
}

impl Client {
    /// Connects and says hello. Fails fast (3 s) when the service does not answer.
    pub fn connect(socket: &Path, app: &str) -> Result<Self, ClientError> {
        let stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut c = Self { stream };
        c.call(&Msg::Hello { version: VERSION, name: app.into() })?;
        Ok(c)
    }

    fn call(&mut self, msg: &Msg) -> Result<(), ClientError> {
        write_msg(&mut self.stream, msg)?;
        match read_msg(&mut self.stream)? {
            Msg::Ok => Ok(()),
            Msg::Err { code, text } => Err(ClientError::Remote(code, text)),
            _ => Err(ClientError::Unexpected),
        }
    }

    /// Show the six colour bands. The first call powers the panel, which takes about a second.
    pub fn probe(&mut self) -> Result<(), ClientError> {
        self.stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        self.call(&Msg::Probe)
    }

    /// Send `rows` whole rows (RGB565 little endian) from panel row `y0`.
    pub fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ClientError> {
        self.stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        self.call(&Msg::Frame { y0, rows, data })
    }

    pub fn blank(&mut self) -> Result<(), ClientError> {
        self.call(&Msg::Blank)
    }

    /// Frees the panel (it goes to sleep and the 5 V is cut).
    pub fn bye(mut self) -> Result<(), ClientError> {
        self.call(&Msg::Bye)
    }
}
