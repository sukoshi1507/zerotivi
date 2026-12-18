// SPDX-License-Identifier: MIT
//! Media playback through the external `ffmpeg` binary.
//!
//! The app never decodes media itself: `ffmpeg` is spawned as a child process, video goes to its stdout as raw
//! RGB565LE frames (scaled and padded to the caller's size), audio goes to ALSA. A reader thread cuts the pipe
//! into whole frames and keeps only the latest one for the main loop, woken through a pipe like `tv.rs`. Radio
//! (or any audio-only request) runs without a video output or pipe.
//!
//! Every part that can be tested without the real binary is here: command-line building is a pure function,
//! the child is created through the [`Spawn`] trait, and the frame reader accepts any [`Read`].

use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

use zerotivi_ui::i18n::Str;

/// Connect/read timeout given to ffmpeg's protocols, in microseconds.
pub const RW_TIMEOUT_US: u64 = 15_000_000;
/// The sound server (PipeWire through its PulseAudio socket): the Gh0st OS volume keys (Fn+S) set the volume of its sink, so
/// playing through it follows them. Used when its socket can be reached.
pub const PULSE_DEVICE: &str = "pulse";

/// The speaker of the CardputerZero, played to directly (the Gh0st OS volume does not reach it). ALSA's `default` does not open (PipeWire owns it, `ffmpeg` got ENOTSUPP, checked on the device);
/// `plughw` converts the format and the channel count. `ZEROTIVI_AUDIO` changes it.
pub const DEFAULT_AUDIO_DEVICE: &str = "plughw:CARD=ES8389Audio,DEV=0";

/// How long `stop` waits for a killed child to be reaped.
const STOP_WAIT: Duration = Duration::from_millis(1500);
/// How long `stop` waits for the reader thread to finish after the child is gone.
const JOIN_WAIT: Duration = Duration::from_millis(600);

/// Size of the raw video frames requested from ffmpeg.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// What to play: the address, the requested video size (`None` = audio only), and the volume (0..=100).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    pub video: Option<Size>,
    pub volume: u8,
    /// Seconds to skip at the start (a Retro programme that is already running); 0 for live streams.
    pub start_secs: u32,
    /// ALSA device of the speaker.
    pub audio_device: String,
}

/// Why playback failed, as a short reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The `ffmpeg` binary was not found or not executable.
    FfmpegMissing,
    /// `ffmpeg` could not be started for another reason.
    Spawn,
    /// `ffmpeg` ended on its own (stream ended or error).
    StreamEnded,
    /// The video pipe closed while `ffmpeg` was still running.
    PipeClosed,
}

impl Failure {
    /// The notice shown for this failure (i18n string).
    pub fn notice(self) -> Str {
        match self {
            Self::FfmpegMissing => Str::NoticeFfmpegMissing,
            Self::Spawn | Self::StreamEnded | Self::PipeClosed => Str::PlayFailed,
        }
    }
}

/// Playback state: `Starting`, `Playing`, `Failed(reason)`, or `Stopped`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Playing,
    Failed(Failure),
    Stopped,
}

impl State {
    /// The footer label for this state.
    pub fn label(self) -> Str {
        match self {
            Self::Starting => Str::PlayStarting,
            Self::Playing => Str::PlayPlaying,
            Self::Failed(f) => f.notice(),
            Self::Stopped => Str::PlayStopped,
        }
    }
}

/// A spawned child process as the player needs it (the real one wraps `std::process::Child`).
pub trait ChildProcess: Send {
    /// Takes stdout, when it was piped (video output).
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>>;
    /// Kills the process (SIGKILL on Unix).
    fn kill(&mut self) -> io::Result<()>;
    /// Tells whether the process ended, without blocking.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>;
}

/// Creates the child process; tests inject a fake implementation.
pub trait Spawn: Send {
    /// Starts `ffmpeg` with `args` (without the program name). `piped_stdout` is true for video.
    fn spawn(&mut self, args: &[String], piped_stdout: bool) -> io::Result<Box<dyn ChildProcess>>;
}

