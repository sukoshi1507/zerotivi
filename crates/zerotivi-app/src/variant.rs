// SPDX-License-Identifier: MIT
//! Before an HLS stream is played, its master playlist is read and the variant worth decoding is chosen (see
//! `zerotivi_core::hls`). The fetch runs on a short-lived thread so the main loop never waits for the network; if anything
//! goes wrong the original address is played as it is.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;

use zerotivi_core::hls;

use crate::net::{Curl, Fetch};

/// The tallest picture worth decoding: the screens are 320 pixels wide and the CM0 decodes 1080p at a third of real time.
pub const MAX_HEIGHT: u32 = 360;
const MAX_BYTES: u64 = 256 * 1024;
const TIMEOUT_S: u32 = 8;

/// True for an address that is probably an HLS playlist.
pub fn is_hls(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    path.ends_with(".m3u8") && (url.starts_with("http://") || url.starts_with("https://"))
}

/// The address to play for `url`: the chosen variant of a master playlist, else `url` itself.
pub fn choose(fetch: &dyn Fetch, url: &str) -> String {
    let Ok(bytes) = fetch.get(url, MAX_BYTES, TIMEOUT_S) else { return url.to_string() };
    let Ok(text) = std::str::from_utf8(&bytes) else { return url.to_string() };
    hls::pick_variant(text, url, MAX_HEIGHT).unwrap_or_else(|| url.to_string())
}

/// One lookup at a time; a newer one makes the older answer be dropped.
pub struct Variant {
    rx: Option<(u64, Receiver<String>)>,
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl Variant {
    pub fn new(cancel: Arc<AtomicBool>) -> Self {
        Self { rx: None, generation: 0, cancel }
    }

    /// True while a lookup is running or its answer has not been taken.
    pub fn pending(&self) -> bool {
        self.rx.is_some()
    }

    pub fn start(&mut self, url: &str) {
        self.generation += 1;
        let (tx, rx) = mpsc::channel();
        let (cancel, owned) = (Arc::clone(&self.cancel), url.to_string());
        let spawned = thread::Builder::new().name("zerotivi-variant".into()).spawn(move || {
            let _ = tx.send(choose(&Curl::new(cancel), &owned));
        });
        // Without a thread the address is played as it is: the answer is the address itself.
        self.rx = Some(match spawned {
            Ok(_) => (self.generation, rx),
            Err(_) => {
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(url.to_string());
                (self.generation, rx)
            }
        });
    }

    /// Forgets the running lookup (the user stopped before it ended).
    pub fn cancel(&mut self) {
        self.rx = None;
    }

    /// The chosen address once the lookup ended.
    pub fn poll(&mut self) -> Option<String> {
        let (_, rx) = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(url) => {
                self.rx = None;
                Some(url)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::NetError;

    struct Fake(Result<Vec<u8>, NetError>);

    impl Fetch for Fake {
        fn get(&self, _: &str, _: u64, _: u32) -> Result<Vec<u8>, NetError> {
            self.0.clone()
        }
    }

    #[test]
    fn hls_addresses_are_recognised() {
        assert!(is_hls("https://a.example/live/index.m3u8?token=1"));
        assert!(!is_hls("https://a.example/radio.mp3"));
        assert!(!is_hls("file:///x.m3u8"));
    }

    #[test]
    fn a_master_playlist_gives_its_small_variant_and_anything_else_the_address_itself() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000,RESOLUTION=1920x1080\nbig.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=600000,RESOLUTION=640x360\nsmall.m3u8\n";
        let url = "https://cdn.example/live/index.m3u8";
        assert_eq!(choose(&Fake(Ok(master.as_bytes().to_vec())), url), "https://cdn.example/live/small.m3u8");
        assert_eq!(choose(&Fake(Ok(b"#EXTM3U\n#EXTINF:6,\ns.ts\n".to_vec())), url), url);
        assert_eq!(choose(&Fake(Err(NetError::Timeout)), url), url);
        assert_eq!(choose(&Fake(Ok(vec![0xff, 0xfe])), url), url);
    }
}
