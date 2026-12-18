//! Radio Browser (community database of internet radio stations): the addresses to ask and the reading of the answer.
//! Only builds addresses and reads answers; fetching is the app's job (an external `curl`, with a size limit).

use serde_json::Value;

use crate::archive::percent_encode;
use crate::m3u::Entry;

/// Hosts of the service, tried in this order when one does not answer (the service asks clients to spread the load).
pub const HOSTS: [&str; 4] =
    ["all.api.radio-browser.info", "de1.api.radio-browser.info", "at1.api.radio-browser.info", "nl1.api.radio-browser.info"];

/// How many stations one list holds (the built-in screen shows a handful at a time; the answer stays small).
pub const LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    /// Most voted stations of a country (ISO 3166 code, two letters).
    Country(String),
    /// Most voted stations of a genre (a tag of `catalog::RADIO_TAGS`).
    Tag(String),
}

fn valid_code(c: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The address on `host` for the query; None when the code could not be a country or a tag.
pub fn search_url(host: &str, query: &Query) -> Option<String> {
    let filter = match query {
        Query::Country(c) if valid_code(c, 2, 2) => format!("countrycode={}", c.to_ascii_uppercase()),
        Query::Tag(t) if valid_code(t, 2, 24) => format!("tag={}&tagExact=true", percent_encode(t)),
        _ => return None,
    };
    Some(format!("https://{host}/json/stations/search?{filter}&hidebroken=true&order=votes&reverse=true&limit={LIMIT}"))
}

/// The stations of an answer, in the order given. A station needs a name and an http(s) address; the resolved
/// address is preferred. The codec and the bitrate go in the group ("MP3 128k").
pub fn parse_stations(json: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("not JSON: {e}"))?;
    let rows = v.as_array().ok_or("the answer is not a list")?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let name = r["name"].as_str()?.trim();
            let url = [&r["url_resolved"], &r["url"]]
                .into_iter()
                .filter_map(|u| u.as_str())
                .map(str::trim)
                .find(|u| crate::m3u::is_stream_url(u))?;
            if name.is_empty() {
                return None;
            }
            let codec = r["codec"].as_str().unwrap_or("").trim();
            let kbps = r["bitrate"].as_u64().unwrap_or(0);
            let group = match (codec.is_empty(), kbps) {
                (true, 0) => None,
                (true, k) => Some(format!("{k}k")),
                (false, 0) => Some(codec.to_string()),
                (false, k) => Some(format!("{codec} {k}k")),
            };
            Some(Entry { name: name.to_string(), url: url.to_string(), group, ..Default::default() })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_ask_the_most_voted_working_stations() {
        let u = search_url(HOSTS[0], &Query::Country("fr".into())).unwrap();
        assert_eq!(
            u,
            "https://all.api.radio-browser.info/json/stations/search?countrycode=FR&hidebroken=true&order=votes&reverse=true&limit=100"
        );
        let u = search_url(HOSTS[1], &Query::Tag("jazz".into())).unwrap();
        assert!(u.starts_with("https://de1.api.radio-browser.info/json/stations/search?tag=jazz&tagExact=true&hidebroken=true"));
    }

    #[test]
    fn a_code_that_is_not_a_country_or_a_tag_is_refused() {
        for bad in ["", "f", "fra", "FR", "f r", "fr&x=1", "../x"] {
            assert!(search_url(HOSTS[0], &Query::Country(bad.into())).is_none(), "{bad}");
        }
        for bad in ["", "j", "Jazz", "a&b", "a b", "x".repeat(25).as_str()] {
            assert!(search_url(HOSTS[0], &Query::Tag(bad.into())).is_none(), "{bad}");
        }
    }

    #[test]
    fn stations_are_read_with_the_resolved_address_first() {
        let json = r#"[
          {"name":" FIP ","url":"http://a.example/fip","url_resolved":"https://b.example/fip.mp3","codec":"MP3","bitrate":128},
          {"name":"No resolved","url":"http://c.example/x","url_resolved":"","codec":"","bitrate":0},
          {"name":"Bad address","url":"ftp://d.example/x","url_resolved":"javascript:1"},
          {"name":"","url":"http://e.example/x"},
          {"url":"http://f.example/x"},
          {"name":"Codec only","url_resolved":"http://g.example/x","codec":"AAC","bitrate":0}
        ]"#;
        let s = parse_stations(json).unwrap();
        let got: Vec<_> = s.iter().map(|e| (e.name.as_str(), e.url.as_str(), e.group.as_deref())).collect();
        assert_eq!(
            got,
            [
                ("FIP", "https://b.example/fip.mp3", Some("MP3 128k")),
                ("No resolved", "http://c.example/x", None),
                ("Codec only", "http://g.example/x", Some("AAC")),
            ]
        );
    }

    #[test]
    fn an_answer_that_is_not_a_list_is_an_error() {
        assert!(parse_stations("{}").is_err());
        assert!(parse_stations("<html>").is_err());
        assert_eq!(parse_stations("[]").unwrap(), Vec::new());
    }
}
