//! Protocol between ZeroTivi (sandboxed app) and `zerotivi-ext` (service that owns the external panel).
//!
//! A message is `u8 type, u32 payload length (little endian), payload`. See SPEC.md section 14.
//! The service never says whether a screen is plugged in: the panel has no MISO line, so it cannot know.

use std::{
    fmt,
    io::{self, Read, Write},
};

pub mod client;

pub const VERSION: u16 = 1;
pub const W: usize = 320;
pub const H: usize = 240;
/// Largest payload: a whole frame plus its `y0`/`rows` header.
pub const MAX_PAYLOAD: usize = 4 + W * H * 2;

const T_HELLO: u8 = 1;
const T_PROBE: u8 = 2;
const T_FRAME: u8 = 3;
const T_BLANK: u8 = 4;
const T_BYE: u8 = 5;
const T_OK: u8 = 0x80;
const T_ERR: u8 = 0x81;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrCode {
    /// Another program (ScreenExpansionKit, another client) has the panel.
    Busy = 1,
    /// SPI, GPIO or 5 V rail failed.
    Hardware = 2,
    BadRequest = 3,
    Version = 4,
}

impl ErrCode {
    fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Busy,
            2 => Self::Hardware,
            3 => Self::BadRequest,
            4 => Self::Version,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Hello {
        version: u16,
        name: String,
    },
    /// Show the six colour bands (the decisive test from the hardware notes).
    Probe,
    /// `rows` whole rows from panel row `y0`, RGB565 little endian (as in a Linux framebuffer).
    Frame {
        y0: u16,
        rows: u16,
        data: Vec<u8>,
    },
    Blank,
    Bye,
    Ok,
    Err {
        code: ErrCode,
        text: String,
    },
}

