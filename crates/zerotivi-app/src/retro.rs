// SPDX-License-Identifier: MIT
//! The Retro tab's programmes: for the selected channel only, the Archive search runs on one worker thread (with the
//! disk cache of `net.rs`) and the deterministic schedule of `zerotivi_core::retro` is built from the answer.
//!
//! Nothing is fetched at start and the 49 channels are never fetched together. Like `tv.rs`, the main loop never waits
//! for the network: a request goes to the worker through a channel, the answer comes back through another channel
//! plus a wake pipe so the main loop's `poll` returns at once. Requests queued behind a running transfer are collapsed
//! to the last one, and answers of a superseded request are dropped.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

use zerotivi_core::retro::{self, Channel, Schedule};
use zerotivi_ui::i18n::Str;

use crate::net::{self, Cache, Error, Fetch};

/// How long the main loop waits for the worker when the app leaves (same bound as the other workers).
const SHUTDOWN_WAIT: Duration = Duration::from_millis(2500);
/// The Archive search asks for the 400 most watched results (docs/SPEC.md §7).
pub const SEARCH_ROWS: usize = 400;
/// Lengths learned while watching, under the cache folder (`id<TAB>seconds` lines of `retro.rs`).
const LEARNED_FILE: &str = "retro_learned.txt";

/// Why the Retro schedule could not be built, as a short notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The network failed or the answer was unreadable.
    NoNetwork,
    /// `curl` is not installed.
    CurlMissing,
    /// The search found no programme.
    NoProgrammes,
}

impl Reason {
    pub fn notice(self) -> Str {
        match self {
            Self::NoNetwork => Str::NoticeNoNetwork,
            Self::CurlMissing => Str::NoticeCurlMissing,
            Self::NoProgrammes => Str::NoticeNoProgrammes,
        }
    }

    fn from_error(e: &Error) -> Self {
        match e {
            Error::Net(net::NetError::NotInstalled) => Self::CurlMissing,
            _ => Self::NoNetwork,
        }
    }
}

/// The answer for one channel: its index in `Content.retro` and the schedule or the short reason it could not be made.
pub struct RetroAnswer {
    pub index: usize,
    pub result: Result<Schedule, Reason>,
}

/// The address of the programme to play and where in it to start (the clock says how much is already played).
pub struct Resolved {
    pub url: String,
    pub offset: u32,
}

/// The answer to a [`Retro::resolve`] request.
pub struct ResolveAnswer {
    pub index: usize,
    pub result: Result<Resolved, Reason>,
}

enum Cmd {
    Load { generation: u64, index: usize, channel: Channel },
    Resolve { index: usize, id: String, offset: u32 },
    Shutdown,
}

enum Ev {
    Loaded { generation: u64, answer: RetroAnswer },
    Resolved(ResolveAnswer),
}

