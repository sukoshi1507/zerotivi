//! Bring-up tool: shows the test pattern on the external screen, then a scrolling bar, through `zerotivi-ext`.
//!   cargo run -p zerotivi-proto --example ext_demo -- [SOCKET]
use std::{
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

use zerotivi_proto::{client::Client, H, W};

fn main() {
    let socket = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default()).join("zerotivi-ext.sock"));
    if let Err(e) = run(&socket) {
        eprintln!("ext_demo: {e}");
        std::process::exit(1);
    }
}

fn run(socket: &std::path::Path) -> Result<(), zerotivi_proto::client::ClientError> {
    let mut c = Client::connect(socket, "ext_demo")?;
    c.probe()?;
    println!("test pattern shown: six bands, red green blue yellow cyan white, top to bottom");
    sleep(Duration::from_secs(4));
    // A white bar crossing a dark grey screen: tearing and speed show at once.
    let bar = 8usize;
    let (mut frames, start) = (0u32, Instant::now());
    while start.elapsed() < Duration::from_secs(10) {
        let x = (frames as usize * 6) % (W - bar);
        let mut data = vec![0u8; W * H * 2];
        for px in data.as_chunks_mut::<2>().0.iter_mut() {
            px.copy_from_slice(&0x2104u16.to_le_bytes());
        }
        for y in 0..H {
            for dx in 0..bar {
                let i = (y * W + x + dx) * 2;
                data[i..i + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
            }
        }
        c.frame(0, H as u16, data)?;
        frames += 1;
    }
    println!("{frames} full frames in 10 s: {:.1} fps", f64::from(frames) / 10.0);
    c.bye()
}
