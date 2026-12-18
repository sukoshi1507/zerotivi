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
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

use zerotivi_ext::{hardware::Real, session::Session};
use zerotivi_proto::client::{Client, ClientError};
use zerotivi_proto::{ErrCode, Msg, H as EXT_H, VERSION, W as EXT_W};
use zerotivi_ui::i18n::Str;
use zerotivi_ui::screens::Status;

pub const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10);
pub const NOTICE_TIME: Duration = Duration::from_secs(4);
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

pub trait Connect {
    fn connect(&mut self) -> Result<Box<dyn Link>, ExtError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The built-in screen only.
    Off,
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

pub struct Ext {
    connect: Box<dyn Connect>,
    link: Option<Box<dyn Link>>,
    phase: Phase,
    since: Instant,
    confirmed: bool,
    notice: Option<(Notice, Instant)>,
    /// The next picture goes as a whole 320x240 frame (with the black bars).
    full: bool,
}

impl Ext {
    pub fn new(connect: Box<dyn Connect>, confirmed: bool, now: Instant) -> Self {
        Self { connect, link: None, phase: Phase::Off, since: now, confirmed, notice: None, full: true }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The user has already seen the picture on this kit once.
    pub fn confirmed(&self) -> bool {
        self.confirmed
    }

    /// Connects (starting the service if needed). Without a previous confirmation, shows the test bands and waits for the answer.
    pub fn start(&mut self, now: Instant) {
        if self.phase != Phase::Off {
            return;
        }
        self.notice = None;
        let mut link = match self.connect.connect() {
            Ok(l) => l,
            Err(e) => return self.fail(&e, now),
        };
        if self.confirmed {
            self.link = Some(link);
            self.phase = Phase::On;
            self.full = true;
            return;
        }
        match link.probe() {
            Ok(()) => {
                self.link = Some(link);
                self.phase = Phase::Confirming;
                self.since = now;
            }
            Err(e) => {
                link.close();
                self.fail(&e, now);
            }
        }
    }

    fn fail(&mut self, e: &ExtError, now: Instant) {
        eprintln!("zerotivi: external screen: {e:?}");
        let notice = if matches!(e, ExtError::Busy(_)) { Notice::Busy } else { Notice::Unavailable };
        self.phase = Phase::Off;
        self.notice = Some((notice, now));
    }

    /// Back to the built-in screen only. The service puts the panel to sleep and cuts the 5 V.
    pub fn stop(&mut self, notice: Option<Notice>, now: Instant) {
        if let Some(link) = self.link.take() {
            link.close();
        }
        self.phase = Phase::Off;
        self.notice = notice.map(|n| (n, now));
    }

    pub fn toggle(&mut self, now: Instant) {
        match self.phase {
            Phase::Off => self.start(now),
            Phase::Confirming | Phase::On => self.stop(Some(Notice::Back), now),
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

    /// Time passes: the confirmation times out, a message fades. True when something the screen shows has changed.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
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

    /// Sends the 320x170 picture (RGB565 little endian) to the external screen when it is on.
    pub fn present(&mut self, picture: &[u8], now: Instant) {
        if self.phase != Phase::On {
            return;
        }
        let Some(link) = self.link.as_mut() else { return };
        let result = if self.full {
            let mut whole = vec![0u8; EXT_W * EXT_H * 2];
            let start = TOP * EXT_W * 2;
            whole[start..start + picture.len()].copy_from_slice(picture);
            link.frame(0, EXT_H as u16, whole)
        } else {
            link.frame(TOP as u16, SRC_H as u16, picture.to_vec())
        };
        match result {
            Ok(()) => self.full = false,
            Err(e) => {
                eprintln!("zerotivi: external screen lost: {e:?}");
                self.stop(Some(Notice::Lost), now);
            }
        }
    }

    /// Frees the panel without a message (the app is leaving).
    pub fn shutdown(&mut self) {
        self.stop(None, Instant::now());
    }

    /// What the home screen should say about it.
    pub fn status(&self) -> Status {
        if self.phase == Phase::Confirming {
            return Status::Confirm;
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
pub trait Runner {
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
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    type Log = Rc<RefCell<Vec<String>>>;

    struct FakeLink {
        log: Log,
        fail_probe: Option<ExtError>,
        fail_frames: bool,
    }

    impl Link for FakeLink {
        fn probe(&mut self) -> Result<(), ExtError> {
            self.log.borrow_mut().push("probe".into());
            self.fail_probe.clone().map_or(Ok(()), Err)
        }

        fn frame(&mut self, y0: u16, rows: u16, data: Vec<u8>) -> Result<(), ExtError> {
            if self.fail_frames {
                return Err(ExtError::Other("broken pipe".into()));
            }
            self.log.borrow_mut().push(format!("frame y0={y0} rows={rows} bytes={}", data.len()));
            Ok(())
        }

        fn close(self: Box<Self>) {
            self.log.borrow_mut().push("close".into());
        }
    }

    struct FakeConnect {
        log: Log,
        refuse: Option<ExtError>,
        fail_probe: Option<ExtError>,
        fail_frames: bool,
    }

    impl Connect for FakeConnect {
        fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
            self.log.borrow_mut().push("connect".into());
            if let Some(e) = self.refuse.clone() {
                return Err(e);
            }
            Ok(Box::new(FakeLink { log: self.log.clone(), fail_probe: self.fail_probe.clone(), fail_frames: self.fail_frames }))
        }
    }

    fn ext(confirmed: bool, refuse: Option<ExtError>, fail_probe: Option<ExtError>, fail_frames: bool) -> (Ext, Log, Instant) {
        let log: Log = Rc::default();
        let now = Instant::now();
        let connect = FakeConnect { log: log.clone(), refuse, fail_probe, fail_frames };
        (Ext::new(Box::new(connect), confirmed, now), log, now)
    }

    fn picture() -> Vec<u8> {
        vec![0xAB; EXT_W * SRC_H * 2]
    }

    #[test]
    fn it_starts_on_the_built_in_screen_and_says_nothing() {
        let (e, log, _) = ext(false, None, None, false);
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::None));
        assert!(log.borrow().is_empty(), "nothing is opened until the user asks");
    }

    #[test]
    fn the_first_time_the_user_is_asked_and_yes_turns_it_on_for_good() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Confirming, Status::Confirm));
        assert_eq!(*log.borrow(), ["connect", "probe"]);
        e.present(&picture(), now);
        assert_eq!(log.borrow().len(), 2, "no picture is sent while the question is on: it would hide the bands");
        e.answer(true, now);
        assert_eq!((e.phase(), e.status(), e.confirmed()), (Phase::On, Status::ExternalOn, true));
    }