/// Checks that `program` exists and is executable: a path, or a name searched in `PATH`.
pub fn ffmpeg_probe(program: &str) -> Result<PathBuf, Failure> {
    if program.is_empty() {
        return Err(Failure::FfmpegMissing);
    }
    if program.contains('/') {
        let path = PathBuf::from(program);
        return executable_file(&path).then_some(path).ok_or(Failure::FfmpegMissing);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(program);
        if executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Failure::FfmpegMissing)
}

fn executable_file(path: &Path) -> bool {
    path.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

fn is_http(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://") || trimmed.starts_with("http://")
}

/// True when the address names an audio file (mp3, aac, ...): the player then asks for audio only.
pub fn looks_audio_only(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let lower = path.to_ascii_lowercase();
    [".mp3", ".aac", ".m4a", ".ogg", ".oga", ".opus", ".flac", ".wav", ".wma"].iter().any(|ext| lower.ends_with(ext))
}

fn volume_filter(volume: u8) -> String {
    let v = f32::from(volume.min(100)) / 100.0;
    format!("volume={v:.2}")
}

/// Builds the `ffmpeg` arguments (without the program name) for a request. Pure function.
pub fn build_args(req: &Request) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into(), "-loglevel".into(), "error".into()];
    if is_http(&req.url) {
        for a in ["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"] {
            args.push(a.into());
        }
        args.push("-rw_timeout".into());
        args.push(RW_TIMEOUT_US.to_string());
    }
    if req.start_secs > 0 {
        // Before `-i`: the input is sought, not decoded up to that point.
        args.push("-ss".into());
        args.push(req.start_secs.to_string());
    }
    args.push("-i".into());
    args.push(req.url.clone());
    if let Some(size) = req.video {
        let w = size.width.max(1);
        let h = size.height.max(1);
        args.push("-vf".into());
        args.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2"));
        args.push("-f".into());
        args.push("rawvideo".into());
        args.push("-pix_fmt".into());
        args.push("rgb565le".into());
        args.push("-an".into());
        args.push("pipe:1".into());
    }
    // Audio goes to ALSA, with the volume filter from the settings. Audio-only requests have no video output at all.
    args.push("-vn".into());
    args.push("-af".into());
    args.push(volume_filter(req.volume));
    if req.audio_device == PULSE_DEVICE {
        for a in ["-f", "pulse", "-stream_name", "ZeroTivi", "default"] {
            args.push(a.into());
        }
    } else {
        args.push("-f".into());
        args.push("alsa".into());
        args.push(req.audio_device.clone());
    }
    args
}

/// Where the sound goes: `ZEROTIVI_AUDIO` when set, else the sound server if its socket accepts us (inside the app's sandbox
/// or not), else the ES8389 card directly.
pub fn audio_device() -> String {
    if let Some(d) = std::env::var("ZEROTIVI_AUDIO").ok().filter(|d| !d.is_empty()) {
        return d;
    }
    let socket = std::env::var_os("XDG_RUNTIME_DIR").map(|d| std::path::Path::new(&d).join("pulse/native"));
    match socket {
        Some(path) if std::os::unix::net::UnixStream::connect(&path).is_ok() => PULSE_DEVICE.into(),
        _ => DEFAULT_AUDIO_DEVICE.into(),
    }
}

/// The real `ffmpeg` binary.
pub struct RealSpawn {
    program: String,
}

impl RealSpawn {
    pub fn new(program: impl Into<String>) -> Self {
        Self { program: program.into() }
    }
}

struct RealChild(Child);

impl ChildProcess for RealChild {
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.0.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>)
    }

    fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.0.try_wait()
    }
}