struct Worker {
    tx: Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

/// One pending Retro schedule request, on a single worker thread.
pub struct Retro {
    worker: Option<Worker>,
    ev_rx: Receiver<Ev>,
    wake_rx: Option<OwnedFd>,
    generation: u64,
    loading: bool,
    dead: bool,
    pending: Option<usize>,
    /// A [`Retro::resolve`] request is in the worker or its answer is waiting.
    resolving: bool,
    resolved: Option<ResolveAnswer>,
    cancel: Arc<AtomicBool>,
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

fn emit(tx: &Sender<Ev>, wake: &Option<OwnedFd>, ev: Ev) -> bool {
    if tx.send(ev).is_err() {
        return false;
    }
    if let Some(fd) = wake {
        let byte = 1u8;
        // SAFETY: one valid byte in scope, non-blocking write to our own pipe; a full pipe is already readable.
        let _ = unsafe { libc::write(fd.as_raw_fd(), std::ptr::from_ref(&byte).cast(), 1) };
    }
    true
}

fn learned_durations(cache: Option<&Cache>) -> HashMap<String, u32> {
    cache
        .and_then(|c| std::fs::read_to_string(c.dir().join(LEARNED_FILE)).ok())
        .map(|text| retro::learned_from_str(&text))
        .unwrap_or_default()
}

/// Search, fixed order for the channel's name, learned lengths, then the clock-driven schedule.
fn load_schedule(fetch: &dyn Fetch, cache: Option<&Cache>, channel: &Channel) -> Result<Schedule, Reason> {
    let progs = net::search_archive_cached(fetch, cache, &channel.query, SEARCH_ROWS).map_err(|e| Reason::from_error(&e))?;
    let mut progs = retro::arrange(&channel.name, progs);
    retro::apply_learned(&mut progs, &learned_durations(cache));
    Schedule::new(progs).ok_or(Reason::NoProgrammes)
}

/// The download address of the programme `id` (the small copy: the built-in screen is 320x170).
fn resolve(fetch: &dyn Fetch, cache: Option<&Cache>, id: &str, offset: u32) -> Result<Resolved, Reason> {
    let cache = cache.ok_or(Reason::NoNetwork)?;
    let url = net::resolve_archive_file(fetch, cache, id, zerotivi_core::archive::Quality::Small).map_err(|e| Reason::from_error(&e))?;
    Ok(Resolved { url, offset })
}

fn spawn_worker(
    fetch: Box<dyn Fetch + Send>,
    cache: Option<Cache>,
    rx: Receiver<Cmd>,
    ev_tx: Sender<Ev>,
    wake: Option<OwnedFd>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("zerotivi-retro".into())
        .spawn(move || {
            // Resolve requests met while collapsing the loads wait here: none is dropped.
            let mut later: std::collections::VecDeque<Cmd> = std::collections::VecDeque::new();
            loop {
                let first = match later.pop_front() {
                    Some(c) => c,
                    None => match rx.recv() {
                        Ok(c) => c,
                        Err(_) => break,
                    },
                };
                match first {
                    Cmd::Shutdown => break,
                    Cmd::Resolve { index, id, offset } => {
                        let result = resolve(&*fetch, cache.as_ref(), &id, offset);
                        if !emit(&ev_tx, &wake, Ev::Resolved(ResolveAnswer { index, result })) {
                            break;
                        }
                    }
                    Cmd::Load { generation, index, channel } => {
                        let mut latest = (generation, index, channel);
                        let mut stop = false;
                        // Latest load wins: anything already queued behind this one is collapsed.
                        while let Ok(cmd) = rx.try_recv() {
                            match cmd {
                                Cmd::Load { generation, index, channel } => latest = (generation, index, channel),
                                Cmd::Resolve { .. } => later.push_back(cmd),
                                Cmd::Shutdown => {
                                    stop = true;
                                    break;
                                }
                            }
                        }
                        if stop {
                            break;
                        }
                        let (generation, index, channel) = latest;
                        let result = load_schedule(&*fetch, cache.as_ref(), &channel);
                        if !emit(&ev_tx, &wake, Ev::Loaded { generation, answer: RetroAnswer { index, result } }) {
                            break;
                        }
                    }
                }
            }
        })
        .expect("cannot spawn the Retro worker")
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

impl Retro {
    /// Starts the one worker thread. `cancel` must be the flag its fetcher watches (`net::Curl::new`).
    pub fn new(fetch: Box<dyn Fetch + Send>, cache: Option<Cache>, cancel: Arc<AtomicBool>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let (wake_rx, wake_tx) = match wake_pair() {
            Some((rx, tx)) => (Some(rx), Some(tx)),
            None => (None, None),
        };
        let join = spawn_worker(fetch, cache, cmd_rx, ev_tx, wake_tx);
        Self {
            worker: Some(Worker { tx: cmd_tx, join: Some(join) }),
            ev_rx,
            wake_rx,
            generation: 0,
            loading: false,
            dead: false,
            pending: None,
            resolving: false,
            resolved: None,
            cancel,
        }
    }

    /// File descriptor the main loop can poll to wake as soon as the worker answers.
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// True while the worker is fetching or an answer has not been polled yet.
    pub fn loading(&self) -> bool {
        self.loading || self.resolving
    }

    /// Asks for the address of programme `id` of the channel at `index`, to start `offset` seconds in.
    pub fn resolve(&mut self, index: usize, id: &str, offset: u32) {
        self.resolving = true;
        let cmd = Cmd::Resolve { index, id: id.to_string(), offset };
        if !self.worker.as_ref().is_some_and(|w| w.tx.send(cmd).is_ok()) {
            self.resolving = false;
            self.resolved = Some(ResolveAnswer { index, result: Err(Reason::NoNetwork) });
        }
    }

    /// The answer to the last [`Retro::resolve`], once it has arrived (call [`Retro::poll`] first).
    pub fn take_resolved(&mut self) -> Option<ResolveAnswer> {
        self.resolved.take()
    }

    /// Asks for the schedule of the Retro channel at `index`. Older requests are superseded.
    pub fn load(&mut self, index: usize, channel: &Channel) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.pending = Some(index);
        let cmd = Cmd::Load { generation: self.generation, index, channel: channel.clone() };
        let sent = self.worker.as_ref().is_some_and(|w| w.tx.send(cmd).is_ok());
        if !sent {
            self.dead = true;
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

    /// The answer to the current request, if it has arrived. Answers to older requests are dropped.
    pub fn poll(&mut self) -> Option<RetroAnswer> {
        self.drain_wake();
        let mut answer = None;
        while let Ok(ev) = self.ev_rx.try_recv() {
            match ev {
                Ev::Loaded { generation, answer: got } => {
                    if generation == self.generation {
                        self.loading = false;
                        self.pending = None;
                        answer = Some(got);
                    }
                }
                Ev::Resolved(got) => {
                    self.resolving = false;
                    self.resolved = Some(got);
                }
            }
        }
        if answer.is_none() && self.dead {
            self.dead = false;
            if self.loading {
                self.loading = false;
                let index = self.pending.take().unwrap_or(0);
                return Some(RetroAnswer { index, result: Err(Reason::NoNetwork) });
            }
        }
        answer
    }

    fn shutdown_worker(&mut self) {
        self.loading = false;
        self.resolving = false;
        self.cancel.store(true, Ordering::SeqCst);
        let Some(worker) = self.worker.take() else { return };
        let Worker { tx, mut join } = worker;
        let _ = tx.send(Cmd::Shutdown);
        drop(tx);
        if let Some(handle) = join.take() {
            join_bounded(handle, SHUTDOWN_WAIT);
        }
    }

    /// Stops the worker when the app leaves: a running `curl` is killed (the cancel flag) and the join is bounded.
    pub fn shutdown(&mut self) {
        self.shutdown_worker();
    }
}

impl Drop for Retro {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Condvar, Mutex};

    type Getter = Box<dyn Fn(&str) -> Result<Vec<u8>, net::NetError> + Send + Sync>;

    struct FakeFetch {
        calls: Arc<Mutex<Vec<String>>>,
        get: Getter,
    }

    impl FakeFetch {
        fn new(get: impl Fn(&str) -> Result<Vec<u8>, net::NetError> + Send + Sync + 'static) -> Self {
            Self { calls: Arc::new(Mutex::new(Vec::new())), get: Box::new(get) }
        }
    }

    impl Fetch for FakeFetch {
        fn get(&self, url: &str, max_bytes: u64, timeout_s: u32) -> Result<Vec<u8>, net::NetError> {
            self.calls.lock().unwrap().push(format!("{url} {max_bytes} {timeout_s}"));
            (self.get)(url)
        }
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("zerotivi-retro-test-{}-{tag}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn channel(name: &str, query: &str) -> Channel {
        Channel { name: name.into(), group: "TV".into(), query: query.into() }
    }

    fn cancel() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn wait_answer(retro: &mut Retro, limit: Duration) -> Option<RetroAnswer> {
        let started = Instant::now();
        loop {
            if let Some(answer) = retro.poll() {
                return Some(answer);
            }
            if started.elapsed() >= limit {
                return None;
            }
            sleep(Duration::from_millis(2));
        }
    }

    const SEARCH: &str = r#"{"response":{"numFound":3,"start":0,"docs":[
      {"identifier":"popeye","title":"Patriotic Popeye","runtime":"6:00"},
      {"identifier":"clocks","title":"Silent Clocks","runtime":"0:45"},
      {"identifier":"rocket","title":"Rocket Pioneers","runtime":"8:30"}
    ]}}"#;

