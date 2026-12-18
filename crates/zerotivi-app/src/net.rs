// SPDX-License-Identifier: MIT
//! Network and disk cache for ZeroTivi.
//!
//! There is no HTTP client here: every transfer is an external `curl` child with fixed flags, a size limit, a time
//! limit and no shell (the validated address is one argument). The cached copies live under `$XDG_CACHE_HOME/zerotivi`
//! (else `~/.cache/zerotivi`), keyed by a stable hash of the URL and written atomically. A failed transfer falls back
//! to the cached copy even when it is stale, and says so.

#![allow(dead_code)] // wired into the screens as they are added

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zerotivi_core::retro::Programme;
use zerotivi_core::{archive, iptv, m3u, radio};

/// Longest wait for one transfer, redirects included.
pub const TIMEOUT_S: u32 = 20;
/// Largest playlist accepted (a country list is about 60 KiB, a category about 250 KiB; the full index is 3 MiB).
pub const IPTV_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Largest Radio Browser answer accepted (100 stations are about 100 KiB).
pub const RADIO_MAX_BYTES: u64 = 1024 * 1024;
/// How long a Radio Browser answer is kept (stations change slowly, the votes order barely moves).
pub const RADIO_MAX_AGE_S: u64 = 24 * 3600;
/// Largest Archive search answer accepted.
pub const ARCHIVE_SEARCH_MAX_BYTES: u64 = 512 * 1024;
/// Largest Archive metadata answer accepted.
pub const ARCHIVE_METADATA_MAX_BYTES: u64 = 1024 * 1024;
/// A playlist is kept a day.
pub const PLAYLIST_MAX_AGE_S: u64 = 24 * 3600;
/// An Archive search answer is kept an hour.
pub const ARCHIVE_SEARCH_MAX_AGE_S: u64 = 3600;
/// An Archive metadata (file list) answer is kept a day.
pub const ARCHIVE_METADATA_MAX_AGE_S: u64 = 24 * 3600;

/// Why a transfer or a cache lookup failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetError {
    /// `curl` is not in `PATH`.
    NotInstalled,
    /// The transfer took longer than allowed.
    Timeout,
    /// The answer is larger than the allowed size.
    TooBig,
    /// The server answered with an HTTP error; the text is the status it gave.
    Http(String),
    /// A refused address, a failed process or read, or a cancelled transfer.
    Io(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("curl is not installed"),
            Self::Timeout => f.write_str("the server did not answer in time"),
            Self::TooBig => f.write_str("the answer is too big"),
            Self::Http(status) => write!(f, "the server answered HTTP {status}"),
            Self::Io(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for NetError {}

/// One transfer: the bytes of a GET, or a short error. Implementations must not use a shell.
pub trait Fetch {
    /// Fetches `url`, refusing answers larger than `max_bytes` and giving up after `timeout_s` seconds.
    fn get(&self, url: &str, max_bytes: u64, timeout_s: u32) -> Result<Vec<u8>, NetError>;
}

/// An address `curl` may be given: http or https, without whitespace or control characters.
/// `m3u::is_stream_url` also accepts rtmp, which is for the player, not for fetching.
fn valid_http_url(url: &str) -> bool {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    matches!(rest, Some(r) if !r.is_empty())
        && url == url.trim()
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && m3u::is_stream_url(url)
}

/// Runs `curl` as a child process. The cancel flag is checked while waiting: when the app is told to quit, the child
/// is killed and `get` returns promptly.
pub struct Curl {
    cancel: Arc<AtomicBool>,
    program: OsString,
}

impl Curl {
    /// A fetcher whose child is killed when `cancel` becomes true.
    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self { cancel, program: OsString::from("curl") }
    }
}

impl Fetch for Curl {
    fn get(&self, url: &str, max_bytes: u64, timeout_s: u32) -> Result<Vec<u8>, NetError> {
        if !valid_http_url(url) {
            return Err(NetError::Io("refused address: only http and https are fetched".into()));
        }
        if self.cancel.load(Ordering::SeqCst) {
            return Err(NetError::Io("cancelled".into()));
        }
        let timeout_s = timeout_s.max(1);
        let max_time = timeout_s.to_string();
        let max_filesize = max_bytes.to_string();
        let mut child = Command::new(&self.program)
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--location",
                "--max-redirs",
                "3",
                "--proto",
                "=https,http",
                "--proto-redir",
                "=https,http",
                "--max-time",
                &max_time,
                "--connect-timeout",
                "5",
                "--max-filesize",
                &max_filesize,
            ])
            .arg("--url")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => NetError::NotInstalled,
                _ => NetError::Io(format!("cannot start curl: {e}")),
            })?;

        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let over = Arc::new(AtomicBool::new(false));
        let over_reader = Arc::clone(&over);
        let out_thread = thread::spawn(move || read_capped(stdout, max_bytes, &over_reader));
        let err_thread = thread::spawn(move || read_stderr(stderr, 4096));

        let started = Instant::now();
        // curl's --max-time does the real cut; the extra wait lets it report its own timeout (exit 28).
        let deadline = Duration::from_secs(u64::from(timeout_s) + 2);
        let exit = loop {
            if let Some(status) = child.try_wait().map_err(|e| NetError::Io(format!("waiting for curl: {e}")))? {
                break Ok(status);
            }
            if over.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(NetError::TooBig);
            }
            if self.cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                break Err(NetError::Io("cancelled".into()));
            }
            if started.elapsed() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break Err(NetError::Timeout);
            }
            thread::sleep(Duration::from_millis(20));
        };

        let data = out_thread.join().unwrap_or_else(|_| Err(std::io::Error::other("curl output reader stopped")));
        let stderr = err_thread.join().unwrap_or_default();
        let status = exit?;
        if over.load(Ordering::SeqCst) {
            return Err(NetError::TooBig);
        }
        let data = data.map_err(|e| NetError::Io(format!("reading curl output: {e}")))?;
        if status.success() {
            if data.len() as u64 > max_bytes {
                return Err(NetError::TooBig);
            }
            return Ok(data);
        }
        match status.code() {
            Some(28) => Err(NetError::Timeout),
            Some(63) => Err(NetError::TooBig),
            Some(22) => {
                Err(NetError::Http(curl_http_status(&stderr).unwrap_or_else(|| if stderr.is_empty() { "error".into() } else { stderr })))
            }
            Some(code) => {
                if stderr.contains("Maximum file size exceeded") {
                    Err(NetError::TooBig)
                } else if stderr.is_empty() {
                    Err(NetError::Io(format!("curl exited with status {code}")))
                } else {
                    Err(NetError::Io(stderr))
                }
            }
            None => Err(NetError::Io(if stderr.is_empty() { "curl was stopped by a signal".into() } else { stderr })),
        }
    }
}

