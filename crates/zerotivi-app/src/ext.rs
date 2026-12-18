// SPDX-License-Identifier: MIT
//! The switch to the external screen of the display kit.
//!
//! The panel has no MISO line: nothing can tell whether a screen is plugged in. So the switch starts from the built-in
//! screen, shows test bands on the external one and asks the user whether they see them (answer or 10 s timeout: back to
//! the built-in screen). The built-in screen keeps drawing the whole time. Any failure falls back to it with a short message.
//!
//! Two ways to reach the panel, the same code behind both (`zerotivi_ext::session`):
//! - **direct** (the default): the app opens the SPI, the GPIO lines and the 5 V rail itself. The Gh0st OS sandbox leaves
//!   them to the user's groups (`spi`, `gpio`), so this works with the app's Isolation on. The panel is initialised on the
//!   first picture, which takes about a second.
//! - **service** (`ZEROTIVI_EXT_MODE=service`): the `zerotivi-ext` service owns the panel and the app talks to it on a socket.
//!   The app starts it through a systemd user unit it writes itself, which only works outside the sandbox (it refuses
//!   `systemctl --user` and keeps user units read-only).

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

use zerotivi_ext::hardware::{self, Real};
use zerotivi_ext::session::Session;
use zerotivi_proto::client::{Client, ClientError};
use zerotivi_proto::{ErrCode, Msg, H as EXT_H, VERSION, W as EXT_W};
use zerotivi_ui::i18n::Str;
use zerotivi_ui::screens::Status;

pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10);
pub const NOTICE_TIME: Duration = Duration::from_secs(4);
/// How long the main loop waits for the worker to close the panel when the app leaves.
const SHUTDOWN_WAIT: Duration = Duration::from_millis(2500);
/// The built-in screen is 320x170: centred on the 320x240 panel, as ScreenExpansionKit does (35 black rows above and below).
const SRC_H: usize = 170;
const TOP: usize = (EXT_H - SRC_H) / 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtError {
    /// Another program owns the panel (ScreenExpansionKit's mirror, another client).
    Busy(String),
    Other(String),
}

/// One open conversation with the service.
pub trait Link {
    fn probe(&mut self) -> Result<(), ExtError>;
    fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ExtError>;
    /// Blank the panel and say goodbye (the service then puts it to sleep and cuts the 5 V). Best effort.
    fn close(self: Box<Self>);
}

pub trait Connect: Send {
    fn connect(&mut self) -> Result<Box<dyn Link>, ExtError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The built-in screen only.
    Off,
    /// The panel is being powered and initialised; the built-in screen keeps drawing.
    Starting,
    /// The test bands are on the external screen, waiting for the user's answer.
    Confirming,
    /// The picture is also sent to the external screen.
    On,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Unavailable,
    Busy,
    Lost,
    Back,
}

enum Cmd {
    Open { generation: u64, probe: bool },
    Frame { generation: u64, y0: u16, rows: u16, data: Vec<u8> },
    Close,
    Shutdown,
}

enum Ev {
    Confirm { generation: u64 },
    On { generation: u64 },
    Failed { generation: u64, error: ExtError },
    FrameDone { generation: u64, result: Result<(), ExtError> },
}

