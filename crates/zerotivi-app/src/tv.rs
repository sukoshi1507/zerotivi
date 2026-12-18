// SPDX-License-Identifier: MIT
//! The TV tab's iptv-org list: which country to ask, one worker thread, and only the latest answer kept.
//!
//! The main loop never waits for the network. A request goes to the worker through a channel, the answer comes back
//! through another channel plus a wake pipe so the main loop's `poll` returns at once; when nothing is loading, no
//! thread of ours runs and the main loop sleeps at the shell's pace. Requests queued behind a running transfer are
//! collapsed to the last one, and answers of a superseded request are dropped.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

use zerotivi_core::iptv;
use zerotivi_core::m3u::Entry;
use zerotivi_core::radio;
use zerotivi_ui::i18n::{Lang, Str};

use crate::net::{self, Cache, Error, Fetch};

/// How long the main loop waits for the worker when the app leaves (same bound as the external screen worker).
const SHUTDOWN_WAIT: Duration = Duration::from_millis(2500);

fn two_letters(c: &str) -> bool {
    c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic())
}

/// The region of a locale: `fr_FR.UTF-8` and `fr-FR` give `fr`; a bare language (`fr`) or `C` gives nothing.
fn locale_region(locale: &str) -> Option<&str> {
    let base = locale.split(['.', '@']).next().unwrap_or("");
    let (_, region) = base.split_once(['_', '-'])?;
    let region = region.trim();
    two_letters(region).then_some(region)
}

/// Which iptv-org country list to ask for: `Settings.country` when set, else the region of the system locale,
/// else the usual country of the app language (`fr` → fr, `ja` → jp, `zh` → cn, `en` → us). Always two lower-case
/// letters, so it cannot be anything but a country code.
pub fn country_code(settings_country: Option<&str>, locale: Option<&str>, lang: Lang) -> String {
    if let Some(code) = settings_country.map(str::trim).filter(|c| two_letters(c)) {
        return code.to_ascii_lowercase();
    }
    if let Some(region) = locale.and_then(locale_region) {
        return region.to_ascii_lowercase();
    }
    match lang {
        Lang::Fr => "fr",
        Lang::En => "us",
        Lang::Ja => "jp",
        Lang::Zh => "cn",
    }
    .to_string()
}

/// The locale that gives the country when the settings have none: `LC_ALL` when set, else `LANG`.
pub fn locale_from_env() -> Option<String> {
    ["LC_ALL", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
}

/// Why the TV list could not be shown, as a short notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The network failed or the answer was unreadable.
    NoNetwork,
    /// `curl` is not installed.
    CurlMissing,
    /// The playlist had no usable channel after tidying.
    NoChannels,
}

impl Reason {
    pub fn notice(self) -> Str {
        match self {
            Self::NoNetwork => Str::NoticeNoNetwork,
            Self::CurlMissing => Str::NoticeCurlMissing,
            Self::NoChannels => Str::NoticeNoChannels,
        }
    }

    fn from_error(e: &Error) -> Self {
        match e {
            Error::Net(net::NetError::NotInstalled) => Self::CurlMissing,
            _ => Self::NoNetwork,
        }
    }
}

/// What the worker got: the channels and whether they came from a stale cached copy because the network failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub entries: Vec<Entry>,
    pub stale: bool,
}

enum Cmd {
    Load { generation: u64, list: Request },
    Shutdown,
}

enum Ev {
    Loaded { generation: u64, result: Result<Loaded, Reason> },
}

