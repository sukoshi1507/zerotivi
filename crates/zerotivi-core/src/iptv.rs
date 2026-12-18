//! iptv-org/iptv (Unlicense): addresses of its playlists and the tidying of what they contain.
//! The lists change all the time and many streams are dead or geo-blocked: nothing here is embedded in the package.

use crate::m3u::Entry;

pub const BASE: &str = "https://iptv-org.github.io/iptv";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum List {
    Country(String),
    Category(String),
    Language(String),
}

/// Codes are what the repository uses in file names: lower case letters, digits, `_`, `-`.
fn valid_code(c: &str) -> bool {
    (2..=24).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// None when the code could not be a file name of the repository (nothing odd goes into an address).
pub fn playlist_url(list: &List) -> Option<String> {
    let (dir, code) = match list {
        List::Country(c) => ("countries", c),
        List::Category(c) => ("categories", c),
        List::Language(c) => ("languages", c),
    };
    valid_code(code).then(|| format!("{BASE}/{dir}/{code}.m3u"))
}

/// The height in `(720p)` or `(1080i)` at the end of a name.
pub fn quality(name: &str) -> Option<u32> {
    let end = name.rfind(')')?;
    let start = name[..end].rfind('(')?;
    let inner = &name[start + 1..end];
    let digits = inner.strip_suffix(['p', 'i'])?;
    digits.parse().ok()
}

/// What the lists write in a name when a stream is known to be restricted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    pub geo_blocked: bool,
    pub not_24_7: bool,
}

pub fn flags(name: &str) -> Flags {
    let n = name.to_ascii_lowercase();
    Flags { geo_blocked: n.contains("[geo-blocked]"), not_24_7: n.contains("[not 24/7]") }
}

/// The name without its quality and its `[tags]`.
pub fn clean_name(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in name.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    if quality(&out).is_some() {
        if let Some(i) = out.rfind('(') {
            out.truncate(i);
        }
    }
    out.trim().to_string()
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Tallest picture worth asking for (the built-in screen is 170 lines high).
    pub max_height: u32,
    pub hide_geo_blocked: bool,
    pub hide_not_24_7: bool,
    /// Keep the smallest picture of a channel instead of the tallest one within `max_height` (lighter for a small
    /// board and its small screen). A channel whose heights are all unknown keeps its first stream.
    pub prefer_lowest: bool,
}

/// The built-in screen is 320x170: the tallest picture worth asking for there (a ceiling for now, easy to change).
pub const SCREEN_MAX_HEIGHT: u32 = 480;

impl Options {
    /// The options used for the TV list on the built-in screen: drop geo-blocked streams, keep not-24/7 ones.
    pub fn for_screen() -> Self {
        Self { max_height: SCREEN_MAX_HEIGHT, hide_geo_blocked: true, hide_not_24_7: false, prefer_lowest: true }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self { max_height: 720, hide_geo_blocked: true, hide_not_24_7: false, prefer_lowest: false }
    }
}

/// Higher is better: the tallest picture that is not taller than wanted, then an unknown height, then the smallest
/// of those that are too tall.
fn score(q: Option<u32>, opts: &Options) -> (u8, u32) {
    let max = opts.max_height;
    if opts.prefer_lowest {
        // A known height first, the smaller the better; an unknown one after them.
        return match q {
            Some(h) => (2, u32::MAX - h),
            None => (1, 0),
        };
    }
    match q {
        Some(h) if h <= max => (2, h),
        None => (1, 0),
        Some(h) => (0, u32::MAX - h),
    }
}