    #[test]
    fn the_worker_builds_the_deterministic_schedule_of_the_selected_channel_only() {
        let dir = TempDir::new("ok");
        let cache = Cache::at(dir.0.clone());
        let fetch = FakeFetch::new(|_| Ok(SEARCH.as_bytes().to_vec()));
        let calls = fetch.calls.clone();
        let mut retro = Retro::new(Box::new(fetch), Some(cache), cancel());
        assert!(!retro.loading());
        assert!(retro.wake_fd().is_some());
        retro.load(7, &channel("Cartoon Classics", "collection:classic_cartoons"));
        assert!(retro.loading());
        let answer = wait_answer(&mut retro, Duration::from_secs(2)).expect("an answer");
        assert!(!retro.loading());
        assert_eq!(answer.index, 7);
        let schedule = answer.result.expect("a schedule");
        assert_eq!(schedule.len(), 3);
        // Same order and clock as the pure core functions.
        let progs = retro::arrange(
            "Cartoon Classics",
            vec![
                retro::Programme { id: "popeye".into(), title: "Patriotic Popeye".into(), secs: 360 },
                retro::Programme { id: "clocks".into(), title: "Silent Clocks".into(), secs: 45 },
                retro::Programme { id: "rocket".into(), title: "Rocket Pioneers".into(), secs: 510 },
            ],
        );
        let expected = Schedule::new(progs).unwrap();
        for dt in [0, 1, 44, 45, 404, 405, 914, 915, 2000] {
            let t = retro::EPOCH + dt;
            assert_eq!(schedule.at(t), expected.at(t), "at +{dt}s");
        }
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "only the selected channel was asked");
        assert!(calls[0].contains("advancedsearch.php"), "{}", calls[0]);
        assert!(calls[0].contains("classic_cartoons"), "{}", calls[0]);
        assert!(calls[0].contains("rows=400"), "{}", calls[0]);
        assert!(calls[0].ends_with(&format!(" {} {}", net::ARCHIVE_SEARCH_MAX_BYTES, net::TIMEOUT_S)), "{}", calls[0]);
    }