struct Worker {
    tx: Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

/// One pending TV list request, on a single worker thread.
pub struct Tv {
    worker: Option<Worker>,
    ev_rx: Receiver<Ev>,
    wake_rx: Option<OwnedFd>,
    generation: u64,
    loading: bool,
    dead: bool,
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

/// What the worker is asked for: a TV list of iptv-org or the radio stations of Radio Browser.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Tv(iptv::List),
    Radio(radio::Query),
}

fn load_list(fetch: &dyn Fetch, cache: Option<&Cache>, request: &Request) -> Result<Loaded, Reason> {
    let loaded = match request {
        Request::Tv(list) => net::load_iptv_cached(fetch, cache, list, &iptv::Options::for_screen()),
        Request::Radio(query) => net::load_radio_cached(fetch, cache, query),
    };
    let (entries, stale) = loaded.map_err(|e| Reason::from_error(&e))?;
    if entries.is_empty() {
        return Err(Reason::NoChannels);
    }
    Ok(Loaded { entries, stale })
}

fn spawn_worker(
    fetch: Box<dyn Fetch + Send>,
    cache: Option<Cache>,
    rx: Receiver<Cmd>,
    ev_tx: Sender<Ev>,
    wake: Option<OwnedFd>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("zerotivi-tv".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut latest = match first {
                    Cmd::Load { generation, list } => Some((generation, list)),
                    Cmd::Shutdown => break,
                };
                let mut stop = false;
                // Latest request wins: anything already queued behind this one is collapsed.
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        Cmd::Load { generation, list } => latest = Some((generation, list)),
                        Cmd::Shutdown => {
                            stop = true;
                            break;
                        }
                    }
                }
                if stop {
                    break;
                }
                let Some((generation, list)) = latest else { continue };
                let result = load_list(&*fetch, cache.as_ref(), &list);
                if !emit(&ev_tx, &wake, Ev::Loaded { generation, result }) {
                    break;
                }
            }
        })
        .expect("cannot spawn the TV worker")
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