/// Reads at most `max_bytes`; one byte more sets `over` and stops reading (the caller then kills the child).
fn read_capped(mut r: impl Read, max_bytes: u64, over: &AtomicBool) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    let mut total: u64 = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > max_bytes {
            over.store(true, Ordering::SeqCst);
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

/// Drains the pipe keeping only the first `limit` bytes (without it a full stderr pipe could block the child).
fn read_stderr(mut r: impl Read, limit: usize) -> String {
    let mut out = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match r.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(n);
                    out.extend_from_slice(&chunk[..take]);
                }
            }
        }
    }
    String::from_utf8_lossy(&out).trim().to_string()
}

/// The status text of curl's `returned error:` line, e.g. `404`.
fn curl_http_status(stderr: &str) -> Option<String> {
    let at = stderr.find("returned error:")?;
    let rest = stderr[at + "returned error:".len()..].trim();
    let text = rest.lines().next()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// One cache lookup or transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The network failed and this copy is older than the allowed age.
    pub stale: bool,
}

const CACHE_HEADER: &[u8] = b"zerotivi-cache 1 ";
static CACHE_TMP: AtomicU64 = AtomicU64::new(0);

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Copies of fetched URLs on disk, under `dir` (normally `~/.cache/zerotivi`).
#[derive(Clone)]
pub struct Cache {
    dir: PathBuf,
    clock: Clock,
}

impl Cache {
    /// The cache under `$XDG_CACHE_HOME/zerotivi` (else `~/.cache/zerotivi`), with the system clock.
    pub fn from_env() -> Option<Self> {
        cache_dir_from_env().map(Self::at)
    }

    /// A cache in `dir`, with the system clock.
    pub fn at(dir: PathBuf) -> Self {
        Self::with_clock(dir, system_now)
    }

    /// A cache in `dir`, with a clock returning Unix seconds (injected for tests and age checks).
    pub fn with_clock(dir: PathBuf, clock: impl Fn() -> u64 + Send + Sync + 'static) -> Self {
        Self { dir, clock: Arc::new(clock) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Stable filename stem for a URL: FNV-1a 64-bit in hex (unlike `DefaultHasher`, it does not change between runs).
    pub fn key(url: &str) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in url.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    fn path(&self, url: &str) -> PathBuf {
        self.dir.join(format!("{}.cache", Self::key(url)))
    }

    fn read_entry(&self, url: &str) -> Option<(u64, Vec<u8>)> {
        let raw = fs::read(self.path(url)).ok()?;
        decode_entry(&raw)
    }

    /// The cached copy when it is younger than `max_age_s`.
    pub fn get_fresh(&self, url: &str, max_age_s: u64) -> Option<Vec<u8>> {
        let (saved_at, data) = self.read_entry(url)?;
        is_fresh(saved_at, (self.clock)(), max_age_s).then_some(data)
    }

    /// The cached copy whatever its age.
    pub fn get_stale(&self, url: &str) -> Option<Vec<u8>> {
        self.read_entry(url).map(|(_, data)| data)
    }

    /// Writes a copy atomically: a temporary file in the same folder, then a rename over the final name.
    pub fn put(&self, url: &str, data: &[u8]) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("cache folder: {e}"))?;
        let raw = encode_entry((self.clock)(), data);
        let path = self.path(url);
        let tmp = self.dir.join(format!(".{}.{}.{}.tmp", Self::key(url), std::process::id(), CACHE_TMP.fetch_add(1, Ordering::Relaxed)));
        let written = (|| -> std::io::Result<()> {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&raw)?;
            file.flush()?;
            drop(file);
            fs::rename(&tmp, &path)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.map_err(|e| format!("cache write: {e}"))
    }

    /// A fresh cached copy if there is one, else the network. If the transfer fails, any cached copy (even stale) is
    /// returned with `stale: true`; with no copy at all the error is returned. Cache write failures are ignored.
    pub fn get_or_fetch(&self, fetch: &dyn Fetch, url: &str, max_age_s: u64, max_bytes: u64) -> Result<Fetched, NetError> {
        let cached = self.read_entry(url);
        if let Some((saved_at, data)) = &cached {
            if is_fresh(*saved_at, (self.clock)(), max_age_s) {
                return Ok(Fetched { bytes: data.clone(), stale: false });
            }
        }
        let fetched = match fetch.get(url, max_bytes, TIMEOUT_S) {
            Ok(bytes) if bytes.len() as u64 > max_bytes => Err(NetError::TooBig),
            other => other,
        };
        match fetched {
            Ok(bytes) => {
                let _ = self.put(url, &bytes);
                Ok(Fetched { bytes, stale: false })
            }
            Err(e) => match cached {
                Some((_, data)) => Ok(Fetched { bytes: data, stale: true }),
                None => Err(e),
            },
        }
    }
}

fn cache_dir_from_env() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()).map(PathBuf::from);
    let base = base.or_else(|| std::env::var_os("HOME").filter(|d| !d.is_empty()).map(|h| Path::new(&h).join(".cache")));
    base.map(|b| b.join("zerotivi"))
}