struct Worker {
    tx: Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

struct Picture {
    data: Vec<u8>,
    full: bool,
}

pub struct Ext {
    worker: Option<Worker>,
    ev_rx: Receiver<Ev>,
    wake_rx: Option<OwnedFd>,
    phase: Phase,
    since: Instant,
    confirmed: bool,
    notice: Option<(Notice, Instant)>,
    /// The next picture goes as a whole 320x240 frame (with the black bars).
    full: bool,
    generation: u64,
    frame_in_flight: bool,
    /// One slot only, replaced by the latest picture while a frame is in flight.
    pending: Option<Picture>,
}

fn wake_pair() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: the array has room for two descriptors; pipe2 initialises both on success.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
        return None;
    }
    // SAFETY: both descriptors were just created and are owned by the returned values.
    Some(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn emit(tx: &Sender<Ev>, wake: &Option<OwnedFd>, ev: Ev) {
    if tx.send(ev).is_ok() {
        if let Some(fd) = wake {
            let byte = 1u8;
            // SAFETY: one valid byte in scope, non-blocking write to our own pipe; a full pipe is already readable.
            let _ = unsafe { libc::write(fd.as_raw_fd(), std::ptr::from_ref(&byte).cast(), 1) };
        }
    }
}

fn spawn_worker(mut connect: Box<dyn Connect>, rx: Receiver<Cmd>, ev_tx: Sender<Ev>, wake: Option<OwnedFd>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("zerotivi-ext-panel".into())
        .spawn(move || {
            let mut link: Option<Box<dyn Link>> = None;
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Open { generation, probe } => match connect.connect() {
                        Ok(mut l) => {
                            if probe {
                                match l.probe() {
                                    Ok(()) => {
                                        link = Some(l);
                                        emit(&ev_tx, &wake, Ev::Confirm { generation });
                                    }
                                    Err(e) => {
                                        l.close();
                                        emit(&ev_tx, &wake, Ev::Failed { generation, error: e });
                                    }
                                }
                            } else {
                                link = Some(l);
                                emit(&ev_tx, &wake, Ev::On { generation });
                            }
                        }
                        Err(e) => emit(&ev_tx, &wake, Ev::Failed { generation, error: e }),
                    },
                    Cmd::Frame { generation, y0, rows, data } => {
                        let result = match link.as_mut() {
                            Some(l) => l.frame(y0, rows, data),
                            None => Err(ExtError::Other("no external screen link".into())),
                        };
                        if result.is_err() {
                            if let Some(l) = link.take() {
                                l.close();
                            }
                        }
                        emit(&ev_tx, &wake, Ev::FrameDone { generation, result });
                    }
                    Cmd::Close => {
                        if let Some(l) = link.take() {
                            l.close();
                        }
                    }
                    Cmd::Shutdown => {
                        if let Some(l) = link.take() {
                            l.close();
                        }
                        break;
                    }
                }
            }
            if let Some(l) = link.take() {
                l.close();
            }
        })
        .expect("cannot spawn the external screen worker")
}

fn join_bounded(handle: JoinHandle<()>, limit: Duration) {
    let started = Instant::now();
    while !handle.is_finished() {
        if started.elapsed() >= limit {
            return;
        }
        sleep(Duration::from_millis(5));
    }
    let _ = handle.join();
}

impl Ext {
    pub fn new(connect: Box<dyn Connect>, confirmed: bool, now: Instant) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let (wake_rx, wake_tx) = match wake_pair() {
            Some((rx, tx)) => (Some(rx), Some(tx)),
            None => (None, None),
        };
        let join = spawn_worker(connect, cmd_rx, ev_tx, wake_tx);
        Self {
            worker: Some(Worker { tx: cmd_tx, join: Some(join) }),
            ev_rx,
            wake_rx,
            phase: Phase::Off,
            since: now,
            confirmed,
            notice: None,
            full: true,
            generation: 0,
            frame_in_flight: false,
            pending: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The user has already seen the picture on this kit once.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// File descriptor the main loop can poll to wake as soon as the worker answers.
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// True while an answer from the worker is awaited (start, probe or a frame).
    pub fn busy(&self) -> bool {
        self.phase == Phase::Starting || self.frame_in_flight || self.pending.is_some()
    }

    fn send_cmd(&self, cmd: Cmd) -> bool {
        self.worker.as_ref().is_some_and(|w| w.tx.send(cmd).is_ok())
    }

    /// Connects (starting the service if needed). Without a previous confirmation, shows the test bands and waits for the answer.
    pub fn start(&mut self, now: Instant) {
        if self.phase != Phase::Off {
            return;
        }
        self.notice = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.phase = Phase::Starting;
        self.since = now;
        self.full = true;
        self.frame_in_flight = false;
        self.pending = None;
        hardware::clear_interrupt();
        if !self.send_cmd(Cmd::Open { generation, probe: !self.confirmed }) {
            self.fail(&ExtError::Other("the external screen worker stopped".into()), now);
        }
    }

    fn fail(&mut self, e: &ExtError, now: Instant) {
        eprintln!("zerotivi: external screen: {e:?}");
        let notice = if matches!(e, ExtError::Busy(_)) { Notice::Busy } else { Notice::Unavailable };
        self.phase = Phase::Off;
        self.frame_in_flight = false;
        self.pending = None;
        self.notice = Some((notice, now));
    }

    fn lost(&mut self, e: &ExtError, now: Instant) {
        eprintln!("zerotivi: external screen lost: {e:?}");
        self.stop(Some(Notice::Lost), now);
    }

    /// Back to the built-in screen only. The service puts the panel to sleep and cuts the 5 V.
    pub fn stop(&mut self, notice: Option<Notice>, now: Instant) {
        self.generation = self.generation.wrapping_add(1);
        self.frame_in_flight = false;
        self.pending = None;
        let _ = self.send_cmd(Cmd::Close);
        self.phase = Phase::Off;
        self.notice = notice.map(|n| (n, now));
    }

    pub fn toggle(&mut self, now: Instant) {
        match self.phase {
            Phase::Off => self.start(now),
            Phase::Starting | Phase::Confirming | Phase::On => self.stop(Some(Notice::Back), now),
        }
    }

    /// The user's answer to "do you see the picture?". Ignored outside the confirmation.
    pub fn answer(&mut self, yes: bool, now: Instant) {
        if self.phase != Phase::Confirming {
            return;
        }
        if yes {
            self.confirmed = true;
            self.phase = Phase::On;
            self.full = true;
        } else {
            self.stop(Some(Notice::Back), now);
        }
    }

    fn handle_event(&mut self, ev: Ev, now: Instant) -> bool {
        match ev {
            Ev::Confirm { generation } if generation == self.generation && self.phase == Phase::Starting => {
                self.phase = Phase::Confirming;
                self.since = now;
                true
            }
            Ev::On { generation } if generation == self.generation && self.phase == Phase::Starting => {
                self.phase = Phase::On;
                self.full = true;
                true
            }
            Ev::Failed { generation, error } if generation == self.generation && self.phase == Phase::Starting => {
                self.fail(&error, now);
                true
            }
            Ev::FrameDone { generation, result } if generation == self.generation => {
                if self.phase != Phase::On {
                    return false;
                }
                match result {
                    Ok(()) => {
                        self.frame_in_flight = false;
                        if let Some(pic) = self.pending.take() {
                            if let Err(e) = self.send_frame(pic.data, pic.full) {
                                self.lost(&e, now);
                                return true;
                            }
                        }
                        false
                    }
                    Err(e) => {
                        self.lost(&e, now);
                        true
                    }
                }
            }
            _ => false,
        }
    }

    fn drain_events(&mut self, now: Instant) -> bool {
        if let Some(fd) = &self.wake_rx {
            let mut buf = [0u8; 64];
            loop {
                // SAFETY: the buffer is valid for its length and the descriptor is ours, non-blocking.
                let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    break;
                }
            }
        }
        let mut changed = false;
        while let Ok(ev) = self.ev_rx.try_recv() {
            if self.handle_event(ev, now) {
                changed = true;
            }
        }
        changed
    }