    #[test]
    fn no_goes_back_to_the_built_in_screen_and_frees_the_panel() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        e.answer(false, now);
        assert_eq!((e.phase(), e.confirmed()), (Phase::Off, false));
        assert_eq!(e.status(), Status::Notice(Str::NoticeBack));
        assert_eq!(log.borrow().last().unwrap(), "close");
    }

    #[test]
    fn no_answer_in_ten_seconds_is_a_no() {
        let (mut e, log, now) = ext(false, None, None, false);
        e.toggle(now);
        assert_eq!(e.deadline(now), Some(CONFIRM_TIMEOUT));
        assert!(!e.tick(now + Duration::from_secs(9)));
        assert_eq!(e.phase(), Phase::Confirming);
        assert!(e.tick(now + CONFIRM_TIMEOUT));
        assert_eq!(e.phase(), Phase::Off);
        assert_eq!(log.borrow().last().unwrap(), "close");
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
        assert_eq!(e.phase(), Phase::On);
        assert_eq!(*log.borrow(), ["connect"]);
    }

    #[test]
    fn the_first_picture_is_a_whole_frame_with_black_bars_then_only_the_strip() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        e.present(&picture(), now);
        e.present(&picture(), now);
        e.invalidate();
        e.present(&picture(), now);
        assert_eq!(
            log.borrow()[1..],
            [
                format!("frame y0=0 rows=240 bytes={}", EXT_W * EXT_H * 2),
                format!("frame y0=35 rows=170 bytes={}", EXT_W * SRC_H * 2),
                format!("frame y0=0 rows=240 bytes={}", EXT_W * EXT_H * 2),
            ]
        );
    }

    #[test]
    fn the_whole_frame_puts_the_picture_in_the_middle() {
        struct Capture(Rc<RefCell<Vec<u8>>>);
        impl Link for Capture {
            fn probe(&mut self) -> Result<(), ExtError> {
                Ok(())
            }
            fn frame(&mut self, _: u16, _: u16, data: Vec<u8>) -> Result<(), ExtError> {
                *self.0.borrow_mut() = data;
                Ok(())
            }
            fn close(self: Box<Self>) {}
        }
        struct C(Rc<RefCell<Vec<u8>>>);
        impl Connect for C {
            fn connect(&mut self) -> Result<Box<dyn Link>, ExtError> {
                Ok(Box::new(Capture(self.0.clone())))
            }
        }
        let got: Rc<RefCell<Vec<u8>>> = Rc::default();
        let now = Instant::now();
        let mut e = Ext::new(Box::new(C(got.clone())), true, now);
        e.start(now);
        e.present(&picture(), now);
        let whole = got.borrow();
        let row = EXT_W * 2;
        assert!(whole[..35 * row].iter().all(|&b| b == 0), "35 black rows above");
        assert!(whole[35 * row..205 * row].iter().all(|&b| b == 0xAB), "the picture");
        assert!(whole[205 * row..].iter().all(|&b| b == 0), "35 black rows below");
    }

    #[test]
    fn a_service_that_cannot_be_reached_leaves_the_built_in_screen_with_a_message() {
        let (mut e, _, now) = ext(false, Some(ExtError::Other("no such socket".into())), None, false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeUnavailable)));
    }

    #[test]
    fn a_busy_panel_says_so_and_the_connection_is_closed() {
        let (mut e, log, now) = ext(false, None, Some(ExtError::Busy("ScreenExpansionKit".into())), false);
        e.toggle(now);
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeBusy)));
        assert_eq!(log.borrow().last().unwrap(), "close");
    }

    #[test]
    fn a_failing_write_drops_back_to_the_built_in_screen() {
        let (mut e, log, now) = ext(true, None, None, true);
        e.toggle(now);
        e.present(&picture(), now);
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::Notice(Str::NoticeLost)));
        assert_eq!(log.borrow().last().unwrap(), "close");
    }

    #[test]
    fn messages_fade_and_the_deadline_follows_them() {
        let (mut e, _, now) = ext(false, Some(ExtError::Other("x".into())), None, false);
        e.toggle(now);
        assert_eq!(e.deadline(now), Some(NOTICE_TIME));
        assert!(!e.tick(now + Duration::from_secs(3)));
        assert!(e.tick(now + NOTICE_TIME));
        assert_eq!((e.status(), e.deadline(now + NOTICE_TIME)), (Status::None, None));
    }

    #[test]
    fn toggling_off_frees_the_panel_and_shutdown_does_it_quietly() {
        let (mut e, log, now) = ext(true, None, None, false);
        e.toggle(now);
        e.toggle(now);
        assert_eq!((e.phase(), log.borrow().last().unwrap().as_str()), (Phase::Off, "close"));
        e.toggle(now);
        e.shutdown();
        assert_eq!((e.phase(), e.status()), (Phase::Off, Status::None));
        assert_eq!(log.borrow().iter().filter(|l| *l == "close").count(), 2);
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
