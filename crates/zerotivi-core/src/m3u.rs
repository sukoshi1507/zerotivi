//! M3U playlists: `#EXTINF:-1 tvg-id="x" group-title="G",Name` followed by the stream address.
//! Reads from a stream line by line (the iptv-org full list is 3 MB), writes the user's own lists back.

use std::io::{self, BufRead};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub url: String,
    pub group: Option<String>,
    pub tvg_id: Option<String>,
    pub logo: Option<String>,
}

/// http, https or rtmp: what the player can open from the "add a channel" dialog.
pub fn is_stream_url(s: &str) -> bool {
    let s = s.trim();
    ["http://", "https://", "rtmp://"].iter().any(|p| s.len() > p.len() && s[..p.len()].eq_ignore_ascii_case(p))
        && !s.contains(char::is_whitespace)
}

/// Splits the text after `#EXTINF:` at the first comma that is not inside quotes: (attributes part, name).
fn split_info(info: &str) -> (&str, &str) {
    let mut in_quotes = false;
    for (i, c) in info.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => return (&info[..i], info[i + 1..].trim()),
            _ => {}
        }
    }
    (info, "")
}

/// Value of `key="..."` (or `key=value` up to a space) in the attributes part.
fn attr(attrs: &str, key: &str) -> Option<String> {
    let mut from = 0;
    while let Some(pos) = attrs[from..].find(key) {
        let at = from + pos;
        let before_ok = at == 0 || attrs[..at].ends_with(char::is_whitespace);
        let rest = &attrs[at + key.len()..];
        if before_ok && rest.starts_with('=') {
            let v = &rest[1..];
            let value = if let Some(q) = v.strip_prefix('"') {
                q.split('"').next().unwrap_or("")
            } else {
                v.split_whitespace().next().unwrap_or("")
            };
            let value = value.trim();
            return (!value.is_empty()).then(|| value.to_string());
        }
        from = at + key.len();
    }
    None
}

/// Reads a playlist, calling `f` for every entry that has a stream address.
pub fn parse_reader<R: BufRead>(r: R, mut f: impl FnMut(Entry)) -> io::Result<()> {
    let mut pending: Option<Entry> = None;
    for (n, line) in r.lines().enumerate() {
        let line = line?;
        let line = if n == 0 { line.trim_start_matches('\u{feff}') } else { &line }.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            // The duration token ("-1") ends at the first space or comma.
            let rest = info.find([' ', ',']).map_or("", |i| &info[i..]);
            let (attrs, name) = split_info(rest.trim_start());
            pending = Some(Entry {
                name: name.to_string(),
                url: String::new(),
                group: attr(attrs, "group-title"),
                tvg_id: attr(attrs, "tvg-id"),
                logo: attr(attrs, "tvg-logo"),
            });
        } else if line.starts_with('#') {
            // #EXTM3U, #EXTVLCOPT, comments
        } else {
            let mut e = pending.take().unwrap_or_default();
            e.url = line.to_string();
            if e.name.is_empty() {
                e.name = line.to_string();
            }
            f(e);
        }
    }
    Ok(())
}

pub fn parse_str(s: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    // Reading from a &[u8] cannot fail.
    let _ = parse_reader(s.as_bytes(), |e| out.push(e));
    out
}

fn clean(s: &str) -> String {
    s.replace(['"', '\n', '\r'], "'").trim().to_string()
}

/// A playlist in the form the app writes for the user's own channels.
pub fn to_string(entries: &[Entry]) -> String {
    let mut out = String::from("#EXTM3U\n");
    for e in entries {
        out.push_str("#EXTINF:-1");
        if let Some(id) = &e.tvg_id {
            out.push_str(&format!(" tvg-id=\"{}\"", clean(id)));
        }
        if let Some(g) = &e.group {
            out.push_str(&format!(" group-title=\"{}\"", clean(g)));
        }
        out.push_str(&format!(",{}\n{}\n", clean(&e.name), e.url.trim()));
    }
    out
}

