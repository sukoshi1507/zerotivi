//! zerotivi-ext: owns the external screen and shows what ZeroTivi sends on a unix socket.
//!
//! Runs outside the Gh0st OS app sandbox (a sandboxed app cannot open spidev or the GPIO). When the last client
//! leaves, the panel goes to sleep, the lines are released and the 5 V is cut. The panel has no MISO line: the
//! service cannot tell whether a screen is plugged in, so it never claims to.

use std::{
    fs::{File, OpenOptions, TryLockError},
    io,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::sleep,
    time::{Duration, Instant},
};

use zerotivi_ext::{
    hardware::Real,
    session::{Hardware, Session},
};
use zerotivi_proto::{read_msg, write_msg, ErrCode, Msg, ProtoError};

const USAGE: &str = "usage: zerotivi-ext [--socket PATH] [--speed HZ] [--idle-exit SECONDS] [--probe] [--cycle COUNT OFF_MS]\n\
  --probe   show the six colour bands for 5 s and exit (no socket): hardware bring-up\n\
  --cycle   the same COUNT times, 3 s each, OFF_MS between two; with ZEROTIVI_MIN_OFF_MS=0 to test short pauses\n\
  --idle-exit  leave after this long without a client (default 10, 0 = never)";

struct Args {
    socket: PathBuf,
    speed: u32,
    idle_exit: u64,
    probe: bool,
    /// `--cycle COUNT OFF_MS`: show the bands COUNT times, 3 s each, leaving OFF_MS between two (finds the shortest safe pause).
    cycle: Option<(u32, u64)>,
}

fn default_socket() -> Result<PathBuf, String> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("zerotivi-ext.sock"))
        .ok_or_else(|| "XDG_RUNTIME_DIR is not set: give --socket PATH".to_string())
}

fn parse_args() -> Result<Args, String> {
    let (mut socket, mut speed, mut idle_exit, mut probe, mut cycle) = (None, 50_000_000u32, 10u64, false, None);
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--socket" => socket = Some(PathBuf::from(value("--socket")?)),
            "--speed" => speed = value("--speed")?.parse().map_err(|e| format!("--speed: {e}"))?,
            "--idle-exit" => idle_exit = value("--idle-exit")?.parse().map_err(|e| format!("--idle-exit: {e}"))?,
            "--probe" => probe = true,
            "--cycle" => {
                let count = value("--cycle")?.parse().map_err(|e| format!("--cycle COUNT: {e}"))?;
                let off = value("--cycle")?.parse().map_err(|e| format!("--cycle OFF_MS: {e}"))?;
                cycle = Some((count, off));
            }
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(Args {
        socket: match socket {
            Some(s) => s,
            None if probe || cycle.is_some() => PathBuf::new(),
            None => default_socket()?,
        },
        speed,
        idle_exit,
        probe,
        cycle,
    })
}