/// Drops the restricted streams (as asked) and keeps one stream per `tvg-id`, the best for the screen.
/// Entries without an id are kept as they are. The order of first appearance is kept.
pub fn tidy(entries: Vec<Entry>, opts: &Options) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::with_capacity(entries.len());
    let mut by_id: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for e in entries {
        let f = flags(&e.name);
        if (opts.hide_geo_blocked && f.geo_blocked) || (opts.hide_not_24_7 && f.not_24_7) {
            continue;
        }
        let Some(id) = e.tvg_id.clone() else {
            out.push(e);
            continue;
        };
        match by_id.get(&id) {
            None => {
                by_id.insert(id, out.len());
                out.push(e);
            }
            Some(&i) => {
                if score(quality(&e.name), opts) > score(quality(&out[i].name), opts) {
                    out[i] = e;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(name: &str, id: Option<&str>) -> Entry {
        Entry { name: name.into(), url: format!("http://x/{name}"), tvg_id: id.map(Into::into), ..Default::default() }
    }

    #[test]
    fn playlist_addresses_follow_the_repository_layout() {
        assert_eq!(playlist_url(&List::Country("fr".into())).unwrap(), "https://iptv-org.github.io/iptv/countries/fr.m3u");
        assert_eq!(playlist_url(&List::Category("news".into())).unwrap(), "https://iptv-org.github.io/iptv/categories/news.m3u");
        assert_eq!(playlist_url(&List::Language("fra".into())).unwrap(), "https://iptv-org.github.io/iptv/languages/fra.m3u");
    }

    #[test]
    fn a_code_that_is_not_a_file_name_is_refused() {
        for bad in ["", "f", "FR", "../x", "fr/../../x", "fr.m3u", "fr?x=1", "a b"] {
            assert_eq!(playlist_url(&List::Country(bad.into())), None, "{bad}");
        }
    }

    #[test]
    fn quality_is_read_from_the_end_of_the_name() {
        assert_eq!(quality("6ter (720p)"), Some(720));
        assert_eq!(quality("Arte (1080i)"), Some(1080));
        assert_eq!(quality("Channel (US) (480p)"), Some(480));
        assert_eq!(quality("Channel (US)"), None);
        assert_eq!(quality("Channel"), None);
        assert_eq!(quality("(p)"), None);
    }

    #[test]
    fn flags_and_clean_names() {
        let f = flags("Foo (576p) [Geo-blocked]");
        assert!(f.geo_blocked && !f.not_24_7);
        assert!(flags("Foo [Not 24/7]").not_24_7);
        assert_eq!(clean_name("Foo (576p) [Geo-blocked]"), "Foo");
        assert_eq!(clean_name("Channel (US) (480p)"), "Channel (US)");
        assert_eq!(clean_name("Plain"), "Plain");
    }

    #[test]
    fn restricted_streams_are_dropped_as_asked() {
        let list = vec![e("A [Geo-blocked]", None), e("B [Not 24/7]", None), e("C", None)];
        let kept = |o: &Options| tidy(list.clone(), o).iter().map(|x| x.name.clone()).collect::<Vec<_>>();
        assert_eq!(kept(&Options::default()), ["B [Not 24/7]", "C"]);
        assert_eq!(kept(&Options { hide_not_24_7: true, ..Options::default() }), ["C"]);
        assert_eq!(kept(&Options { hide_geo_blocked: false, ..Options::default() }).len(), 3);
    }

    #[test]
    fn one_stream_per_channel_the_best_for_the_screen() {
        let list =
            vec![e("X (1080p)", Some("x.fr")), e("Other (360p)", Some("o.fr")), e("X (480p)", Some("x.fr")), e("X (240p)", Some("x.fr"))];
        let v = tidy(list, &Options { max_height: 720, ..Options::default() });
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "X (480p)", "the tallest that is not too tall, in the place of first appearance");
        assert_eq!(v[1].name, "Other (360p)");
    }

    #[test]
    fn when_every_stream_is_too_tall_the_smallest_is_kept() {
        let v = tidy(vec![e("X (1080p)", Some("x")), e("X (900p)", Some("x"))], &Options { max_height: 720, ..Options::default() });
        assert_eq!(v[0].name, "X (900p)");
    }

    #[test]
    fn an_unknown_height_beats_a_too_tall_one_and_loses_to_a_fitting_one() {
        let o = Options::default();
        assert_eq!(tidy(vec![e("X (1080p)", Some("x")), e("X", Some("x"))], &o)[0].name, "X");
        assert_eq!(tidy(vec![e("X", Some("x")), e("X (480p)", Some("x"))], &o)[0].name, "X (480p)");
    }

    #[test]
    fn the_screen_options_keep_one_stream_per_channel_up_to_the_ceiling() {
        let o = Options::for_screen();
        assert_eq!(SCREEN_MAX_HEIGHT, 480);
        assert_eq!((o.max_height, o.hide_geo_blocked, o.hide_not_24_7, o.prefer_lowest), (480, true, false, true));
        let list = vec![
            e("A [Geo-blocked]", None),
            e("B [Not 24/7]", None),
            e("X (1080p)", Some("x")),
            e("X (480p)", Some("x")),
            e("X (360p)", Some("x")),
        ];
        let kept: Vec<_> = tidy(list, &o).into_iter().map(|x| x.name).collect();
        assert_eq!(kept, ["B [Not 24/7]", "X (360p)"], "the smallest picture of the channel");
    }

    #[test]
    fn the_lowest_picture_is_kept_when_asked_and_an_unknown_height_comes_last() {
        let o = Options { prefer_lowest: true, ..Options::default() };
        let name = |v: Vec<Entry>| tidy(v, &o)[0].name.clone();
        assert_eq!(name(vec![e("X (1080p)", Some("x")), e("X (360p)", Some("x")), e("X (720p)", Some("x"))]), "X (360p)");
        assert_eq!(name(vec![e("X", Some("x")), e("X (1080p)", Some("x"))]), "X (1080p)");
        assert_eq!(name(vec![e("X", Some("x")), e("X [Not 24/7]", Some("x"))]), "X", "first one kept when all are unknown");
    }

    #[test]
    fn entries_without_an_id_are_all_kept() {
        assert_eq!(tidy(vec![e("A", None), e("A", None)], &Options::default()).len(), 2);
    }
}