/// Adds an entry unless the same address is already there. True when added.
pub fn add(list: &mut Vec<Entry>, e: Entry) -> bool {
    if list.iter().any(|x| x.url == e.url) {
        return false;
    }
    list.push(e);
    true
}

/// Removes the entry with this address. True when something was removed.
pub fn remove(list: &mut Vec<Entry>, url: &str) -> bool {
    let before = list.len();
    list.retain(|x| x.url != url);
    list.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}#EXTM3U x-tvg-url=\"https://epg.example/guide.xml.gz\"\r\n\
#EXTINF:-1 tvg-id=\"6ter.fr@SD\" tvg-logo=\"https://i.imgur.com/a.png\" group-title=\"Entertainment\",6ter (720p)\r\n\
https://r.example/6ter/live.m3u8\r\n\
#EXTVLCOPT:http-referrer=https://x\r\n\
#EXTINF:-1 group-title=\"News\",Al Jazeera, English\n\
https://aj.example/index.m3u8\n\
\n\
http://bare.example/stream\n";

    #[test]
    fn reads_attributes_names_and_urls() {
        let v = parse_str(SAMPLE);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].name, "6ter (720p)");
        assert_eq!(v[0].tvg_id.as_deref(), Some("6ter.fr@SD"));
        assert_eq!(v[0].logo.as_deref(), Some("https://i.imgur.com/a.png"));
        assert_eq!(v[0].group.as_deref(), Some("Entertainment"));
        assert_eq!(v[0].url, "https://r.example/6ter/live.m3u8");
    }

    #[test]
    fn a_comma_in_the_name_is_kept_and_commas_in_quotes_are_not_separators() {
        let v = parse_str("#EXTINF:-1 group-title=\"A,B\",Name, with comma\nhttp://x/y\n");
        assert_eq!(v[0].group.as_deref(), Some("A,B"));
        assert_eq!(v[0].name, "Name, with comma");
    }

    #[test]
    fn a_bare_address_becomes_an_entry_named_after_itself() {
        let v = parse_str(SAMPLE);
        assert_eq!(v[2].name, "http://bare.example/stream");
        assert_eq!(v[2].group, None);
    }

    #[test]
    fn a_key_inside_another_key_is_not_matched() {
        let v = parse_str("#EXTINF:-1 xtvg-id=\"no\" tvg-id=\"yes\",N\nhttp://x/y\n");
        assert_eq!(v[0].tvg_id.as_deref(), Some("yes"));
    }

    #[test]
    fn an_info_line_without_an_address_is_dropped() {
        let v = parse_str("#EXTINF:-1,Orphan\n#EXTINF:-1,Real\nhttp://x/y\n");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].name, "Real");
    }

    #[test]
    fn writing_then_reading_gives_the_same_entries() {
        let list = vec![
            Entry { name: "Mine".into(), url: "https://a/b.m3u8".into(), group: Some("Mine".into()), ..Default::default() },
            Entry { name: "Say \"hi\"".into(), url: "rtmp://c/d".into(), tvg_id: Some("x.fr".into()), ..Default::default() },
        ];
        let back = parse_str(&to_string(&list));
        assert_eq!(back[0], list[0]);
        assert_eq!(back[1].name, "Say 'hi'");
        assert_eq!(back[1].tvg_id.as_deref(), Some("x.fr"));
    }

    #[test]
    fn add_refuses_a_duplicate_address_and_remove_reports() {
        let mut l = Vec::new();
        let e = |u: &str| Entry { name: u.into(), url: u.into(), ..Default::default() };
        assert!(add(&mut l, e("http://a")));
        assert!(!add(&mut l, e("http://a")));
        assert!(remove(&mut l, "http://a"));
        assert!(!remove(&mut l, "http://a"));
    }

    #[test]
    fn stream_addresses_are_checked() {
        assert!(is_stream_url("https://a.b/c.m3u8"));
        assert!(is_stream_url(" HTTP://a.b "));
        assert!(is_stream_url("rtmp://a/b"));
        assert!(!is_stream_url("ftp://a/b"));
        assert!(!is_stream_url("http://"));
        assert!(!is_stream_url("https://a b"));
        assert!(!is_stream_url("~/my.m3u"));
    }
}