    /// Time passes: worker answers are processed, the confirmation times out, a message fades. True when the screen changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = self.drain_events(now);
        if self.phase == Phase::Confirming && now.saturating_duration_since(self.since) >= CONFIRM_TIMEOUT {
            self.stop(Some(Notice::Back), now);
            changed = true;
        }
        if let Some((_, at)) = self.notice {
            if now.saturating_duration_since(at) >= NOTICE_TIME {
                self.notice = None;
                changed = true;
            }
        }
        changed
    }

    /// How long until [`Ext::tick`] has something to do, if it has.
    pub fn deadline(&self, now: Instant) -> Option<Duration> {
        let confirm = (self.phase == Phase::Confirming).then(|| CONFIRM_TIMEOUT.saturating_sub(now.saturating_duration_since(self.since)));
        let notice = self.notice.map(|(_, at)| NOTICE_TIME.saturating_sub(now.saturating_duration_since(at)));
        match (confirm, notice) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The next picture is sent whole (after a pause, or when the panel may have lost its content).
    pub fn invalidate(&mut self) {
        self.full = true;
    }

    fn send_frame(&mut self, data: Vec<u8>, full: bool) -> Result<(), ExtError> {
        let (y0, rows, data) = if full {
            let mut whole = vec![0u8; EXT_W * EXT_H * 2];
            let start = TOP * EXT_W * 2;
            let end = start + data.len();
            if end > whole.len() {
                return Err(ExtError::Other("picture larger than the panel".into()));
            }
            whole[start..end].copy_from_slice(&data);
            (0u16, EXT_H as u16, whole)
        } else {
            (TOP as u16, SRC_H as u16, data)
        };
        if self.send_cmd(Cmd::Frame { generation: self.generation, y0, rows, data }) {
            self.frame_in_flight = true;
            Ok(())
        } else {
            Err(ExtError::Other("the external screen worker stopped".into()))
        }
    }

    /// Sends the 320x170 picture (RGB565 little endian) to the external screen when it is on. At most one frame is in flight
    /// and one latest picture waits behind it; older waiting pictures are dropped.
    pub fn present(&mut self, picture: &[u8], now: Instant) {
        if self.phase != Phase::On {
            return;
        }
        let full = self.pending.take().is_some_and(|p| p.full) || self.full;
        self.full = false;
        if self.frame_in_flight {
            self.pending = Some(Picture { data: picture.to_vec(), full });
        } else if let Err(e) = self.send_frame(picture.to_vec(), full) {
            self.lost(&e, now);
        }
    }

    fn shutdown_worker(&mut self) {
        let Some(worker) = self.worker.take() else { return };
        hardware::interrupt_acquire();
        let Worker { tx, mut join } = worker;
        let _ = tx.send(Cmd::Shutdown);
        drop(tx);
        if let Some(handle) = join.take() {
            join_bounded(handle, SHUTDOWN_WAIT);
        }
    }

    /// Frees the panel without a message (the app is leaving).
    pub fn shutdown(&mut self) {
        self.phase = Phase::Off;
        self.pending = None;
        self.frame_in_flight = false;
        self.notice = None;
        self.generation = self.generation.wrapping_add(1);
        self.shutdown_worker();
    }

    /// What the home screen should say about it.
    pub fn status(&self) -> Status {
        if self.phase == Phase::Confirming {
            return Status::Confirm;
        }
        if self.phase == Phase::Starting {
            return Status::Starting;
        }
        match self.notice {
            Some((n, _)) => Status::Notice(match n {
                Notice::Unavailable => Str::NoticeUnavailable,
                Notice::Busy => Str::NoticeBusy,
                Notice::Lost => Str::NoticeLost,
                Notice::Back => Str::NoticeBack,
            }),
            None if self.phase == Phase::On => Status::ExternalOn,
            None => Status::None,
        }
    }
}