#[derive(Debug)]
pub enum ProtoError {
    Io(io::Error),
    UnknownType(u8),
    TooLong(usize),
    BadPayload(&'static str),
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::UnknownType(t) => write!(f, "unknown message type {t}"),
            Self::TooLong(n) => write!(f, "payload of {n} bytes is too long"),
            Self::BadPayload(why) => write!(f, "bad payload: {why}"),
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<io::Error> for ProtoError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn parts(msg: &Msg) -> (u8, Vec<u8>) {
    match msg {
        Msg::Hello { version, name } => {
            let mut p = version.to_le_bytes().to_vec();
            p.extend_from_slice(name.as_bytes());
            (T_HELLO, p)
        }
        Msg::Probe => (T_PROBE, vec![]),
        Msg::Frame { y0, rows, data } => {
            let mut p = Vec::with_capacity(4 + data.len());
            p.extend_from_slice(&y0.to_le_bytes());
            p.extend_from_slice(&rows.to_le_bytes());
            p.extend_from_slice(data);
            (T_FRAME, p)
        }
        Msg::Blank => (T_BLANK, vec![]),
        Msg::Bye => (T_BYE, vec![]),
        Msg::Ok => (T_OK, vec![]),
        Msg::Err { code, text } => {
            let mut p = vec![*code as u8];
            p.extend_from_slice(text.as_bytes());
            (T_ERR, p)
        }
    }
}

pub fn encode(msg: &Msg) -> Vec<u8> {
    let (t, p) = parts(msg);
    let mut out = Vec::with_capacity(5 + p.len());
    out.push(t);
    out.extend_from_slice(&(p.len() as u32).to_le_bytes());
    out.extend_from_slice(&p);
    out
}

pub fn write_msg<W: Write>(w: &mut W, msg: &Msg) -> io::Result<()> {
    w.write_all(&encode(msg))?;
    w.flush()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn decode(t: u8, p: &[u8]) -> Result<Msg, ProtoError> {
    let empty = |m: Msg| {
        if p.is_empty() {
            Ok(m)
        } else {
            Err(ProtoError::BadPayload("unexpected payload"))
        }
    };
    match t {
        T_HELLO => {
            if p.len() < 2 {
                return Err(ProtoError::BadPayload("hello too short"));
            }
            Ok(Msg::Hello { version: u16::from_le_bytes([p[0], p[1]]), name: text(&p[2..]) })
        }
        T_PROBE => empty(Msg::Probe),
        T_BLANK => empty(Msg::Blank),
        T_BYE => empty(Msg::Bye),
        T_OK => empty(Msg::Ok),
        T_FRAME => {
            if p.len() < 4 {
                return Err(ProtoError::BadPayload("frame too short"));
            }
            let (y0, rows) = (u16::from_le_bytes([p[0], p[1]]), u16::from_le_bytes([p[2], p[3]]));
            let data = &p[4..];
            if rows == 0 || y0 as usize + rows as usize > H {
                return Err(ProtoError::BadPayload("rows outside the panel"));
            }
            if data.len() != rows as usize * W * 2 {
                return Err(ProtoError::BadPayload("frame size does not match rows"));
            }
            Ok(Msg::Frame { y0, rows, data: data.to_vec() })
        }
        T_ERR => {
            let code = p.first().and_then(|&c| ErrCode::from_u8(c)).ok_or(ProtoError::BadPayload("bad error code"))?;
            Ok(Msg::Err { code, text: text(&p[1..]) })
        }
        other => Err(ProtoError::UnknownType(other)),
    }
}

pub fn read_msg<R: Read>(r: &mut R) -> Result<Msg, ProtoError> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(ProtoError::TooLong(len));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    decode(head[0], &payload)
}

/// Framebuffer order (little endian) to what the panel wants (big endian): swap each pair of bytes.
pub fn swap_to_big_endian(le: &[u8]) -> Vec<u8> {
    le.as_chunks::<2>().0.iter().flat_map(|p| [p[1], p[0]]).collect()
}

const BANDS: [u16; 6] = [0xF800, 0x07E0, 0x001F, 0xFFE0, 0x07FF, 0xFFFF];

/// The test picture: six horizontal bands (red, green, blue, yellow, cyan, white), full panel, RGB565 little endian.
/// A wrong geometry or colour order shows at once: cut bands, wrapped rows, inverted colours.
pub fn test_pattern() -> Vec<u8> {
    let band_h = H / BANDS.len();
    let mut out = Vec::with_capacity(W * H * 2);
    for y in 0..H {
        let px = BANDS[(y / band_h).min(BANDS.len() - 1)].to_le_bytes();
        for _ in 0..W {
            out.extend_from_slice(&px);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(m: &Msg) {
        let bytes = encode(m);
        assert_eq!(&read_msg(&mut &bytes[..]).unwrap(), m);
    }

    #[test]
    fn every_message_survives_a_round_trip() {
        roundtrip(&Msg::Hello { version: VERSION, name: "zerotivi".into() });
        roundtrip(&Msg::Probe);
        roundtrip(&Msg::Blank);
        roundtrip(&Msg::Bye);
        roundtrip(&Msg::Ok);
        roundtrip(&Msg::Err { code: ErrCode::Busy, text: "ScreenExpansionKit est actif".into() });
        roundtrip(&Msg::Frame { y0: 10, rows: 2, data: vec![7; 2 * W * 2] });
    }

    #[test]
    fn a_full_frame_fits_the_limit() {
        let m = Msg::Frame { y0: 0, rows: H as u16, data: vec![0; W * H * 2] };
        assert_eq!(encode(&m).len(), 5 + MAX_PAYLOAD);
        roundtrip(&m);
    }

    #[test]
    fn bad_frames_are_refused() {
        let outside = encode(&Msg::Frame { y0: 239, rows: 2, data: vec![0; 2 * W * 2] });
        assert!(matches!(read_msg(&mut &outside[..]), Err(ProtoError::BadPayload(_))));
        let wrong_size = encode(&Msg::Frame { y0: 0, rows: 2, data: vec![0; W * 2] });
        assert!(matches!(read_msg(&mut &wrong_size[..]), Err(ProtoError::BadPayload(_))));
        let zero = encode(&Msg::Frame { y0: 0, rows: 0, data: vec![] });
        assert!(matches!(read_msg(&mut &zero[..]), Err(ProtoError::BadPayload(_))));
    }

    #[test]
    fn unknown_types_and_huge_lengths_are_refused() {
        assert!(matches!(read_msg(&mut &[99u8, 0, 0, 0, 0][..]), Err(ProtoError::UnknownType(99))));
        let mut huge = vec![T_FRAME];
        huge.extend_from_slice(&(MAX_PAYLOAD as u32 + 1).to_le_bytes());
        assert!(matches!(read_msg(&mut &huge[..]), Err(ProtoError::TooLong(_))));
    }

    #[test]
    fn a_truncated_message_is_an_io_error() {
        let bytes = encode(&Msg::Probe);
        assert!(matches!(read_msg(&mut &bytes[..3]), Err(ProtoError::Io(_))));
    }

    #[test]
    fn colours_are_swapped_to_big_endian() {
        assert_eq!(swap_to_big_endian(&[0x1F, 0x00, 0x00, 0xF8]), [0x00, 0x1F, 0xF8, 0x00]);
    }

    #[test]
    fn the_test_pattern_is_six_bands_of_a_full_panel() {
        let p = test_pattern();
        assert_eq!(p.len(), W * H * 2);
        let px = |y: usize| u16::from_le_bytes([p[y * W * 2], p[y * W * 2 + 1]]);
        assert_eq!(px(0), 0xF800);
        assert_eq!(px(40), 0x07E0);
        assert_eq!(px(80), 0x001F);
        assert_eq!(px(239), 0xFFFF);
    }
}