fn system_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Age of a cached copy in seconds; a clock that went backwards reads as age 0.
pub fn age_s(saved_at: u64, now: u64) -> u64 {
    now.saturating_sub(saved_at)
}

/// Whether a copy saved at `saved_at` may still be used at `now`.
pub fn is_fresh(saved_at: u64, now: u64, max_age_s: u64) -> bool {
    age_s(saved_at, now) < max_age_s
}

fn encode_entry(saved_at: u64, data: &[u8]) -> Vec<u8> {
    let header = format!("{} {saved_at}\n", String::from_utf8_lossy(CACHE_HEADER));
    let mut out = Vec::with_capacity(header.len() + data.len());
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(data);
    out
}

fn decode_entry(raw: &[u8]) -> Option<(u64, Vec<u8>)> {
    let rest = raw.strip_prefix(CACHE_HEADER)?;
    let nl = rest.iter().position(|&b| b == b'\n')?;
    let saved_at = std::str::from_utf8(&rest[..nl]).ok()?.trim().parse::<u64>().ok()?;
    Some((saved_at, rest[nl + 1..].to_vec()))
}

/// A short error for the app's status line and log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A list code, query or identifier that is empty or cannot go into an address.
    BadInput,
    /// The network or cache could not give an answer.
    Net(NetError),
    /// The answer arrived but could not be read.
    BadAnswer(String),
    /// The Archive item has no playable `.mp4` copy.
    NoFile,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadInput => f.write_str("bad list or query"),
            Self::Net(e) => e.fmt(f),
            Self::BadAnswer(_) => f.write_str("the server's answer is unreadable"),
            Self::NoFile => f.write_str("no playable copy of this programme"),
        }
    }
}

impl std::error::Error for Error {}

impl From<NetError> for Error {
    fn from(e: NetError) -> Self {
        Self::Net(e)
    }
}

/// The Archive's base address, overridable with `ARCHIVE` (see `docs/SPEC.md` §6).
fn archive_base() -> String {
    std::env::var("ARCHIVE")
        .ok()
        .and_then(|v| {
            let v = v.strip_suffix('/').unwrap_or(&v);
            valid_http_url(v).then(|| v.to_string())
        })
        .unwrap_or_else(|| archive::BASE.to_string())
}

