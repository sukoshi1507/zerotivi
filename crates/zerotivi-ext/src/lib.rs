//! `zerotivi-ext`: owns the external screen (SPI, GPIO, 5 V rail) and shows what ZeroTivi sends over a socket.

pub mod hardware;
pub mod panel;
pub mod power;
pub mod session;
