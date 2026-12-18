//! The Internet Archive: the search that makes a Retro channel and the choice of a playable copy.
//! Only builds addresses and reads answers; fetching is the app's job (an external `curl`, with a size limit).

use serde_json::Value;

use crate::retro::{parse_runtime, Programme};

pub const BASE: &str = "https://archive.org";

/// Percent-encodes everything but the RFC 3986 unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The `rows` most watched results of `query` among the Archive's films.
pub fn search_url(base: &str, query: &str, rows: usize) -> String {
    let q = percent_encode(&format!("({query}) AND mediatype:movies"));
    format!(
        "{base}/advancedsearch.php?q={q}&fl%5B%5D=identifier&fl%5B%5D=title&fl%5B%5D=year&fl%5B%5D=runtime\
         &sort%5B%5D=downloads%20desc&rows={rows}&output=json"
    )
}

pub fn metadata_url(base: &str, id: &str) -> String {
    format!("{base}/metadata/{}/files", percent_encode(id))
}

pub fn download_url(base: &str, id: &str, file: &str) -> String {
    let path: Vec<_> = file.split('/').map(percent_encode).collect();
    format!("{base}/download/{}/{}", percent_encode(id), path.join("/"))
}

/// A string, the first string of an array, or a number written as text.
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => a.iter().find_map(text),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The programmes of a search answer. A length that is not readable stays 0 (unknown).
pub fn parse_search(json: &str) -> Result<Vec<Programme>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("not JSON: {e}"))?;
    let docs = v["response"]["docs"].as_array().ok_or("no response.docs in the answer")?;
    Ok(docs
        .iter()
        .filter_map(|d| {
            let id = text(&d["identifier"])?;
            Some(Programme {
                title: text(&d["title"]).unwrap_or_else(|| id.clone()),
                secs: text(&d["runtime"]).and_then(|r| parse_runtime(&r)).unwrap_or(0),
                id,
            })
        })
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// The built-in screen: the 320x240 MPEG-4 copy.
    Small,
    /// An HDMI screen: a larger H.264 copy when there is one.
    Large,
}

struct File {
    name: String,
    format: String,
    width: u32,
}

fn files(json: &str) -> Vec<File> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    let list = if v.is_array() { &v } else { &v["result"] };
    list.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| {
                    Some(File {
                        name: text(&f["name"])?,
                        format: text(&f["format"]).unwrap_or_default(),
                        width: text(&f["width"]).and_then(|w| w.parse().ok()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The file to play, from the `/metadata/<id>/files` answer. Only `.mp4` files are candidates.
/// Small: the "512Kb MPEG4" derivative (320x240 on the items looked at), else the narrowest mp4.
/// Large: the widest "h.264" file, else the Small choice. (The h.264 names are not checked on a real item yet.)
pub fn pick_file(json: &str, quality: Quality) -> Option<String> {
    let mp4: Vec<File> = files(json).into_iter().filter(|f| f.name.to_ascii_lowercase().ends_with(".mp4")).collect();
    let small = || {
        mp4.iter()
            .find(|f| f.format.eq_ignore_ascii_case("512Kb MPEG4"))
            .or_else(|| mp4.iter().filter(|f| f.width > 0).min_by_key(|f| f.width))
            .or_else(|| mp4.first())
            .map(|f| f.name.clone())
    };
    match quality {
        Quality::Small => small(),
        Quality::Large => mp4
            .iter()
            .filter(|f| f.format.to_ascii_lowercase().starts_with("h.264"))
            .max_by_key(|f| f.width)
            .map(|f| f.name.clone())
            .or_else(small),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_is_encoded_the_way_the_archive_expects() {
        let u = search_url(BASE, "collection:classic_tv AND subject:(game show OR quiz)", 400);
        assert!(u.starts_with("https://archive.org/advancedsearch.php?q=%28collection%3Aclassic_tv%20AND"), "{u}");
        assert!(u.contains("%20AND%20mediatype%3Amovies&fl%5B%5D=identifier"));
        assert!(u.contains("sort%5B%5D=downloads%20desc&rows=400&output=json"));
        assert!(!u.contains(' '));
    }

    #[test]
    fn addresses_for_one_item_are_encoded() {
        assert_eq!(metadata_url(BASE, "popeye_x"), "https://archive.org/metadata/popeye_x/files");
        assert_eq!(download_url(BASE, "a b", "dir/file name.mp4"), "https://archive.org/download/a%20b/dir/file%20name.mp4");
    }

    #[test]
    fn a_real_search_answer_is_read() {
        // Shape taken from a real answer (2026-12-18).
        let json = r#"{"responseHeader":{"status":0},"response":{"numFound":81,"start":0,"docs":[
          {"identifier":"popeye_patriotic_popeye","runtime":"6:00","title":"Patriotic Popeye","year":1957},
          {"identifier":"no_runtime","title":["First title","Second"]},
          {"identifier":"numeric","runtime":"90","title":"N"},
          {"title":"no identifier, dropped"}]}}"#;
        let v = parse_search(json).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].id.as_str(), v[0].title.as_str(), v[0].secs), ("popeye_patriotic_popeye", "Patriotic Popeye", 360));
        assert_eq!((v[1].title.as_str(), v[1].secs), ("First title", 0));
        assert_eq!(v[2].secs, 90);
    }

    #[test]
    fn a_bad_answer_is_an_error_not_a_panic() {
        assert!(parse_search("<html>rate limited</html>").is_err());
        assert!(parse_search("{}").is_err());
    }

    #[test]
    fn the_small_copy_is_the_512kb_mpeg4() {
        // Shape of a real /metadata/<id>/files answer.
        let json = r#"{"result":[
          {"name":"popeye.ogv","format":"Ogg Video","width":"400","height":"304"},
          {"name":"popeye_512kb.mp4","format":"512Kb MPEG4","width":"320","height":"240"},
          {"name":"popeye.mp4","format":"h.264","width":"640","height":"480"}]}"#;
        assert_eq!(pick_file(json, Quality::Small).as_deref(), Some("popeye_512kb.mp4"));
        assert_eq!(pick_file(json, Quality::Large).as_deref(), Some("popeye.mp4"));
    }

    #[test]
    fn without_a_512kb_copy_the_narrowest_mp4_is_used_and_large_falls_back_to_small() {
        let json = r#"{"result":[{"name":"a.mp4","format":"MPEG4","width":"640"},{"name":"b.mp4","format":"MPEG4","width":"480"}]}"#;
        assert_eq!(pick_file(json, Quality::Small).as_deref(), Some("b.mp4"));
        assert_eq!(pick_file(json, Quality::Large).as_deref(), Some("b.mp4"));
    }

    #[test]
    fn no_mp4_means_no_programme() {
        assert_eq!(pick_file(r#"{"result":[{"name":"a.ogv","format":"Ogg Video"}]}"#, Quality::Small), None);
        assert_eq!(pick_file("garbage", Quality::Small), None);
        assert_eq!(pick_file("[]", Quality::Large), None);
    }
}