impl Spawn for RealSpawn {
    fn spawn(&mut self, args: &[String], piped_stdout: bool) -> io::Result<Box<dyn ChildProcess>> {
        ffmpeg_probe(&self.program).map_err(|_| io::Error::new(io::ErrorKind::NotFound, "ffmpeg missing"))?;
        let mut cmd = Command::new(&self.program);
        cmd.args(args);
        cmd.stdin(Stdio::null());
        cmd.stdout(if piped_stdout { Stdio::piped() } else { Stdio::null() });
        cmd.stderr(Stdio::inherit());
        let child = cmd.spawn()?;
        Ok(Box::new(RealChild(child)))
    }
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

fn wake_byte(fd: &OwnedFd) {
    let byte = 1u8;
    // SAFETY: one valid byte in scope, non-blocking write to our own pipe; a full pipe is already readable.
    let _ = unsafe { libc::write(fd.as_raw_fd(), std::ptr::from_ref(&byte).cast(), 1) };
}

struct Shared {
    /// The latest complete frame; older ones are dropped by the reader.
    frame: Mutex<Option<Vec<u8>>>,
    /// stdout reached EOF or failed.
    closed: AtomicBool,
}

/// Reads exactly one frame into `buf`; returns how many bytes were obtained (less than `buf.len()` at EOF).
fn read_frame(reader: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

// The owned `Arc`s keep the shared state and wake pipe alive for the thread after `play` returns.
#[allow(clippy::needless_pass_by_value)]
fn reader_loop(mut stdout: Box<dyn Read + Send>, frame_bytes: usize, shared: Arc<Shared>, wake: Option<Arc<OwnedFd>>) {
    let mut buf = vec![0u8; frame_bytes];
    loop {
        match read_frame(&mut *stdout, &mut buf) {
            Ok(n) if n == frame_bytes => {
                {
                    let mut slot = shared.frame.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(old) = slot.as_mut() {
                        std::mem::swap(old, &mut buf);
                    } else {
                        *slot = Some(std::mem::take(&mut buf));
                        buf = vec![0u8; frame_bytes];
                    }
                }
                if let Some(fd) = &wake {
                    wake_byte(fd);
                }
            }
            // EOF, a partial frame at EOF, or a read error: the pipe is finished.
            _ => break,
        }
    }
    shared.closed.store(true, Ordering::SeqCst);
    if let Some(fd) = &wake {
        wake_byte(fd);
    }
}

fn kill_and_reap(child: &mut dyn ChildProcess) {
    let _ = child.kill();
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => {
                if started.elapsed() >= STOP_WAIT {
                    break;
                }
                sleep(Duration::from_millis(5));
            }
        }
    }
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

/// The player: one ffmpeg child at a time, its reader thread, and the latest frame.
pub struct Player {
    spawn: Box<dyn Spawn>,
    child: Option<Box<dyn ChildProcess>>,
    reader: Option<JoinHandle<()>>,
    shared: Option<Arc<Shared>>,
    wake_rx: Option<OwnedFd>,
    wake_tx: Option<Arc<OwnedFd>>,
    state: State,
}

impl Player {
    pub fn new(spawn: Box<dyn Spawn>) -> Self {
        let (wake_rx, wake_tx) = match wake_pair() {
            Some((rx, tx)) => (Some(rx), Some(Arc::new(tx))),
            None => (None, None),
        };
        Self { spawn, child: None, reader: None, shared: None, wake_rx, wake_tx, state: State::Stopped }
    }

    /// File descriptor the main loop can poll to wake as soon as a frame or the end of the pipe arrives.
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// True while a child is running and playback is starting or playing.
    pub fn is_active(&self) -> bool {
        self.child.is_some() && matches!(self.state, State::Starting | State::Playing)
    }