/// Exclusive lock next to the socket: two instances never run together.
fn lock(socket: &std::path::Path) -> io::Result<File> {
    let path = socket.with_extension("lock");
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(io::ErrorKind::AddrInUse, "another zerotivi-ext is running")),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Waits until the client has sent something (or closed), checking the stop flag every 200 ms.
/// Never reads: a timeout in the middle of a message would lose bytes. Returns false on close or stop.
fn wait_readable(stream: &UnixStream, stop: &AtomicBool) -> io::Result<bool> {
    let mut pfd = libc::pollfd { fd: stream.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(false);
        }
        // SAFETY: `pfd` is one valid pollfd and we pass a count of 1.
        let n = unsafe { libc::poll(&mut pfd, 1, 200) };
        match n {
            0 => {}
            n if n > 0 => {
                // POLLHUP with no POLLIN is a closed peer; the read below would just return 0 bytes.
                return Ok(pfd.revents & libc::POLLIN != 0);
            }
            _ => {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
}

fn serve_client<H: Hardware>(mut stream: UnixStream, session: &mut Session<H>, stop: &AtomicBool) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    while let Ok(true) = wait_readable(&stream, stop) {
        // The first byte is there: the rest of the message must follow promptly.
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let msg = match read_msg(&mut stream) {
            Ok(m) => m,
            Err(ProtoError::Io(_)) => break,
            Err(e) => {
                let _ = write_msg(&mut stream, &Msg::Err { code: ErrCode::BadRequest, text: e.to_string() });
                break;
            }
        };
        let (reply, keep) = session.handle(msg);
        if write_msg(&mut stream, &reply).is_err() || !keep {
            break;
        }
    }
    // Leaving for any reason (BYE, disconnect, error, SIGTERM) gives the port back.
    session.close();
}

fn run_probe(args: &Args) -> Result<(), String> {
    let mut session = Session::new(Real { speed_hz: args.speed });
    let hello = Msg::Hello { version: zerotivi_proto::VERSION, name: "probe".into() };
    session.handle(hello);
    let (reply, _) = session.handle(Msg::Probe);
    if let Msg::Err { code, text } = reply {
        return Err(format!("{code:?}: {text}"));
    }
    println!("six bands, top to bottom: red green blue yellow cyan white (5 s)");
    sleep(Duration::from_secs(5));
    session.close();
    Ok(())
}

fn run_cycles(args: &Args, count: u32, off_ms: u64) -> Result<(), String> {
    for i in 1..=count {
        let mut session = Session::new(Real { speed_hz: args.speed });
        session.handle(Msg::Hello { version: zerotivi_proto::VERSION, name: "cycle".into() });
        let (reply, _) = session.handle(Msg::Probe);
        if let Msg::Err { code, text } = reply {
            return Err(format!("cycle {i}: {code:?}: {text}"));
        }
        println!("cycle {i}/{count}: six bands shown for 3 s");
        sleep(Duration::from_secs(3));
        session.close();
        println!("cycle {i}/{count}: released, pause {off_ms} ms");
        sleep(Duration::from_millis(off_ms));
    }
    Ok(())
}

fn run(args: &Args, stop: &Arc<AtomicBool>) -> io::Result<()> {
    let _lock = lock(&args.socket)?;
    let _ = std::fs::remove_file(&args.socket); // a stale socket left by a crash (we hold the lock)
    let listener = UnixListener::bind(&args.socket)?;
    listener.set_nonblocking(true)?;
    let mut session = Session::new(Real { speed_hz: args.speed });
    let mut idle_since = Instant::now();
    eprintln!("zerotivi-ext: listening on {}", args.socket.display());
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                // One client at a time; blocking mode for the conversation.
                stream.set_nonblocking(false)?;
                serve_client(stream, &mut session, stop);
                idle_since = Instant::now();
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if args.idle_exit > 0 && idle_since.elapsed() >= Duration::from_secs(args.idle_exit) {
                    eprintln!("zerotivi-ext: no client for {} s, leaving", args.idle_exit);
                    break;
                }
                sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
    session.close();
    let _ = std::fs::remove_file(&args.socket);
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::from(2);
        }
    };
    if let Some((count, off_ms)) = args.cycle {
        return match run_cycles(&args, count, off_ms) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("zerotivi-ext: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if args.probe {
        return match run_probe(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("zerotivi-ext: {e}");
                ExitCode::FAILURE
            }
        };
    }
    // SIGTERM/SIGINT only raise a flag: every loop checks it, so we leave within a few hundred ms
    // (Gh0st OS kills a process that takes more than 3 s).
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        if let Err(e) = signal_hook::flag::register(sig, Arc::clone(&stop)) {
            eprintln!("zerotivi-ext: cannot handle signal {sig}: {e}");
            return ExitCode::FAILURE;
        }
    }
    match run(&args, &stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("zerotivi-ext: {e}");
            ExitCode::FAILURE
        }
    }
}