    #[test]
    fn a_programme_is_resolved_to_its_download_address_with_the_start_offset() {
        let dir = TempDir::new("resolve");
        let files = r#"{"result":[{"name":"popeye.mp4","format":"512Kb MPEG4","width":"320"},{"name":"popeye.ogv","format":"Ogg Video"}]}"#;
        let fetch =
            FakeFetch::new(
                move |u| {
                    if u.contains("/metadata/popeye") {
                        Ok(files.as_bytes().to_vec())
                    } else {
                        Err(net::NetError::Io("x".into()))
                    }
                },
            );
        let calls = fetch.calls.clone();
        let mut retro = Retro::new(Box::new(fetch), Some(Cache::at(dir.0.clone())), cancel());
        retro.resolve(3, "popeye", 125);
        assert!(retro.loading());
        let started = Instant::now();
        let answer = loop {
            retro.poll();
            if let Some(a) = retro.take_resolved() {
                break a;
            }
            assert!(started.elapsed() < Duration::from_secs(2), "no answer");
            sleep(Duration::from_millis(2));
        };
        assert!(!retro.loading());
        assert_eq!(answer.index, 3);
        let Ok(r) = answer.result else { panic!("an address") };
        assert_eq!(r.offset, 125);
        assert!(r.url.ends_with("/download/popeye/popeye.mp4"), "{}", r.url);
        assert_eq!(calls.lock().unwrap().len(), 1);

        retro.resolve(4, "unknown", 0);
        let started = Instant::now();
        let failed = loop {
            retro.poll();
            if let Some(a) = retro.take_resolved() {
                break a;
            }
            assert!(started.elapsed() < Duration::from_secs(2), "no answer");
            sleep(Duration::from_millis(2));
        };
        assert!(matches!(failed.result, Err(Reason::NoNetwork)));
    }

    #[test]
    fn the_disk_cache_answers_a_second_request_without_the_network() {
        let dir = TempDir::new("cache");
        let cache = Cache::at(dir.0.clone());
        let fetch = FakeFetch::new(|_| Ok(SEARCH.as_bytes().to_vec()));
        let calls = fetch.calls.clone();
        let mut retro = Retro::new(Box::new(fetch), Some(cache), cancel());
        let ch = channel("Quiz Night", "collection:classic_tv AND subject:(game show OR quiz)");
        retro.load(0, &ch);
        assert!(wait_answer(&mut retro, Duration::from_secs(2)).unwrap().result.is_ok());
        retro.load(0, &ch);
        assert!(wait_answer(&mut retro, Duration::from_secs(2)).unwrap().result.is_ok());
        assert_eq!(calls.lock().unwrap().len(), 1, "the second request uses the cached JSON");
    }

    #[test]
    fn learned_lengths_in_the_cache_replace_the_archives_before_building_the_schedule() {
        let dir = TempDir::new("learned");
        std::fs::write(dir.0.join(LEARNED_FILE), "popeye\t999\n").unwrap();
        let cache = Cache::at(dir.0.clone());
        let fetch = FakeFetch::new(|_| Ok(SEARCH.as_bytes().to_vec()));
        let mut retro = Retro::new(Box::new(fetch), Some(cache), cancel());
        retro.load(0, &channel("Cartoon Classics", "collection:classic_cartoons"));
        let schedule = wait_answer(&mut retro, Duration::from_secs(2)).unwrap().result.unwrap();
        let popeye = (0..schedule.len()).find(|&i| schedule.programme(i).id == "popeye").unwrap();
        assert_eq!(schedule.programme(popeye).secs, 999);
        assert_eq!(schedule.cycle_secs(), 999 + 45 + 510);
    }