impl Drop for Ext {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

// ---- the real service -------------------------------------------------------------------------------------------

pub const UNIT: &str = "zerotivi-ext.service";
const DEFAULT_BIN: &str = "/usr/bin/zerotivi-ext";

/// The unit the app writes into the user's systemd directory. No `[Install]`: the service runs on demand and leaves by
/// itself ten seconds after its last client.
pub fn unit_text(bin: &str) -> String {
    format!(
        "[Unit]\nDescription=ZeroTivi: drive the external SPI screen\n\n[Service]\nType=simple\nExecStart={bin} --idle-exit 10\nRestart=no\n"
    )
}

/// `~/.config/systemd/user` (or under `$XDG_CONFIG_HOME`).
pub fn user_unit_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("systemd/user"))
}

/// Writes the unit unless a file is already there (a manual install is left alone). True when written.
pub fn write_unit_if_missing(dir: &Path, bin: &str) -> io::Result<bool> {
    let file = dir.join(UNIT);
    if file.exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(dir)?;
    std::fs::write(file, unit_text(bin))?;
    Ok(true)
}

/// Runs `systemctl --user <args>`; a trait so that the logic is tested without systemd.
pub trait Runner: Send {
    /// Ok when the command succeeded; Err with what it printed (or why it could not run) when not.
    fn run(&self, args: &[&str]) -> Result<(), String>;
}

pub struct Systemctl;

impl Runner for Systemctl {
    fn run(&self, args: &[&str]) -> Result<(), String> {
        let out = Command::new("systemctl").arg("--user").args(args).output().map_err(|e| format!("cannot run systemctl: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&out.stderr);
        Err(format!("systemctl --user {} failed ({}): {}", args.join(" "), out.status, text.trim()))
    }
}

fn map(e: ClientError) -> ExtError {
    match e {
        ClientError::Remote(ErrCode::Busy, text) => ExtError::Busy(text),
        other => ExtError::Other(other.to_string()),
    }
}

/// The panel driven in this process: the service's own session logic, called directly instead of through a socket.
struct DirectLink(Session<Real>);

impl DirectLink {
    fn ask(&mut self, msg: Msg) -> Result<(), ExtError> {
        match self.0.handle(msg).0 {
            Msg::Ok => Ok(()),
            Msg::Err { code: ErrCode::Busy, text } => Err(ExtError::Busy(text)),
            Msg::Err { text, .. } => Err(ExtError::Other(text)),
            other => Err(ExtError::Other(format!("unexpected answer {other:?}"))),
        }
    }
}

impl Link for DirectLink {
    fn probe(&mut self) -> Result<(), ExtError> {
        self.ask(Msg::Probe)
    }

    fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ExtError> {
        self.ask(Msg::Frame { y0, rows, data })
    }

    fn close(self: Box<Self>) {
        let mut s = self.0;
        let _ = s.handle(Msg::Blank);
        let _ = s.handle(Msg::Bye); // puts the panel to sleep, frees the lines, cuts the 5 V
    }
}

/// Drives the panel from this process. Nothing is opened until the first picture: failures show up there.
pub struct DirectConnect;

impl Connect for DirectConnect {
    fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
        let mut link = DirectLink(Session::new(Real { speed_hz: 50_000_000 }));
        link.ask(Msg::Hello { version: VERSION, name: "zerotivi".into() })?;
        Ok(Box::new(link))
    }
}

struct SocketLink(Client);

impl Link for SocketLink {
    fn probe(&mut self) -> Result<(), ExtError> {
        self.0.probe().map_err(map)
    }

    fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ExtError> {
        self.0.frame(y0, rows, data).map_err(map)
    }

    fn close(self: Box<Self>) {
        let mut c = self.0;
        let _ = c.blank();
        let _ = c.bye();
    }
}

/// Stands in when the socket path is unknown: every attempt fails with a message.
pub struct Unavailable;

impl Connect for Unavailable {
    fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
        Err(ExtError::Other("no external screen service".into()))
    }
}

pub struct SocketConnect<R: Runner> {
    socket: PathBuf,
    bin: String,
    runner: R,
    /// How long to wait for a service that systemd has just started.
    wait: Duration,
}

impl SocketConnect<Systemctl> {
    /// The socket in `$XDG_RUNTIME_DIR`; the service binary from `$ZEROTIVI_EXT_BIN` (for tests on a device) or `/usr/bin`.
    pub fn from_env() -> Result<Self, ExtError> {
        let dir =
            std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).ok_or_else(|| ExtError::Other("no XDG_RUNTIME_DIR".into()))?;
        let bin = std::env::var("ZEROTIVI_EXT_BIN").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| DEFAULT_BIN.into());
        Ok(Self { socket: PathBuf::from(dir).join("zerotivi-ext.sock"), bin, runner: Systemctl, wait: Duration::from_secs(3) })
    }
}

fn not_running(e: &ClientError) -> bool {
    matches!(e, ClientError::Io(io) if matches!(io.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused))
}

impl<R: Runner> SocketConnect<R> {
    fn open(&self) -> Result<Box<dyn Link>, ClientError> {
        Client::connect(&self.socket, "zerotivi").map(|c| Box::new(SocketLink(c)) as Box<dyn Link>)
    }

    /// Writes the unit if it is missing and has systemd read it again.
    fn ensure_unit(&self) -> Result<(), ExtError> {
        let dir = user_unit_dir().ok_or_else(|| ExtError::Other("no home directory".into()))?;
        match write_unit_if_missing(&dir, &self.bin) {
            Ok(true) => {
                eprintln!("zerotivi: wrote {}", dir.join(UNIT).display());
                self.runner.run(&["daemon-reload"]).map_err(ExtError::Other)
            }
            Ok(false) => Ok(()),
            Err(e) => Err(ExtError::Other(format!("cannot write the service unit: {e}"))),
        }
    }
}

