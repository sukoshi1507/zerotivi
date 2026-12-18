//! One step of a frame-path check on the external screen, held on screen until the process is stopped.
//!   ext_diag STEP [HOLD_SECONDS]      STEP is A..H, see `describe`
//! The service must be running (`zerotivi-ext`). Stopping this process frees the panel.
use std::{
    io::Write,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

use zerotivi_proto::{
    client::{Client, ClientError},
    H, W,
};

const GREY: u16 = 0x2104;

fn solid(px: u16) -> Vec<u8> {
    px.to_le_bytes().repeat(W * H)
}

fn with_bar(x: usize) -> Vec<u8> {
    let mut d = solid(GREY);
    for y in 0..H {
        for dx in 0..8 {
            let i = (y * W + x + dx) * 2;
            d[i..i + 2].copy_from_slice(&0xFFFFu16.to_le_bytes());
        }
    }
    d
}

fn describe(step: char) -> &'static str {
    match step {
        'A' => "six colour bands (probe)",
        'B' => "dark grey, whole screen",
        'C' => "white, whole screen",
        'D' => "red, whole screen",
        'E' => "dark grey with one white vertical bar at the left third, static",
        'F' => "the bar moving right slowly (3 images a second), looping",
        'G' => "the bar moving right as fast as possible, looping",
        'H' => "the same static bar as E, sent as 30 strips of 8 rows",
        _ => "unknown step",
    }
}

fn run(step: char, hold: Duration) -> Result<(), ClientError> {
    let socket = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default()).join("zerotivi-ext.sock");
    let mut c = Client::connect(&socket, "ext_diag")?;
    let full = |c: &mut Client, d: Vec<u8>| c.frame(0, H as u16, d);
    println!("STEP {step}: {}", describe(step));
    let _ = std::io::stdout().flush();
    let start = Instant::now();
    match step {
        'A' => c.probe()?,
        'B' => full(&mut c, solid(GREY))?,
        'C' => full(&mut c, solid(0xFFFF))?,
        'D' => full(&mut c, solid(0xF800))?,
        'E' => full(&mut c, with_bar(100))?,
        'F' => {
            let mut i = 0usize;
            while start.elapsed() < hold {
                full(&mut c, with_bar((i * 16) % (W - 8)))?;
                i += 1;
                sleep(Duration::from_millis(333));
            }
        }
        'G' => {
            let (mut n, mut last) = (0usize, 0usize);
            while start.elapsed() < hold {
                full(&mut c, with_bar((n * 6) % (W - 8)))?;
                n += 1;
                last = n;
            }
            println!("sent {last} frames in {:.0} s", start.elapsed().as_secs_f64());
        }
        'H' => {
            let bar = with_bar(100);
            for s in 0..30usize {
                let (a, b) = (s * 8 * W * 2, (s + 1) * 8 * W * 2);
                c.frame((s * 8) as u16, 8, bar[a..b].to_vec())?;
            }
        }
        _ => {
            eprintln!("unknown step {step}");
            std::process::exit(2);
        }
    }
    if let Some(left) = hold.checked_sub(start.elapsed()) {
        sleep(left);
    }
    c.bye()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let step = args.next().and_then(|s| s.chars().next()).unwrap_or('A').to_ascii_uppercase();
    let hold = Duration::from_secs(args.next().and_then(|s| s.parse().ok()).unwrap_or(120));
    if let Err(e) = run(step, hold) {
        eprintln!("ext_diag: {e}");
        std::process::exit(1);
    }
}