    /// Starts playback, stopping any previous child first. Never returns an error: a failure becomes `Failed`.
    pub fn play(&mut self, req: &Request) {
        self.stop();
        let piped = req.video.is_some();
        let args = build_args(req);
        let mut child = match self.spawn.spawn(&args, piped) {
            Ok(child) => child,
            Err(e) => {
                let failure = if e.kind() == io::ErrorKind::NotFound { Failure::FfmpegMissing } else { Failure::Spawn };
                self.state = State::Failed(failure);
                return;
            }
        };
        self.state = State::Starting;
        if let Some(size) = req.video {
            let frame_bytes = (size.width.max(1) as usize) * (size.height.max(1) as usize) * 2;
            let Some(stdout) = child.take_stdout() else {
                kill_and_reap(&mut *child);
                self.state = State::Failed(Failure::PipeClosed);
                return;
            };
            let shared = Arc::new(Shared { frame: Mutex::new(None), closed: AtomicBool::new(false) });
            let thread_shared = Arc::clone(&shared);
            let wake = self.wake_tx.clone();
            match thread::Builder::new().name("zerotivi-player".into()).spawn(move || {
                reader_loop(stdout, frame_bytes, thread_shared, wake);
            }) {
                Ok(handle) => {
                    self.child = Some(child);
                    self.shared = Some(shared);
                    self.reader = Some(handle);
                }
                Err(_) => {
                    kill_and_reap(&mut *child);
                    self.state = State::Failed(Failure::Spawn);
                }
            }
        } else {
            // Audio only: no video pipe, so playback is already running once ffmpeg started.
            self.child = Some(child);
            self.state = State::Playing;
        }
    }

    fn drain_wake(&self) {
        let Some(fd) = &self.wake_rx else { return };
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: the buffer is valid for its length and the descriptor is ours, non-blocking.
            let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }

    fn take_latest_frame(&mut self) -> Option<Vec<u8>> {
        let shared = self.shared.as_ref()?;
        let mut slot = shared.frame.lock().unwrap_or_else(|e| e.into_inner());
        slot.take()
    }

    fn cleanup_child(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        kill_and_reap(&mut *child);
    }

    fn cleanup_reader(&mut self) {
        if let Some(handle) = self.reader.take() {
            join_bounded(handle, JOIN_WAIT);
        }
        self.shared = None;
    }