impl Tv {
    /// Starts the one worker thread. `cancel` must be the flag its fetcher watches (`net::Curl::new`).
    pub fn new(fetch: Box<dyn Fetch + Send>, cache: Option<Cache>, cancel: Arc<AtomicBool>) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let (wake_rx, wake_tx) = match wake_pair() {
            Some((rx, tx)) => (Some(rx), Some(tx)),
            None => (None, None),
        };
        let join = spawn_worker(fetch, cache, cmd_rx, ev_tx, wake_tx);
        Self { worker: Some(Worker { tx: cmd_tx, join: Some(join) }), ev_rx, wake_rx, generation: 0, loading: false, dead: false, cancel }
    }

    /// File descriptor the main loop can poll to wake as soon as the worker answers.
    pub fn wake_fd(&self) -> Option<RawFd> {
        self.wake_rx.as_ref().map(AsRawFd::as_raw_fd)
    }

    /// True while the worker is fetching or an answer has not been polled yet.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Asks for a list (a country or a category). Older requests are superseded.
    pub fn load(&mut self, list: &iptv::List) {
        self.request(Request::Tv(list.clone()));
    }

    /// Asks for radio stations (a country or a genre). Older requests are superseded.
    pub fn load_radio(&mut self, query: &radio::Query) {
        self.request(Request::Radio(query.clone()));
    }

    fn request(&mut self, list: Request) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        let cmd = Cmd::Load { generation: self.generation, list };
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
    pub fn poll(&mut self) -> Option<Result<Loaded, Reason>> {
        self.drain_wake();
        let mut answer = None;
        while let Ok(Ev::Loaded { generation, result }) = self.ev_rx.try_recv() {
            if generation == self.generation {
                self.loading = false;
                answer = Some(result);
            }
        }
        if self.dead {
            self.dead = false;
            self.loading = false;
            return Some(Err(Reason::NoNetwork));
        }
        answer
    }

    fn shutdown_worker(&mut self) {
        self.loading = false;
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

impl Drop for Tv {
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
            let path = std::env::temp_dir().join(format!("zerotivi-tv-test-{}-{tag}-{n}", std::process::id()));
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

    fn playlist(names: &[&str]) -> Vec<u8> {
        let mut s = String::from("#EXTM3U\n");
        for (i, name) in names.iter().enumerate() {
            s.push_str(&format!("#EXTINF:-1 tvg-id=\"c{i}.demo\" group-title=\"Example\",{name}\nhttps://streams.example/{i}\n"));
        }
        s.into_bytes()
    }

    fn cancel() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    fn wait_answer(tv: &mut Tv, limit: Duration) -> Option<Result<Loaded, Reason>> {
        let started = Instant::now();
        loop {
            if let Some(answer) = tv.poll() {
                return Some(answer);
            }
            if started.elapsed() >= limit {
                return None;
            }
            sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_country_comes_from_the_settings_then_the_locale_then_the_language() {
        assert_eq!(country_code(Some("FR"), Some("ja_JP.UTF-8"), Lang::Ja), "fr", "the setting wins");
        assert_eq!(country_code(Some(" be "), None, Lang::En), "be");
        assert_eq!(country_code(None, Some("fr_FR.UTF-8"), Lang::En), "fr");
        assert_eq!(country_code(None, Some("en_US.UTF-8"), Lang::Fr), "us");
        assert_eq!(country_code(None, Some("ja_JP"), Lang::Fr), "jp");
        assert_eq!(country_code(None, Some("zh_CN.UTF-8"), Lang::En), "cn");
        assert_eq!(country_code(None, Some("de-DE"), Lang::En), "de");
        assert_eq!(country_code(None, Some("ja_JP.UTF-8@euro"), Lang::En), "jp");
        // No region in the locale (or C) falls back to the app language.
        for locale in [None, Some(""), Some("C"), Some("POSIX"), Some("fr"), Some("en")] {
            assert_eq!(country_code(None, locale, Lang::En), "us", "{locale:?}");
            assert_eq!(country_code(None, locale, Lang::Fr), "fr", "{locale:?}");
        }
        assert_eq!(country_code(None, None, Lang::Fr), "fr");
        assert_eq!(country_code(None, None, Lang::En), "us");
        assert_eq!(country_code(None, None, Lang::Ja), "jp");
        assert_eq!(country_code(None, None, Lang::Zh), "cn");
        // Settings values that are not two letters are ignored.
        assert_eq!(country_code(Some("france"), None, Lang::En), "us");
        assert_eq!(country_code(Some("f1"), None, Lang::En), "us");
    }

    #[test]
    fn the_worker_fetches_tidies_and_reports_the_list() {
        let dir = TempDir::new("ok");
        let cache = Cache::at(dir.0.clone());
        let fetch = FakeFetch::new(|_| {
            Ok(b"#EXTM3U\n\
                #EXTINF:-1 tvg-id=\"alpha.demo\",Alpha (1080p)\nhttps://streams.example/a1\n\
                #EXTINF:-1 tvg-id=\"alpha.demo\",Alpha (480p)\nhttps://streams.example/a2\n\
                #EXTINF:-1 tvg-id=\"beta.demo\",Beta [Geo-blocked]\nhttps://streams.example/b\n\
                #EXTINF:-1 tvg-id=\"gamma.demo\",Gamma [Not 24/7]\nhttps://streams.example/g\n\
                #EXTINF:-1 tvg-id=\"delta.demo\",Delta\nhttps://streams.example/d\n"
                .to_vec())
        });
        let calls = fetch.calls.clone();
        let mut tv = Tv::new(Box::new(fetch), Some(cache), cancel());
        assert!(!tv.loading());
        assert!(tv.wake_fd().is_some());
        tv.load(&iptv::List::Country("fr".into()));
        assert!(tv.loading());
        let got = wait_answer(&mut tv, Duration::from_secs(2)).expect("an answer").expect("a list");
        assert!(!tv.loading());
        let names: Vec<_> = got.entries.iter().map(|e| e.name.as_str()).collect();
        // Alpha (1080p) is too tall for the 480 ceiling: Alpha (480p) is kept instead; the geo-blocked is dropped
        // and the not-24/7 one is kept.
        assert_eq!(names, ["Alpha (480p)", "Gamma [Not 24/7]", "Delta"]);
        assert!(!got.stale);
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], format!("https://iptv-org.github.io/iptv/countries/fr.m3u {} {}", net::IPTV_MAX_BYTES, net::TIMEOUT_S));
        assert_eq!(tv.poll(), None, "an answer is delivered once");
    }

    #[test]
    fn failures_are_told_apart_as_short_reasons() {
        let bad_fetch = FakeFetch::new(|_| Err(net::NetError::NotInstalled));
        let mut tv = Tv::new(Box::new(bad_fetch), None, cancel());
        tv.load(&iptv::List::Country("fr".into()));
        assert_eq!(wait_answer(&mut tv, Duration::from_secs(2)), Some(Err(Reason::CurlMissing)));
        assert_eq!(Reason::CurlMissing.notice(), Str::NoticeCurlMissing);
        tv.shutdown();

        let offline = FakeFetch::new(|_| Err(net::NetError::Timeout));
        let mut tv = Tv::new(Box::new(offline), None, cancel());
        tv.load(&iptv::List::Country("fr".into()));
        assert_eq!(wait_answer(&mut tv, Duration::from_secs(2)), Some(Err(Reason::NoNetwork)));
        assert_eq!(Reason::NoNetwork.notice(), Str::NoticeNoNetwork);
        tv.shutdown();

        let empty = FakeFetch::new(|_| Ok(b"#EXTM3U\n#EXTINF:-1,Only [Geo-blocked]\nhttps://streams.example/x\n".to_vec()));
        let mut tv = Tv::new(Box::new(empty), None, cancel());
        tv.load(&iptv::List::Country("fr".into()));
        assert_eq!(wait_answer(&mut tv, Duration::from_secs(2)), Some(Err(Reason::NoChannels)));
        assert_eq!(Reason::NoChannels.notice(), Str::NoticeNoChannels);
        tv.shutdown();
    }

    #[test]
    fn a_stale_cached_copy_is_reported_when_the_network_fails() {
        let dir = TempDir::new("stale");
        let now = Arc::new(AtomicU64::new(1_000));
        let clock_now = Arc::clone(&now);
        let cache = Cache::with_clock(dir.0.clone(), move || clock_now.load(Ordering::SeqCst));
        let failing = Arc::new(AtomicBool::new(false));
        let fail_flag = Arc::clone(&failing);
        let fetch = FakeFetch::new(move |_| {
            if fail_flag.load(Ordering::SeqCst) {
                Err(net::NetError::Http("503".into()))
            } else {
                Ok(playlist(&["Cached One (480p)"]))
            }
        });
        let mut tv = Tv::new(Box::new(fetch), Some(cache), cancel());
        tv.load(&iptv::List::Country("be".into()));
        let first = wait_answer(&mut tv, Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!((first.entries.len(), first.stale), (1, false));

        now.store(1_000 + net::PLAYLIST_MAX_AGE_S, Ordering::SeqCst);
        failing.store(true, Ordering::SeqCst);
        tv.load(&iptv::List::Country("be".into()));
        let second = wait_answer(&mut tv, Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!((second.entries.len(), second.stale), (1, true));
        assert_eq!(second.entries[0].name, "Cached One (480p)");
    }

    #[test]
    fn only_the_latest_request_answers() {
        let (lock, signal) = (Mutex::new(false), Condvar::new());
        let entered = Arc::new(AtomicBool::new(false));
        let entered_in_fetch = Arc::clone(&entered);
        let gate = Arc::new((lock, signal));
        let gate_in_fetch = Arc::clone(&gate);
        let fetch = FakeFetch::new(move |url| {
            if url.ends_with("/fr.m3u") {
                let (lock, signal) = &*gate_in_fetch;
                let mut open = lock.lock().unwrap();
                entered_in_fetch.store(true, Ordering::SeqCst);
                signal.notify_all();
                while !*open {
                    open = signal.wait(open).unwrap();
                }
                Ok(playlist(&["From France (480p)"]))
            } else {
                Ok(playlist(&["From Belgium (480p)"]))
            }
        });
        let calls = fetch.calls.clone();
        let mut tv = Tv::new(Box::new(fetch), None, cancel());
        tv.load(&iptv::List::Country("fr".into()));
        let (lock, signal) = &*gate;
        let mut open = lock.lock().unwrap();
        while !entered.load(Ordering::SeqCst) {
            open = signal.wait(open).unwrap();
        }
        tv.load(&iptv::List::Country("be".into()));
        *open = true;
        signal.notify_all();
        drop(open);

        let got = wait_answer(&mut tv, Duration::from_secs(2)).expect("an answer").expect("a list");
        assert_eq!(got.entries[0].name, "From Belgium (480p)");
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
        let mut tv = Tv::new(Box::new(fetch), None, Arc::clone(&flag));
        tv.load(&iptv::List::Country("fr".into()));
        let started = Instant::now();
        while !entered_wait.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(2) {
            sleep(Duration::from_millis(2));
        }
        assert!(entered.load(Ordering::SeqCst), "the fake fetch started");
        let leaving = Instant::now();
        tv.shutdown();
        assert!(leaving.elapsed() < SHUTDOWN_WAIT, "shutdown took {:?}", leaving.elapsed());
        assert!(flag.load(Ordering::SeqCst));
        assert!(!tv.loading());
        assert!(tv.worker.is_none());
    }
}