impl<R: Runner> Connect for SocketConnect<R> {
    fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
        match self.open() {
            Ok(link) => return Ok(link),
            Err(e) if !not_running(&e) => {
                eprintln!("zerotivi: cannot talk to {}: {e}", self.socket.display());
                return Err(map(e));
            }
            Err(e) => eprintln!("zerotivi: {} not answering ({e}), starting the service", self.socket.display()),
        }
        // Not running: have systemd start it, then wait for its socket.
        self.ensure_unit()?;
        self.runner.run(&["start", UNIT]).map_err(|e| ExtError::Other(format!("{e} (is {} installed?)", self.bin)))?;
        eprintln!("zerotivi: started {UNIT}");
        let started = Instant::now();
        loop {
            sleep(Duration::from_millis(100));
            match self.open() {
                Ok(link) => return Ok(link),
                Err(e) if not_running(&e) && started.elapsed() < self.wait => {}
                Err(e) => {
                    eprintln!("zerotivi: cannot talk to {} after starting the service: {e}", self.socket.display());
                    return Err(map(e));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};

    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    #[derive(Clone, Default)]
    struct FakeOptions {
        refuse: Option<ExtError>,
        fail_probe: Option<ExtError>,
        fail_frames: bool,
        connect_delay: Duration,
        probe_delay: Duration,
        frame_delay: Duration,
        probe_gate: Option<Arc<(Mutex<bool>, Condvar)>>,
    }

    fn push(log: &Log, line: String) {
        log.lock().unwrap().push(line);
    }

    fn lines(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    fn last(log: &Log) -> Option<String> {
        log.lock().unwrap().last().cloned()
    }

    fn close_count(log: &Log) -> usize {
        log.lock().unwrap().iter().filter(|l| *l == "close").count()
    }

    struct FakeLink {
        log: Log,
        fail_probe: Option<ExtError>,
        fail_frames: bool,
        probe_delay: Duration,
        frame_delay: Duration,
        probe_gate: Option<Arc<(Mutex<bool>, Condvar)>>,
    }

    impl Link for FakeLink {
        fn probe(&mut self) -> Result<(), ExtError> {
            push(&self.log, "probe".into());
            if let Some(gate) = &self.probe_gate {
                let (lock, signal) = &**gate;
                let mut released = lock.lock().unwrap();
                while !*released {
                    released = signal.wait(released).unwrap();
                }
            }
            if !self.probe_delay.is_zero() {
                std::thread::sleep(self.probe_delay);
            }
            self.fail_probe.clone().map_or(Ok(()), Err)
        }

        fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ExtError> {
            if !self.frame_delay.is_zero() {
                std::thread::sleep(self.frame_delay);
            }
            if self.fail_frames {
                return Err(ExtError::Other("broken pipe".into()));
            }
            let first = data.first().copied().unwrap_or(0);
            push(&self.log, format!("frame y0={y0} rows={rows} bytes={} first={first:02x}", data.len()));
            Ok(())
        }

        fn close(self: Box<Self>) {
            push(&self.log, "close".into());
        }
    }

    struct FakeConnect {
        log: Log,
        opts: FakeOptions,
    }

    impl Connect for FakeConnect {
        fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
            if !self.opts.connect_delay.is_zero() {
                std::thread::sleep(self.opts.connect_delay);
            }
            push(&self.log, "connect".into());
            if let Some(e) = self.opts.refuse.clone() {
                return Err(e);
            }
            Ok(Box::new(FakeLink {
                log: self.log.clone(),
                fail_probe: self.opts.fail_probe.clone(),
                fail_frames: self.opts.fail_frames,
                probe_delay: self.opts.probe_delay,
                frame_delay: self.opts.frame_delay,
                probe_gate: self.opts.probe_gate.clone(),
            }))
        }
    }

    fn ext_opts(confirmed: bool, opts: FakeOptions) -> (Ext, Log, Instant) {
        let log: Log = Arc::default();
        let now = Instant::now();
        let connect = FakeConnect { log: log.clone(), opts };
        (Ext::new(Box::new(connect), confirmed, now), log, now)
    }

    fn ext(confirmed: bool, refuse: Option<ExtError>, fail_probe: Option<ExtError>, fail_frames: bool) -> (Ext, Log, Instant) {
        ext_opts(confirmed, FakeOptions { refuse, fail_probe, fail_frames, ..Default::default() })
    }

    fn wait_until(ext: &mut Ext, limit: Duration, mut done: impl FnMut(&Ext) -> bool) -> bool {
        let started = Instant::now();
        loop {
            ext.tick(Instant::now());
            if done(ext) {
                return true;
            }
            if started.elapsed() >= limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_log(ext: &mut Ext, log: &Log, limit: Duration, done: impl Fn(&[String]) -> bool) -> bool {
        wait_until(ext, limit, |_| {
            let recorded = log.lock().unwrap();
            done(&recorded)
        })
    }

    fn wait_frames(ext: &mut Ext, log: &Log, count: usize) -> bool {
        wait_until(ext, Duration::from_secs(2), |e| !e.busy() && lines(log).len() == count)
    }

    fn picture() -> Vec<u8> {
        vec![0xAB; EXT_W * SRC_H * 2]
    }

    #[test]
    fn it_starts_on_the_built_in_screen_and_says_nothing() {
        let (e, log, _) = ext(false, None, None, false);
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::None));
        assert!(lines(&log).is_empty(), "nothing is opened until the user asks");
    }

    #[test]
    fn the_first_time_the_user_is_asked_and_yes_turns_it_on_for_good() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Confirming));
        assert_eq!((e.phase(), e.status()), (Phase::Confirming, Status::Confirm));
        assert_eq!(lines(&log), ["connect", "probe"]);
        e.present(&picture(), Instant::now());
        assert_eq!(lines(&log).len(), 2, "no picture is sent while the question is on: it would hide the bands");
        e.answer(true, Instant::now());
        assert_eq!((e.phase(), e.status(), e.confirmed()), (Phase::On, Status::ExternalOn, true));
    }

    #[test]
    fn no_goes_back_to_the_built_in_screen_and_frees_the_panel() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Confirming));
        e.answer(false, Instant::now());
        assert_eq!((e.phase(), e.confirmed()), (Phase::Off, false));
        assert_eq!(e.status(), Status::Notice(Str::NoticeBack));
        assert!(wait_log(&mut e, &log, Duration::from_secs(1), |l| l.last().is_some_and(|s| s == "close")));
    }

    #[test]
    fn no_answer_in_ten_seconds_is_a_no() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Confirming));
        let now = Instant::now();
        assert!(matches!(e.deadline(now), Some(d) if d <= CONFIRM_TIMEOUT && d > Duration::from_secs(9)));
        assert!(!e.tick(now + Duration::from_secs(9)));
        assert_eq!(e.phase(), Phase::Confirming);
        assert!(e.tick(now + CONFIRM_TIMEOUT));
        assert_eq!(e.phase(), Phase::Off);
        assert!(wait_log(&mut e, &log, Duration::from_secs(1), |l| l.last().is_some_and(|s| s == "close")));
    }

    #[test]
    fn an_answer_outside_the_question_does_nothing() {
        let (mut e, _, now) = ext(false, None, None, false);
        e.answer(true, now);
        assert_eq!((e.phase(), e.confirmed()), (Phase::Off, false));
    }

    #[test]
    fn once_confirmed_the_bands_are_skipped() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        assert_eq!(e.status(), Status::ExternalOn);
        assert_eq!(lines(&log), ["connect"]);
    }

    #[test]
    fn the_first_picture_is_a_whole_frame_with_black_bars_then_only_the_strip() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        e.present(&picture(), Instant::now());
        assert!(wait_frames(&mut e, &log, 2));
        e.present(&picture(), Instant::now());
        assert!(wait_frames(&mut e, &log, 3));
        e.invalidate();
        e.present(&picture(), Instant::now());
        assert!(wait_frames(&mut e, &log, 4));
        assert_eq!(
            lines(&log)[1..],
            [
                format!("frame y0=0 rows=240 bytes={} first=00", EXT_W * EXT_H * 2),
                format!("frame y0=35 rows=170 bytes={} first=ab", EXT_W * SRC_H * 2),
                format!("frame y0=0 rows=240 bytes={} first=00", EXT_W * EXT_H * 2),
            ]
        );
    }

    #[test]
    fn the_whole_frame_puts_the_picture_in_the_middle() {
        struct Capture(Arc<Mutex<Vec<u8>>>);
        impl Link for Capture {
            fn probe(&mut self) -> Result<(), ExtError> {
                Ok(())
            }
            fn frame(&mut self, _: u16, _: u16, data: Vec<u8>) -> Result<(), ExtError> {
                *self.0.lock().unwrap() = data;
                Ok(())
            }
            fn close(self: Box<Self>) {}
        }
        struct C(Arc<Mutex<Vec<u8>>>);
        impl Connect for C {
            fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
                Ok(Box::new(Capture(self.0.clone())))
            }
        }
        let got: Arc<Mutex<Vec<u8>>> = Arc::default();
        let now = Instant::now();
        let mut e = Ext::new(Box::new(C(got.clone())), true, now);
        e.start(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        e.present(&picture(), Instant::now());
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| !e.busy() && !got.lock().unwrap().is_empty()));
        let whole = got.lock().unwrap();
        let row = EXT_W * 2;
        assert!(whole[..35 * row].iter().all(|&b| b == 0), "35 black rows above");
        assert!(whole[35 * row..205 * row].iter().all(|&b| b == 0xAB), "the picture");
        assert!(whole[205 * row..].iter().all(|&b| b == 0), "35 black rows below");
    }

    #[test]
    fn a_service_that_cannot_be_reached_leaves_the_built_in_screen_with_a_message() {
        let (mut e, _, now) = ext(false, Some(ExtError::Other("no such socket".into())), None, false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Off));
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeUnavailable)));
    }

    #[test]
    fn a_busy_panel_says_so_and_the_connection_is_closed() {
        let (mut e, log, now) = ext(false, None, Some(ExtError::Busy("ScreenExpansionKit".into())), false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Off));
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeBusy)));
        assert_eq!(last(&log).as_deref(), Some("close"));
    }

    #[test]
    fn a_failing_write_drops_back_to_the_built_in_screen() {
        let (mut e, log, now) = ext(true, None, None, true);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        e.present(&picture(), Instant::now());
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Off));
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeLost)));
        assert_eq!(last(&log).as_deref(), Some("close"));
    }

    #[test]
    fn messages_fade_and_the_deadline_follows_them() {
        let (mut e, _, now) = ext(false, Some(ExtError::Other("x".into())), None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Off));
        let now = Instant::now();
        let left = e.deadline(now).expect("a notice is on");
        assert!(left <= NOTICE_TIME && !left.is_zero());
        assert!(!e.tick(now + left / 2));
        assert!(e.tick(now + left));
        assert_eq!((e.status(), e.deadline(now + left)), (Status::None, None));
    }

    #[test]
    fn toggling_off_frees_the_panel_and_shutdown_does_it_quietly() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        e.toggle(Instant::now());
        assert_eq!(e.phase(), Phase::Off);
        assert!(wait_log(&mut e, &log, Duration::from_secs(1), |l| l.last().is_some_and(|s| s == "close")));
        assert_eq!(close_count(&log), 1);
        e.toggle(Instant::now());
        assert_eq!(e.phase(), Phase::Starting);
        e.shutdown();
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::None));
        assert_eq!(close_count(&log), 2);
    }

    #[test]
    fn a_slow_connect_does_not_block_the_caller() {
        let opts = FakeOptions { connect_delay: Duration::from_millis(300), ..Default::default() };
        let (mut e, log, now) = ext_opts(false, opts);
        let started = Instant::now();
        e.toggle(now);
        assert!(started.elapsed() < Duration::from_millis(100), "toggle blocked {:?}", started.elapsed());
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        let ticked = Instant::now();
        assert!(!e.tick(ticked));
        assert!(ticked.elapsed() < Duration::from_millis(50));
        assert!(lines(&log).is_empty(), "the fake connect is still sleeping");
        assert!(e.busy());
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::Confirming));
        assert_eq!(e.status(), Status::Confirm);
    }

    #[test]
    fn the_question_waits_until_the_probe_bands_are_on_screen() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let opts = FakeOptions { probe_gate: Some(gate.clone()), ..Default::default() };
        let (mut e, log, now) = ext_opts(false, opts);
        e.toggle(now);
        assert!(wait_log(&mut e, &log, Duration::from_secs(1), |l| l.iter().any(|s| s == "probe")));
        assert_eq!(lines(&log), ["connect", "probe"]);
        e.tick(Instant::now());
        assert_eq!((e.phase(), e.status()), (Phase::Starting, Status::Starting));
        let (lock, signal) = &*gate;
        *lock.lock().unwrap() = true;
        signal.notify_all();
        assert!(wait_until(&mut e, Duration::from_secs(1), |e| e.phase() == Phase::Confirming));
        assert_eq!(e.status(), Status::Confirm);
    }

    #[test]
    fn only_the_latest_waiting_frame_is_sent() {
        let opts = FakeOptions { frame_delay: Duration::from_millis(150), ..Default::default() };
        let (mut e, log, now) = ext_opts(true, opts);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        let size = EXT_W * SRC_H * 2;
        let p1 = vec![0x11u8; size];
        let p2 = vec![0x22u8; size];
        let p3 = vec![0x33u8; size];
        e.present(&p1, Instant::now()); // whole frame, in flight
        e.present(&p2, Instant::now()); // waiting slot
        e.present(&p3, Instant::now()); // replaces it
        assert!(wait_until(&mut e, Duration::from_secs(3), |e| { !e.busy() && lines(&log).iter().any(|s| s.contains("first=33")) }));
        let recorded = lines(&log);
        let frames: Vec<&String> = recorded.iter().filter(|s| s.starts_with("frame ")).collect();
        assert_eq!(frames.len(), 2, "{recorded:?}");
        assert_eq!(frames[0], &format!("frame y0=0 rows=240 bytes={} first=00", EXT_W * EXT_H * 2));
        assert_eq!(frames[1], &format!("frame y0=35 rows=170 bytes={} first=33", size));
        assert!(recorded.iter().all(|s| !s.contains("first=22")), "the replaced frame was not sent: {recorded:?}");
    }

    #[test]
    fn quitting_closes_the_panel_and_waits_for_the_worker() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        assert!(wait_until(&mut e, Duration::from_secs(2), |e| e.phase() == Phase::On));
        let started = Instant::now();
        e.shutdown();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::None));
        assert_eq!(close_count(&log), 1);
    }

    #[test]
    fn the_unit_is_written_once_and_a_manual_one_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("zerotivi-unit-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(write_unit_if_missing(&dir, "/usr/bin/zerotivi-ext").unwrap());
        let text = std::fs::read_to_string(dir.join(UNIT)).unwrap();
        assert!(text.contains("ExecStart=/usr/bin/zerotivi-ext --idle-exit 10"));
        assert!(!text.contains("[Install]"));
        assert!(!write_unit_if_missing(&dir, "/elsewhere").unwrap());
        std::fs::write(dir.join(UNIT), "manual").unwrap();
        assert!(!write_unit_if_missing(&dir, "/usr/bin/zerotivi-ext").unwrap());
        assert_eq!(std::fs::read_to_string(dir.join(UNIT)).unwrap(), "manual");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_busy_answer_from_the_service_is_told_apart() {
        assert_eq!(map(ClientError::Remote(ErrCode::Busy, "sek".into())), ExtError::Busy("sek".into()));
        assert!(matches!(map(ClientError::Remote(ErrCode::Hardware, "5 V".into())), ExtError::Other(_)));
        assert!(not_running(&ClientError::Io(io::ErrorKind::NotFound.into())));
        assert!(not_running(&ClientError::Io(io::ErrorKind::ConnectionRefused.into())));
        assert!(!not_running(&ClientError::Io(io::ErrorKind::PermissionDenied.into())));
    }
}