    fn check_ended(&mut self) {
        if !matches!(self.state, State::Starting | State::Playing) {
            return;
        }
        let exited = match self.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(_))) => true,
            Some(Ok(None)) => false,
            // A failed status check means there is no child to wait for any more.
            Some(Err(_)) => true,
            None => return,
        };
        if exited {
            self.child = None;
            self.cleanup_reader();
            self.state = State::Failed(Failure::StreamEnded);
            return;
        }
        let closed = self.shared.as_ref().is_some_and(|s| s.closed.load(Ordering::SeqCst));
        if closed {
            // stdout closed while ffmpeg is still running: kill it so no process is left behind.
            self.cleanup_child();
            self.cleanup_reader();
            self.state = State::Failed(Failure::PipeClosed);
        }
    }

    /// One turn of the player: drains the wake pipe, updates the state and returns the latest frame, if any.
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        self.drain_wake();
        let frame = self.take_latest_frame();
        if frame.is_some() && self.state == State::Starting {
            self.state = State::Playing;
        }
        self.check_ended();
        frame
    }

    /// Stops playback: kills ffmpeg (bounded wait) and joins the reader thread (bounded). Safe to call twice.
    pub fn stop(&mut self) {
        self.cleanup_child();
        self.cleanup_reader();
        self.drain_wake();
        self.state = State::Stopped;
    }

    /// Called when the app leaves.
    pub fn shutdown(&mut self) {
        self.stop();
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::ExitStatusExt;

    const VIDEO: Size = Size { width: 320, height: 148 };

    fn video_req(url: &str, volume: u8) -> Request {
        Request { url: url.into(), video: Some(VIDEO), volume, start_secs: 0, audio_device: DEFAULT_AUDIO_DEVICE.into() }
    }

    fn audio_req(url: &str, volume: u8) -> Request {
        Request { url: url.into(), video: None, volume, start_secs: 0, audio_device: DEFAULT_AUDIO_DEVICE.into() }
    }

    fn has_pair(args: &[String], a: &str, b: &str) -> bool {
        args.windows(2).any(|w| w[0] == a && w[1] == b)
    }

    fn index_of(args: &[String], needle: &str) -> Option<usize> {
        args.iter().position(|a| a == needle)
    }

    #[test]
    fn a_start_offset_is_an_input_seek_before_the_address() {
        let mut req = video_req("https://archive.example/f.mp4", 70);
        assert!(index_of(&build_args(&req), "-ss").is_none());
        req.start_secs = 125;
        let args = build_args(&req);
        assert!(has_pair(&args, "-ss", "125"));
        assert!(index_of(&args, "-ss").unwrap() < index_of(&args, "-i").unwrap());
    }

    #[test]
    fn video_args_scale_pad_to_rgb565le_and_send_audio_to_alsa() {
        let args = build_args(&video_req("https://streams.example/live.m3u8", 70));
        assert_eq!(&args[..3], ["-nostdin", "-loglevel", "error"]);
        assert!(has_pair(&args, "-reconnect", "1"));
        assert!(has_pair(&args, "-reconnect_streamed", "1"));
        assert!(has_pair(&args, "-reconnect_delay_max", "5"));
        assert!(has_pair(&args, "-rw_timeout", &RW_TIMEOUT_US.to_string()));
        assert!(has_pair(&args, "-i", "https://streams.example/live.m3u8"));
        assert!(has_pair(&args, "-vf", "scale=320:148:force_original_aspect_ratio=decrease,pad=320:148:(ow-iw)/2:(oh-ih)/2"));
        assert!(has_pair(&args, "-f", "rawvideo"));
        assert!(has_pair(&args, "-pix_fmt", "rgb565le"));
        assert!(has_pair(&args, "-an", "pipe:1"));
        assert!(has_pair(&args, "-vn", "-af"));
        assert!(has_pair(&args, "-af", "volume=0.70"));
        assert!(has_pair(&args, "-f", "alsa"));
        assert_eq!(args.last().map(String::as_str), Some(DEFAULT_AUDIO_DEVICE));
        // Input options before -i; video output before the audio output.
        let input = index_of(&args, "-i").unwrap();
        let video = index_of(&args, "pipe:1").unwrap();
        assert!(index_of(&args, "-rw_timeout").unwrap() < input);
        assert!(input < video);
        assert!(video < index_of(&args, "-af").unwrap());
    }

    #[test]
    fn audio_only_args_have_no_video_output_and_no_pipe() {
        let args = build_args(&audio_req("http://radio.example/live.mp3", 35));
        assert!(has_pair(&args, "-i", "http://radio.example/live.mp3"));
        assert!(has_pair(&args, "-reconnect", "1"));
        assert!(has_pair(&args, "-af", "volume=0.35"));
        assert!(has_pair(&args, "-f", "alsa"));
        for forbidden in ["pipe:1", "rawvideo", "rgb565le", "-vf", "-pix_fmt"] {
            assert!(!args.iter().any(|a| a == forbidden), "{forbidden} must not be there: {args:?}");
        }
    }

    #[test]
    fn non_http_addresses_get_no_reconnect_or_timeout_options() {
        let args = build_args(&audio_req("file:///tmp/test.mp3", 50));
        assert!(!has_pair(&args, "-reconnect", "1"));
        assert!(index_of(&args, "-rw_timeout").is_none());
        assert!(has_pair(&args, "-i", "file:///tmp/test.mp3"));
    }

    #[test]
    fn the_sound_server_is_asked_by_name_and_the_card_by_alsa() {
        let mut req = audio_req("https://r.example/live", 70);
        req.audio_device = PULSE_DEVICE.into();
        let args = build_args(&req);
        assert!(has_pair(&args, "-f", "pulse"));
        assert!(has_pair(&args, "-stream_name", "ZeroTivi"));
        assert_eq!(args.last().map(String::as_str), Some("default"));
        assert!(!args.iter().any(|a| a == "alsa"));
        assert!(has_pair(&args, "-af", "volume=0.70"), "the app's own volume still applies");
        let card = build_args(&audio_req("https://r.example/live", 70));
        assert!(has_pair(&card, "-f", "alsa"));
    }

    #[test]
    fn the_volume_is_clamped_and_formatted_as_a_linear_gain() {
        let gain = |v| build_args(&audio_req("http://x.example/a", v)).windows(2).find(|w| w[0] == "-af").unwrap()[1].clone();
        assert_eq!(gain(0), "volume=0.00");
        assert_eq!(gain(35), "volume=0.35");
        assert_eq!(gain(100), "volume=1.00");
        assert_eq!(gain(250), "volume=1.00");
    }

    #[test]
    fn audio_only_addresses_are_recognised() {
        assert!(looks_audio_only("http://x.example/radio.mp3"));
        assert!(looks_audio_only("https://x.example/a/song.aac?a=1#b"));
        assert!(!looks_audio_only("https://x.example/live.m3u8"));
        assert!(!looks_audio_only("https://x.example/live"));
    }

    #[test]
    fn the_probe_reports_a_missing_binary_and_finds_an_executable() {
        assert_eq!(ffmpeg_probe("/nonexistent/zerotivi/ffmpeg"), Err(Failure::FfmpegMissing));
        assert_eq!(ffmpeg_probe(""), Err(Failure::FfmpegMissing));
        let me = std::env::current_exe().unwrap();
        assert_eq!(ffmpeg_probe(me.to_str().unwrap()), Ok(me));
    }

    #[test]
    fn frame_cutting_reads_whole_frames_from_a_chunked_reader() {
        struct Chunks(VecDeque<u8>, usize);
        impl Read for Chunks {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Ok(0);
                }
                let n = self.1.min(buf.len()).min(self.0.len());
                for b in &mut buf[..n] {
                    *b = self.0.pop_front().unwrap();
                }
                self.1 = (self.1 % 7) + 1;
                Ok(n)
            }
        }
        // Two whole 4-byte frames and a partial third one: the partial frame is discarded.
        let mut reader = Chunks([1u8, 1, 1, 1, 2, 2, 2, 2, 3, 3].into(), 3);
        let mut frame = [0u8; 4];
        assert_eq!(read_frame(&mut reader, &mut frame).unwrap(), 4);
        assert_eq!(frame, [1, 1, 1, 1]);
        assert_eq!(read_frame(&mut reader, &mut frame).unwrap(), 4);
        assert_eq!(frame, [2, 2, 2, 2]);
        assert_eq!(read_frame(&mut reader, &mut frame).unwrap(), 2);
    }

    struct FakeChild {
        stdout: Option<Box<dyn Read + Send>>,
        exit: Arc<Mutex<Option<ExitStatus>>>,
        killed: Arc<AtomicBool>,
    }

    impl ChildProcess for FakeChild {
        fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
            self.stdout.take()
        }

        fn kill(&mut self) -> io::Result<()> {
            self.killed.store(true, Ordering::SeqCst);
            let mut exit = self.exit.lock().unwrap();
            if exit.is_none() {
                *exit = Some(ExitStatus::from_raw(9));
            }
            Ok(())
        }

        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            Ok(*self.exit.lock().unwrap())
        }
    }

    type FakeSpawnFn = Box<dyn FnMut(&[String], bool) -> io::Result<Box<dyn ChildProcess>> + Send>;
    type Calls = Arc<Mutex<Vec<(Vec<String>, bool)>>>;

    struct FakeSpawn {
        calls: Calls,
        f: FakeSpawnFn,
    }

    impl FakeSpawn {
        fn new(f: impl FnMut(&[String], bool) -> io::Result<Box<dyn ChildProcess>> + Send + 'static) -> (Self, Calls) {
            let calls = Arc::new(Mutex::new(Vec::new()));
            (Self { calls: Arc::clone(&calls), f: Box::new(f) }, calls)
        }
    }

    impl Spawn for FakeSpawn {
        fn spawn(&mut self, args: &[String], piped_stdout: bool) -> io::Result<Box<dyn ChildProcess>> {
            self.calls.lock().unwrap().push((args.to_vec(), piped_stdout));
            (self.f)(args, piped_stdout)
        }
    }

    fn fake_child(
        stdout: Option<Box<dyn Read + Send>>,
        exit: Arc<Mutex<Option<ExitStatus>>>,
        killed: Arc<AtomicBool>,
    ) -> Box<dyn ChildProcess> {
        Box::new(FakeChild { stdout, exit, killed })
    }

    fn wait_until(mut cond: impl FnMut() -> bool, limit: Duration) -> bool {
        let started = Instant::now();
        while started.elapsed() < limit {
            if cond() {
                return true;
            }
            sleep(Duration::from_millis(2));
        }
        cond()
    }

    #[test]
    fn a_missing_ffmpeg_becomes_a_failure_not_a_crash() {
        let (spawn, calls) = FakeSpawn::new(|_, _| Err(io::Error::new(io::ErrorKind::NotFound, "ffmpeg missing")));
        let mut player = Player::new(Box::new(spawn));
        player.play(&video_req("https://streams.example/a.m3u8", 70));
        assert_eq!(player.state(), State::Failed(Failure::FfmpegMissing));
        assert_eq!(player.state().label(), Str::NoticeFfmpegMissing);
        assert!(!player.is_active());
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert!(calls.lock().unwrap()[0].1, "video asks for a piped stdout");
    }

    #[test]
    fn another_spawn_error_is_reported_as_a_failure() {
        let (spawn, _) = FakeSpawn::new(|_, _| Err(io::Error::new(io::ErrorKind::PermissionDenied, "no")));
        let mut player = Player::new(Box::new(spawn));
        player.play(&audio_req("http://radio.example/a.mp3", 50));
        assert_eq!(player.state(), State::Failed(Failure::Spawn));
        assert_eq!(player.state().label(), Str::PlayFailed);
    }

    #[test]
    fn audio_only_starts_playing_without_a_video_pipe() {
        let exit = Arc::new(Mutex::new(None));
        let killed = Arc::new(AtomicBool::new(false));
        let exit_in = Arc::clone(&exit);
        let killed_in = Arc::clone(&killed);
        let (spawn, calls) = FakeSpawn::new(move |_, piped| {
            assert!(!piped, "audio only has no video pipe");
            Ok(fake_child(None, Arc::clone(&exit_in), Arc::clone(&killed_in)))
        });
        let mut player = Player::new(Box::new(spawn));
        player.play(&audio_req("http://radio.example/a.mp3", 70));
        assert_eq!(player.state(), State::Playing);
        assert!(player.is_active());
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(!calls[0].1);
        let args = &calls[0].0;
        assert!(!args.iter().any(|a| a == "pipe:1"));
        drop(calls);

        // The stream ends on its own.
        *exit.lock().unwrap() = Some(ExitStatus::from_raw(0));
        assert_eq!(player.poll(), None);
        assert_eq!(player.state(), State::Failed(Failure::StreamEnded));
        assert!(!player.is_active());

        // A later stop sets Stopped and is idempotent.
        player.stop();
        assert_eq!(player.state(), State::Stopped);
        player.stop();
        assert_eq!(player.state(), State::Stopped);
    }

    #[test]
    fn video_gets_the_latest_frame_and_switches_to_playing() {
        let (read, mut write) = UnixStream::pair().unwrap();
        let exit = Arc::new(Mutex::new(None));
        let killed = Arc::new(AtomicBool::new(false));
        let exit_in = Arc::clone(&exit);
        let killed_in = Arc::clone(&killed);
        let (spawn, calls) = FakeSpawn::new(move |_, piped| {
            assert!(piped, "video asks for a pipe");
            Ok(fake_child(Some(Box::new(read.try_clone().unwrap())), Arc::clone(&exit_in), Arc::clone(&killed_in)))
        });
        let mut player = Player::new(Box::new(spawn));
        let req = Request {
            url: "https://streams.example/a.m3u8".into(),
            video: Some(Size { width: 2, height: 2 }),
            start_secs: 0,
            volume: 70,
            audio_device: DEFAULT_AUDIO_DEVICE.into(),
        };
        player.play(&req);
        assert_eq!(player.state(), State::Starting);
        assert!(player.is_active());
        assert!(calls.lock().unwrap()[0].1);

        // Three 8-byte frames written before the main loop polls: only the last one is kept.
        write.write_all(&[1u8; 8]).unwrap();
        write.write_all(&[2u8; 8]).unwrap();
        write.write_all(&[3u8; 8]).unwrap();
        let got = wait_until(
            || {
                // Wait until the reader has swallowed all three frames (its last wake byte was written).
                let wake = player.wake_fd().unwrap();
                let mut p = libc::pollfd { fd: wake, events: libc::POLLIN, revents: 0 };
                // SAFETY: one valid pollfd.
                unsafe { libc::poll(&mut p, 1, 20) };
                p.revents & libc::POLLIN != 0
            },
            Duration::from_secs(2),
        );
        assert!(got, "the reader woke the main loop");
        assert_eq!(player.poll(), Some(vec![3u8; 8]));
        assert_eq!(player.state(), State::Playing);
        assert_eq!(player.poll(), None, "older frames were dropped");

        drop(write); // stdout closes while the fake child is still alive
        let failed = wait_until(
            || {
                player.poll();
                player.state() == State::Failed(Failure::PipeClosed)
            },
            Duration::from_secs(2),
        );
        assert!(failed, "closing stdout kills the child and fails the playback");
        assert!(killed.load(Ordering::SeqCst), "ffmpeg was killed when stdout closed");
        assert!(!player.is_active());
    }

    #[test]
    fn stopping_kills_the_child_and_drop_leaves_nothing_running() {
        let exit = Arc::new(Mutex::new(None));
        let killed = Arc::new(AtomicBool::new(false));
        let exit_in = Arc::clone(&exit);
        let killed_in = Arc::clone(&killed);
        let (spawn, _) = FakeSpawn::new(move |_, _| Ok(fake_child(None, Arc::clone(&exit_in), Arc::clone(&killed_in))));
        let mut player = Player::new(Box::new(spawn));
        player.play(&audio_req("http://radio.example/a.mp3", 70));
        assert!(player.is_active());
        player.stop();
        assert!(killed.load(Ordering::SeqCst));
        assert_eq!(player.state(), State::Stopped);
        assert!(!player.is_active());

        // Drop on the quit path also kills a running child.
        killed.store(false, Ordering::SeqCst);
        *exit.lock().unwrap() = None;
        player.play(&audio_req("http://radio.example/b.mp3", 70));
        assert!(player.is_active());
        drop(player);
        assert!(killed.load(Ordering::SeqCst));
    }

    #[test]
    fn starting_a_new_request_stops_the_old_child() {
        let kill_flags: Arc<Mutex<Vec<Arc<AtomicBool>>>> = Arc::new(Mutex::new(Vec::new()));
        let flags_in = Arc::clone(&kill_flags);
        let (spawn, calls) = FakeSpawn::new(move |_, _| {
            let exit = Arc::new(Mutex::new(None));
            let killed = Arc::new(AtomicBool::new(false));
            flags_in.lock().unwrap().push(Arc::clone(&killed));
            Ok(fake_child(None, exit, killed))
        });
        let mut player = Player::new(Box::new(spawn));
        player.play(&audio_req("http://radio.example/a.mp3", 70));
        assert!(player.is_active());
        player.play(&audio_req("http://radio.example/b.mp3", 70));
        assert!(player.is_active(), "the new child is running");
        assert_eq!(player.state(), State::Playing);
        assert_eq!(calls.lock().unwrap().len(), 2);
        let flags = kill_flags.lock().unwrap();
        assert!(flags[0].load(Ordering::SeqCst), "the old child was killed");
        assert!(!flags[1].load(Ordering::SeqCst), "the new child is left alone");
    }
}