/// Fetches (or reads from the cache, when there is one) an iptv-org playlist, parses it and keeps the best streams for
/// `opts`. The flag is true when the network failed and a stale cached copy was used.
pub fn load_iptv_cached(
    fetch: &dyn Fetch,
    cache: Option<&Cache>,
    list: &iptv::List,
    opts: &iptv::Options,
) -> Result<(Vec<m3u::Entry>, bool), Error> {
    let url = iptv::playlist_url(list).ok_or(Error::BadInput)?;
    let (bytes, stale) = match cache {
        Some(cache) => {
            let got = cache.get_or_fetch(fetch, &url, PLAYLIST_MAX_AGE_S, IPTV_MAX_BYTES)?;
            (got.bytes, got.stale)
        }
        None => {
            let bytes = fetch.get(&url, IPTV_MAX_BYTES, TIMEOUT_S)?;
            if bytes.len() as u64 > IPTV_MAX_BYTES {
                return Err(NetError::TooBig.into());
            }
            (bytes, false)
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    Ok((iptv::tidy(m3u::parse_str(&text), opts), stale))
}

/// Asks the first Radio Browser host, then the others when it fails. The address given is the first host's.
struct RadioFailover<'a>(&'a dyn Fetch);

impl Fetch for RadioFailover<'_> {
    fn get(&self, url: &str, max_bytes: u64, timeout_s: u32) -> Result<Vec<u8>, NetError> {
        let first = format!("https://{}/", radio::HOSTS[0]);
        let Some(rest) = url.strip_prefix(&first) else { return self.0.get(url, max_bytes, timeout_s) };
        let mut last = NetError::Timeout;
        for host in radio::HOSTS {
            match self.0.get(&format!("https://{host}/{rest}"), max_bytes, timeout_s) {
                Ok(bytes) => return Ok(bytes),
                // The tool is missing: the other hosts will not change that.
                Err(NetError::NotInstalled) => return Err(NetError::NotInstalled),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

/// Fetches (or reads from the cache) the Radio Browser stations of a query. The flag is true when the network failed
/// and a stale cached copy was used. The cache is keyed by the first host's address, whichever host answered.
pub fn load_radio_cached(fetch: &dyn Fetch, cache: Option<&Cache>, query: &radio::Query) -> Result<(Vec<m3u::Entry>, bool), Error> {
    let url = radio::search_url(radio::HOSTS[0], query).ok_or(Error::BadInput)?;
    let failover = RadioFailover(fetch);
    let (bytes, stale) = match cache {
        Some(cache) => {
            let got = cache.get_or_fetch(&failover, &url, RADIO_MAX_AGE_S, RADIO_MAX_BYTES)?;
            (got.bytes, got.stale)
        }
        None => {
            let bytes = failover.get(&url, RADIO_MAX_BYTES, TIMEOUT_S)?;
            if bytes.len() as u64 > RADIO_MAX_BYTES {
                return Err(NetError::TooBig.into());
            }
            (bytes, false)
        }
    };
    let stations = radio::parse_stations(&String::from_utf8_lossy(&bytes)).map_err(Error::BadAnswer)?;
    Ok((stations, stale))
}

/// Fetches (or reads from the cache) an iptv-org playlist, parses it and keeps the best streams for `opts`.
pub fn load_iptv(fetch: &dyn Fetch, cache: &Cache, list: &iptv::List, opts: &iptv::Options) -> Result<Vec<m3u::Entry>, Error> {
    load_iptv_cached(fetch, Some(cache), list, opts).map(|(entries, _)| entries)
}

/// Searches the Internet Archive for films matching `query`, using `cache` when one is given (kept for one hour).
pub fn search_archive_cached(fetch: &dyn Fetch, cache: Option<&Cache>, query: &str, rows: usize) -> Result<Vec<Programme>, Error> {
    if query.trim().is_empty() {
        return Err(Error::BadInput);
    }
    let url = archive::search_url(&archive_base(), query, rows);
    let bytes = match cache {
        Some(cache) => cache.get_or_fetch(fetch, &url, ARCHIVE_SEARCH_MAX_AGE_S, ARCHIVE_SEARCH_MAX_BYTES)?.bytes,
        None => {
            let bytes = fetch.get(&url, ARCHIVE_SEARCH_MAX_BYTES, TIMEOUT_S)?;
            if bytes.len() as u64 > ARCHIVE_SEARCH_MAX_BYTES {
                return Err(NetError::TooBig.into());
            }
            bytes
        }
    };
    let text = std::str::from_utf8(&bytes).map_err(|e| Error::BadAnswer(format!("not UTF-8: {e}")))?;
    archive::parse_search(text).map_err(Error::BadAnswer)
}

/// Searches the Internet Archive for films matching `query` (cached on disk: one hour).
pub fn search_archive(fetch: &dyn Fetch, cache: &Cache, query: &str, rows: usize) -> Result<Vec<Programme>, Error> {
    search_archive_cached(fetch, Some(cache), query, rows)
}

/// Reads the item's file list and returns the download address of the copy for `quality`.
pub fn resolve_archive_file(fetch: &dyn Fetch, cache: &Cache, id: &str, quality: archive::Quality) -> Result<String, Error> {
    let id = id.trim();
    if id.is_empty() {
        return Err(Error::BadInput);
    }
    let base = archive_base();
    let url = archive::metadata_url(&base, id);
    let got = cache.get_or_fetch(fetch, &url, ARCHIVE_METADATA_MAX_AGE_S, ARCHIVE_METADATA_MAX_BYTES)?;
    let text = std::str::from_utf8(&got.bytes).map_err(|e| Error::BadAnswer(format!("not UTF-8: {e}")))?;
    let file = archive::pick_file(text, quality).ok_or(Error::NoFile)?;
    Ok(archive::download_url(&base, id, &file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("zerotivi-net-test-{}-{tag}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn shared_clock(start: u64) -> (Arc<AtomicU64>, impl Fn() -> u64 + Send + Sync + 'static) {
        let at = Arc::new(AtomicU64::new(start));
        let reader = Arc::clone(&at);
        (at, move || reader.load(Ordering::SeqCst))
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Call {
        url: String,
        max_bytes: u64,
        timeout_s: u32,
    }

    #[derive(Clone, Debug)]
    enum Reply {
        Bytes(Vec<u8>),
        Error(NetError),
        TooBig,
        Slow,
    }

    struct FakeFetch {
        replies: RefCell<VecDeque<Reply>>,
        calls: RefCell<Vec<Call>>,
    }

    impl FakeFetch {
        fn replies(replies: impl IntoIterator<Item = Reply>) -> Self {
            Self { replies: RefCell::new(replies.into_iter().collect()), calls: RefCell::new(Vec::new()) }
        }

        fn bytes(data: impl Into<Vec<u8>>) -> Self {
            Self::replies([Reply::Bytes(data.into())])
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.borrow().clone()
        }
    }

    impl Fetch for FakeFetch {
        fn get(&self, url: &str, max_bytes: u64, timeout_s: u32) -> Result<Vec<u8>, NetError> {
            self.calls.borrow_mut().push(Call { url: url.to_string(), max_bytes, timeout_s });
            let reply = self.replies.borrow_mut().pop_front().expect("a canned reply for every fetch");
            match reply {
                Reply::Bytes(b) => Ok(b),
                Reply::Error(e) => Err(e),
                Reply::TooBig => Err(NetError::TooBig),
                Reply::Slow => {
                    thread::sleep(Duration::from_millis(10));
                    Err(NetError::Timeout)
                }
            }
        }
    }

    #[test]
    fn limits_and_max_ages_are_the_ones_decided() {
        assert_eq!(TIMEOUT_S, 20);
        assert_eq!(IPTV_MAX_BYTES, 4 * 1024 * 1024);
        assert_eq!(ARCHIVE_SEARCH_MAX_BYTES, 512 * 1024);
        assert_eq!(ARCHIVE_METADATA_MAX_BYTES, 1024 * 1024);
        assert_eq!(PLAYLIST_MAX_AGE_S, 86_400);
        assert_eq!(ARCHIVE_SEARCH_MAX_AGE_S, 3_600);
    }

    #[test]
    fn a_bad_url_is_refused_before_any_child_starts() {
        // A program that does not exist: if a child were spawned the error would be NotInstalled.
        let cancel = Arc::new(AtomicBool::new(false));
        let curl = Curl { cancel: Arc::clone(&cancel), program: OsString::from("/nonexistent/curl-for-tests") };
        for bad in [
            "",
            "ftp://example.org/x",
            "file:///etc/passwd",
            "rtmp://example.org/x",
            "https://example.org/a b",
            "https://example.org/\n",
            " https://example.org/x",
            "https://",
            "http://",
            "https://example.org/x\t",
            "-o/tmp/out",
        ] {
            match curl.get(bad, 1024, 5) {
                Err(NetError::Io(msg)) => assert!(msg.contains("refused address"), "{bad:?}: {msg}"),
                other => panic!("{bad:?} should be refused before spawning: {other:?}"),
            }
        }
        // A good address with a missing curl is reported as NotInstalled (this never touches the network).
        assert_eq!(curl.get("https://example.org/x", 1024, 5), Err(NetError::NotInstalled));
        // A cancelled app does not spawn anything either.
        cancel.store(true, Ordering::SeqCst);
        assert_eq!(curl.get("https://example.org/x", 1024, 5), Err(NetError::Io("cancelled".into())));
    }

    #[test]
    fn curl_http_errors_are_read_from_its_stderr() {
        let line = "curl: (22) The requested URL returned error: 404\n";
        assert_eq!(curl_http_status(line).as_deref(), Some("404"));
        assert_eq!(
            curl_http_status("curl: (22) The requested URL returned error: 503 Service Unavailable").as_deref(),
            Some("503 Service Unavailable")
        );
        assert_eq!(curl_http_status("curl: (6) Could not resolve host"), None);
        assert_eq!(NetError::Http("404".into()).to_string(), "the server answered HTTP 404");
        assert_eq!(NetError::NotInstalled.to_string(), "curl is not installed");
    }

    #[test]
    fn age_logic_is_pure_and_handles_a_clock_going_backwards() {
        assert_eq!(age_s(1000, 1099), 99);
        assert_eq!(age_s(1000, 1000), 0);
        assert_eq!(age_s(2000, 1000), 0, "backwards clock reads as age 0");
        assert!(is_fresh(1000, 1000, 100));
        assert!(is_fresh(1000, 1099, 100));
        assert!(!is_fresh(1000, 1100, 100), "at exactly max_age the copy is stale");
        assert!(is_fresh(2000, 1000, 100));
    }

    #[test]
    fn the_cache_header_round_trips_and_garbage_is_rejected() {
        let raw = encode_entry(1234, b"body\nbytes");
        assert_eq!(decode_entry(&raw), Some((1234, b"body\nbytes".to_vec())));
        assert_eq!(decode_entry(b""), None);
        assert_eq!(decode_entry(b"zerotivi-cache 1 nope\nbody"), None);
        assert_eq!(decode_entry(b"other 1 12\nbody"), None);
        assert_eq!(decode_entry(b"zerotivi-cache 1 12"), None);
    }

    #[test]
    fn the_cache_key_is_a_stable_hash_of_the_url() {
        assert_eq!(Cache::key("https://example.org/a.m3u"), "e6bf14455b1e5f21");
        assert_eq!(Cache::key("https://archive.org/advancedsearch.php?q=x"), "c05baafd7bb9201c");
        assert_ne!(Cache::key("https://example.org/a.m3u"), Cache::key("https://example.org/b.m3u"));
    }

    #[test]
    fn a_fresh_cache_hit_does_not_touch_the_network() {
        let dir = TempDir::new("hit");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([Reply::Bytes(b"first".to_vec()), Reply::Bytes(b"second".to_vec())]);
        let url = "https://example.org/a.m3u";
        let a = cache.get_or_fetch(&fetch, url, 100, 1024).unwrap();
        assert_eq!(a, Fetched { bytes: b"first".to_vec(), stale: false });
        let calls = fetch.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], Call { url: url.into(), max_bytes: 1024, timeout_s: TIMEOUT_S });

        now.store(1_099, Ordering::SeqCst);
        let b = cache.get_or_fetch(&fetch, url, 100, 1024).unwrap();
        assert_eq!(b, Fetched { bytes: b"first".to_vec(), stale: false });
        assert_eq!(fetch.calls().len(), 1, "a fresh copy avoids the network");

        // Another URL is a separate entry.
        let c = cache.get_or_fetch(&fetch, "https://example.org/b.m3u", 100, 1024).unwrap();
        assert_eq!(c.bytes, b"second");
        assert_eq!(fetch.calls().len(), 2);
    }

    #[test]
    fn an_expired_copy_is_fetched_again_and_refreshed() {
        let dir = TempDir::new("expire");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([Reply::Bytes(b"old".to_vec()), Reply::Bytes(b"new".to_vec())]);
        let url = "https://example.org/list.m3u";
        assert_eq!(cache.get_or_fetch(&fetch, url, 100, 1024).unwrap().bytes, b"old");
        now.store(1_100, Ordering::SeqCst); // exactly max_age old: stale
        assert_eq!(cache.get_fresh(url, 100), None);
        let got = cache.get_or_fetch(&fetch, url, 100, 1024).unwrap();
        assert_eq!(got, Fetched { bytes: b"new".to_vec(), stale: false });
        assert_eq!(fetch.calls().len(), 2);
        assert_eq!(cache.get_fresh(url, 100).as_deref(), Some(&b"new"[..]));
    }

    #[test]
    fn a_network_error_returns_the_stale_copy_and_says_so() {
        let dir = TempDir::new("stale");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let url = "https://example.org/search.json";
        let fetch = FakeFetch::replies([
            Reply::Bytes(b"cached answer".to_vec()),
            Reply::Error(NetError::Http("503".into())),
            Reply::Error(NetError::Timeout),
        ]);
        assert!(!cache.get_or_fetch(&fetch, url, 100, 1024).unwrap().stale);
        now.store(5_000, Ordering::SeqCst);
        let got = cache.get_or_fetch(&fetch, url, 100, 1024).unwrap();
        assert_eq!(got, Fetched { bytes: b"cached answer".to_vec(), stale: true });
        now.store(9_000, Ordering::SeqCst);
        let got = cache.get_or_fetch(&fetch, url, 100, 1024).unwrap();
        assert_eq!(got, Fetched { bytes: b"cached answer".to_vec(), stale: true });
        assert_eq!(fetch.calls().len(), 3);
    }

    #[test]
    fn without_a_cached_copy_the_error_is_returned() {
        let dir = TempDir::new("nocache");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([Reply::TooBig, Reply::Slow, Reply::Error(NetError::Http("404".into()))]);
        let url = "https://example.org/x";
        assert_eq!(cache.get_or_fetch(&fetch, url, 100, 1024), Err(NetError::TooBig));
        assert_eq!(cache.get_or_fetch(&fetch, url, 100, 1024), Err(NetError::Timeout));
        assert_eq!(cache.get_or_fetch(&fetch, url, 100, 1024), Err(NetError::Http("404".into())));
        assert_eq!(cache.get_stale(url), None);
        assert_eq!(fetch.calls().len(), 3);
        assert!(fetch.calls().iter().all(|c| c.timeout_s == TIMEOUT_S && c.max_bytes == 1024));
    }

    #[test]
    fn an_oversized_answer_is_refused_and_not_cached() {
        let dir = TempDir::new("toobig");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let url = "https://example.org/big";
        let fetch = FakeFetch::replies([Reply::Bytes(vec![b'x'; 9]), Reply::Bytes(vec![b'y'; 9])]);
        assert_eq!(cache.get_or_fetch(&fetch, url, 100, 8), Err(NetError::TooBig));
        assert_eq!(cache.get_stale(url), None, "an oversized answer is not written to the cache");

        // With a stale copy, the oversized answer also falls back to it.
        let ok = FakeFetch::bytes(b"small".to_vec());
        assert_eq!(cache.get_or_fetch(&ok, url, 100, 8).unwrap().bytes, b"small");
        now.store(2_000, Ordering::SeqCst);
        let got = cache.get_or_fetch(&fetch, url, 100, 8).unwrap();
        assert_eq!(got, Fetched { bytes: b"small".to_vec(), stale: true });
    }

    #[test]
    fn a_copy_survives_a_new_cache_and_leaves_no_temporary_file() {
        let dir = TempDir::new("atomic");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let url = "https://example.org/keep";
        cache.put(url, b"kept bytes").unwrap();
        let entries: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(entries.len(), 1, "only the final file is left: {entries:?}");
        assert!(entries[0].to_string_lossy().ends_with(".cache"));
        let (_, clock2) = shared_clock(1_000);
        let other = Cache::with_clock(dir.0.clone(), clock2);
        assert_eq!(other.get_fresh(url, 100).as_deref(), Some(&b"kept bytes"[..]));
    }

    const M3U_SAMPLE: &str = "\u{feff}#EXTM3U x-tvg-url=\"https://epg.example/guide.xml.gz\"\r\n\
#EXTINF:-1 tvg-id=\"alpha.example@SD\" tvg-logo=\"https://logos.example/alpha.png\" group-title=\"News\",Alpha News (720p)\r\n\
https://streams.example/alpha/live.m3u8\r\n\
#EXTINF:-1 tvg-id=\"alpha.example@SD\" group-title=\"News\",Alpha News (1080p)\r\n\
https://streams.example/alpha/hd.m3u8\r\n\
#EXTINF:-1 tvg-id=\"beta.example@SD\" group-title=\"Kids\",Beta Kids (480p) [Geo-blocked]\r\n\
https://streams.example/beta/live.m3u8\r\n\
#EXTINF:-1 tvg-id=\"gamma.example@SD\" group-title=\"Music\",Gamma Music (480p) [Not 24/7]\r\n\
https://streams.example/gamma/live.m3u8\r\n\
#EXTINF:-1 group-title=\"Local\",Delta Local\r\n\
rtmp://streams.example/delta/live\r\n";

    #[test]
    fn load_iptv_parses_tidies_and_caches_a_playlist() {
        let dir = TempDir::new("iptv");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::bytes(M3U_SAMPLE);
        let list = iptv::List::Country("fr".into());
        let opts = iptv::Options::default();
        let entries = load_iptv(&fetch, &cache, &list, &opts).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha News (720p)", "Gamma Music (480p) [Not 24/7]", "Delta Local"]);
        assert_eq!(entries[0].url, "https://streams.example/alpha/live.m3u8");
        assert_eq!(entries[0].tvg_id.as_deref(), Some("alpha.example@SD"));
        assert_eq!(entries[0].group.as_deref(), Some("News"));
        assert_eq!(entries[0].logo.as_deref(), Some("https://logos.example/alpha.png"));
        assert_eq!(entries[2].url, "rtmp://streams.example/delta/live");
        let calls = fetch.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, "https://iptv-org.github.io/iptv/countries/fr.m3u");
        assert_eq!(calls[0].max_bytes, IPTV_MAX_BYTES);
        assert_eq!(calls[0].timeout_s, 20);

        // Within 24 h the cache answers without the network.
        now.store(1_000 + 23 * 3600, Ordering::SeqCst);
        let again = load_iptv(&fetch, &cache, &list, &iptv::Options { hide_not_24_7: true, ..Default::default() }).unwrap();
        assert_eq!(again.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Alpha News (720p)", "Delta Local"]);
        assert_eq!(fetch.calls().len(), 1);

        // A different list uses another entry and the asked code.
        let cat = FakeFetch::bytes("#EXTINF:-1 group-title=\"News\",Cat One\nhttp://streams.example/one\n");
        let cats = load_iptv(&cat, &cache, &iptv::List::Category("news".into()), &iptv::Options::default()).unwrap();
        assert_eq!(cats.len(), 1);
        assert_eq!(cat.calls()[0].url, "https://iptv-org.github.io/iptv/categories/news.m3u");
    }

    #[test]
    fn load_iptv_refuses_a_bad_code_and_reports_network_errors() {
        let dir = TempDir::new("iptv-bad");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([]);
        for bad in ["", "F", "../fr", "fr?x=1", "a b"] {
            let list = iptv::List::Country(bad.into());
            assert_eq!(load_iptv(&fetch, &cache, &list, &iptv::Options::default()), Err(Error::BadInput), "{bad}");
        }
        assert!(fetch.calls().is_empty(), "a bad list code never reaches the network");

        let failing = FakeFetch::replies([Reply::Error(NetError::Http("404".into()))]);
        let err = load_iptv(&failing, &cache, &iptv::List::Language("fra".into()), &iptv::Options::default()).unwrap_err();
        assert_eq!(err, Error::Net(NetError::Http("404".into())));
        assert_eq!(err.to_string(), "the server answered HTTP 404");
        assert_eq!(failing.calls()[0].max_bytes, IPTV_MAX_BYTES);
    }

    const SEARCH_SAMPLE: &str = r#"{"responseHeader":{"status":0},"response":{"numFound":2,"start":0,"docs":[
      {"identifier":"rocket_pioneers_1956","title":"Rocket Pioneers","year":"1956","runtime":"8:30"},
      {"identifier":"silent_clocks","title":["Silent Clocks","Alternate"],"runtime":"45"}
    ]}}"#;

    #[test]
    fn search_archive_parses_and_caches_a_json_answer() {
        let dir = TempDir::new("archive-search");
        let (now, clock) = shared_clock(10_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::bytes(SEARCH_SAMPLE);
        let found = search_archive(&fetch, &cache, "popeye", 25).unwrap();
        assert_eq!(
            found,
            [
                Programme { id: "rocket_pioneers_1956".into(), title: "Rocket Pioneers".into(), secs: 510 },
                Programme { id: "silent_clocks".into(), title: "Silent Clocks".into(), secs: 45 },
            ]
        );
        let calls = fetch.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, archive::search_url(&archive_base(), "popeye", 25));
        assert_eq!(calls[0].max_bytes, ARCHIVE_SEARCH_MAX_BYTES);
        assert_eq!(calls[0].timeout_s, 20);

        // Cached for an hour.
        now.store(10_000 + 3_599, Ordering::SeqCst);
        assert_eq!(search_archive(&fetch, &cache, "popeye", 25).unwrap(), found);
        assert_eq!(fetch.calls().len(), 1);
    }

    #[test]
    fn search_archive_refuses_empty_queries_and_bad_answers() {
        let dir = TempDir::new("archive-bad");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([Reply::Bytes(b"<html>rate limited</html>".to_vec()), Reply::Error(NetError::Timeout)]);
        assert_eq!(search_archive(&fetch, &cache, "   ", 10), Err(Error::BadInput));
        assert!(fetch.calls().is_empty());
        assert!(matches!(search_archive(&fetch, &cache, "popeye", 10), Err(Error::BadAnswer(_))));
        assert_eq!(search_archive(&fetch, &cache, "other query", 10), Err(Error::Net(NetError::Timeout)));
    }

    const METADATA_SAMPLE: &str = r#"{"result":[
      {"name":"rocket_pioneers.ogv","format":"Ogg Video","width":"640","height":"480"},
      {"name":"rocket_pioneers_512kb.mp4","format":"512Kb MPEG4","width":"320","height":"240"},
      {"name":"rocket_pioneers_hd.mp4","format":"h.264","width":"1280","height":"720"}
    ]}"#;

    #[test]
    fn resolve_archive_file_picks_the_copy_and_builds_the_download_address() {
        let dir = TempDir::new("archive-meta");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::bytes(METADATA_SAMPLE);
        let base = archive_base();
        let small = resolve_archive_file(&fetch, &cache, "rocket_pioneers_1956", archive::Quality::Small).unwrap();
        assert_eq!(small, format!("{base}/download/rocket_pioneers_1956/rocket_pioneers_512kb.mp4"));
        // The metadata answer is cached: asking for the large copy does not fetch again.
        let large = resolve_archive_file(&fetch, &cache, "rocket_pioneers_1956", archive::Quality::Large).unwrap();
        assert_eq!(large, format!("{base}/download/rocket_pioneers_1956/rocket_pioneers_hd.mp4"));
        let calls = fetch.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, archive::metadata_url(&base, "rocket_pioneers_1956"));
        assert_eq!(calls[0].max_bytes, ARCHIVE_METADATA_MAX_BYTES);
        assert_eq!(calls[0].timeout_s, 20);
    }

    #[test]
    fn resolve_archive_file_refuses_bad_inputs_and_missing_copies() {
        let dir = TempDir::new("archive-missing");
        let (_, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([Reply::Bytes(br#"{"result":[{"name":"a.ogv","format":"Ogg Video"}]}"#.to_vec())]);
        assert_eq!(resolve_archive_file(&fetch, &cache, "  ", archive::Quality::Small), Err(Error::BadInput));
        assert!(fetch.calls().is_empty());
        assert_eq!(resolve_archive_file(&fetch, &cache, "only_ogv", archive::Quality::Small), Err(Error::NoFile));
        assert_eq!(Error::NoFile.to_string(), "no playable copy of this programme");
    }

    #[test]
    fn load_iptv_reports_a_stale_cached_copy_and_works_without_a_cache() {
        let dir = TempDir::new("iptv-stale-flag");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([
            Reply::Bytes(b"#EXTINF:-1,In Cache\nhttps://streams.example/one\n".to_vec()),
            Reply::Error(NetError::Http("503".into())),
        ]);
        let list = iptv::List::Country("be".into());
        let opts = iptv::Options::default();
        let (first, stale) = load_iptv_cached(&fetch, Some(&cache), &list, &opts).unwrap();
        assert_eq!((first.len(), stale), (1, false));
        now.store(1_000 + PLAYLIST_MAX_AGE_S, Ordering::SeqCst);
        let (again, stale) = load_iptv_cached(&fetch, Some(&cache), &list, &opts).unwrap();
        assert_eq!((again.len(), stale), (1, true), "the network failed, the stale cache is reported as such");

        // Without a cache the network is always asked and nothing is written to disk.
        let dir2 = TempDir::new("iptv-none");
        let fetch2 = FakeFetch::replies([
            Reply::Bytes(b"#EXTINF:-1,Direct\nhttps://streams.example/direct\n".to_vec()),
            Reply::Bytes(vec![b'x'; (IPTV_MAX_BYTES + 1) as usize]),
        ]);
        let list2 = iptv::List::Country("be".into());
        let (direct, stale) = load_iptv_cached(&fetch2, None, &list2, &opts).unwrap();
        assert_eq!((direct[0].name.as_str(), stale), ("Direct", false));
        assert_eq!(fetch2.calls().len(), 1);
        assert_eq!(fs::read_dir(&dir2.0).unwrap().count(), 0, "no cache file is written");
        assert_eq!(load_iptv_cached(&fetch2, None, &list2, &opts), Err(Error::Net(NetError::TooBig)));
    }

    #[test]
    fn high_level_functions_carry_a_stale_cache_when_the_network_fails() {
        let dir = TempDir::new("stale-high");
        let (now, clock) = shared_clock(1_000);
        let cache = Cache::with_clock(dir.0.clone(), clock);
        let fetch = FakeFetch::replies([
            Reply::Bytes(b"#EXTINF:-1 group-title=\"News\",One\nhttps://streams.example/one\n".to_vec()),
            Reply::Error(NetError::Http("503".into())),
        ]);
        let list = iptv::List::Country("be".into());
        let first = load_iptv(&fetch, &cache, &list, &iptv::Options::default()).unwrap();
        assert_eq!(first[0].name, "One");
        now.store(1_000 + PLAYLIST_MAX_AGE_S, Ordering::SeqCst);
        let stale = load_iptv(&fetch, &cache, &list, &iptv::Options::default()).unwrap();
        assert_eq!(stale[0].name, "One", "the expired copy is used when the network fails");
        assert_eq!(fetch.calls().len(), 2);
    }
    #[test]
    fn radio_asks_the_next_host_when_one_fails_and_caches_under_the_first() {
        let json = br#"[{"name":"FIP","url_resolved":"https://s.example/fip"}]"#.to_vec();
        let fetch = FakeFetch::replies([Reply::Error(NetError::Timeout), Reply::Bytes(json)]);
        let (stations, stale) = load_radio_cached(&fetch, None, &radio::Query::Country("fr".into())).unwrap();
        assert!(!stale);
        assert_eq!(stations.len(), 1);
        let urls: Vec<_> = fetch.calls().into_iter().map(|c| c.url).collect();
        assert!(urls[0].starts_with("https://all.api.radio-browser.info/json/stations/search?countrycode=FR"));
        assert!(urls[1].starts_with("https://de1.api.radio-browser.info/json/stations/search?countrycode=FR"));
        assert_eq!(fetch.calls()[0].max_bytes, RADIO_MAX_BYTES);
    }

    #[test]
    fn radio_gives_up_after_every_host_and_stops_at_once_without_curl() {
        let all = FakeFetch::replies((0..4).map(|_| Reply::Error(NetError::Timeout)));
        assert!(matches!(load_radio_cached(&all, None, &radio::Query::Tag("jazz".into())), Err(Error::Net(NetError::Timeout))));
        assert_eq!(all.calls().len(), 4);
        let none = FakeFetch::replies([Reply::Error(NetError::NotInstalled)]);
        assert!(matches!(load_radio_cached(&none, None, &radio::Query::Tag("jazz".into())), Err(Error::Net(NetError::NotInstalled))));
        assert_eq!(none.calls().len(), 1);
        let junk = FakeFetch::bytes("<html>");
        assert!(matches!(load_radio_cached(&junk, None, &radio::Query::Tag("jazz".into())), Err(Error::BadAnswer(_))));
        assert!(matches!(load_radio_cached(&junk, None, &radio::Query::Tag("Jazz!".into())), Err(Error::BadInput)));
    }
}