    #[test]
    fn failures_are_told_apart_as_short_reasons() {
        let missing = FakeFetch::new(|_| Err(net::NetError::NotInstalled));
        let mut retro = Retro::new(Box::new(missing), None, cancel());
        retro.load(0, &channel("A", "q"));
        let answer = wait_answer(&mut retro, Duration::from_secs(2)).unwrap();
        assert!(matches!(answer.result, Err(Reason::CurlMissing)));
        assert_eq!(Reason::CurlMissing.notice(), Str::NoticeCurlMissing);
        retro.shutdown();

        let offline = FakeFetch::new(|_| Err(net::NetError::Timeout));
        let mut retro = Retro::new(Box::new(offline), None, cancel());
        retro.load(2, &channel("A", "q"));
        let answer = wait_answer(&mut retro, Duration::from_secs(2)).unwrap();
        assert_eq!(answer.index, 2);
        assert!(matches!(answer.result, Err(Reason::NoNetwork)));
        assert_eq!(Reason::NoNetwork.notice(), Str::NoticeNoNetwork);
        retro.shutdown();

        let empty = FakeFetch::new(|_| Ok(br#"{"response":{"docs":[]}}"#.to_vec()));
        let mut retro = Retro::new(Box::new(empty), None, cancel());
        retro.load(0, &channel("A", "q"));
        assert!(matches!(wait_answer(&mut retro, Duration::from_secs(2)).unwrap().result, Err(Reason::NoProgrammes)));
        assert_eq!(Reason::NoProgrammes.notice(), Str::NoticeNoProgrammes);
        retro.shutdown();
    }

    #[test]
    fn only_the_latest_request_answers() {
        let (lock, signal) = (Mutex::new(false), Condvar::new());
        let entered = Arc::new(AtomicBool::new(false));
        let entered_in_fetch = Arc::clone(&entered);
        let gate = Arc::new((lock, signal));
        let gate_in_fetch = Arc::clone(&gate);
        let fetch = FakeFetch::new(move |url| {
            if url.contains("alpha") {
                let (lock, signal) = &*gate_in_fetch;
                let mut open = lock.lock().unwrap();
                entered_in_fetch.store(true, Ordering::SeqCst);
                signal.notify_all();
                while !*open {
                    open = signal.wait(open).unwrap();
                }
                Ok(br#"{"response":{"docs":[{"identifier":"a","title":"Alpha","runtime":"1:00"}]}}"#.to_vec())
            } else {
                Ok(br#"{"response":{"docs":[{"identifier":"b","title":"Beta","runtime":"2:00"}]}}"#.to_vec())
            }
        });
        let calls = fetch.calls.clone();
        let mut retro = Retro::new(Box::new(fetch), None, cancel());
        retro.load(0, &channel("One", "alpha"));
        let (lock, signal) = &*gate;
        let mut open = lock.lock().unwrap();
        while !entered.load(Ordering::SeqCst) {
            open = signal.wait(open).unwrap();
        }
        retro.load(1, &channel("Two", "beta"));
        *open = true;
        signal.notify_all();
        drop(open);

        let answer = wait_answer(&mut retro, Duration::from_secs(2)).expect("an answer");
        assert_eq!(answer.index, 1);
        let schedule = answer.result.expect("a schedule");
        assert_eq!(schedule.programme(schedule.at(retro::EPOCH).index).id, "b");
        assert_eq!(calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn shutdown_sets_the_cancel_flag_and_joins_within_the_bound() {
        let flag = cancel();
        let seen = Arc::clone(&flag);
        let entered = Arc::new(AtomicBool::new(false));
        let entered_in_fetch = Arc::clone(&entered);
        let fetch = FakeFetch::new(move |_| {
            entered_in_fetch.store(true, Ordering::SeqCst);
            let started = Instant::now();
            while !seen.load(Ordering::SeqCst) {
                if started.elapsed() >= Duration::from_secs(10) {
                    return Err(net::NetError::Timeout);
                }
                sleep(Duration::from_millis(5));
            }
            Err(net::NetError::Io("cancelled".into()))
        });
        let entered_wait = Arc::clone(&entered);
        let mut retro = Retro::new(Box::new(fetch), None, Arc::clone(&flag));
        retro.load(0, &channel("A", "q"));
        let started = Instant::now();
        while !entered_wait.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(2) {
            sleep(Duration::from_millis(2));
        }
        assert!(entered.load(Ordering::SeqCst), "the fake fetch started");
        let leaving = Instant::now();
        retro.shutdown();
        assert!(leaving.elapsed() < SHUTDOWN_WAIT, "shutdown took {:?}", leaving.elapsed());
        assert!(flag.load(Ordering::SeqCst));
        assert!(!retro.loading());
        assert!(retro.worker.is_none());
    }
}
