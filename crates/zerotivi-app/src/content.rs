// SPDX-License-Identifier: MIT
//! The owner's own lists: `channels.m3u` (TV), `radio.m3u` and `retro.txt`. The first two are built into the program
//! (`data/`); a file of the same name in `~/.config/zerotivi/` replaces the built-in one when it holds at least one
//! channel. `retro.txt` (`Name | group | Internet Archive query`) works the same way.

use std::path::Path;

use zerotivi_core::m3u::{self, Entry};
use zerotivi_core::retro;

const TV_M3U: &str = include_str!("../../../data/channels.m3u");
const RETRO_TXT: &str = include_str!("../../../data/retro.txt");
const RADIO_M3U: &str = include_str!("../../../data/radio.m3u");

#[derive(Clone, Debug, Default)]
pub struct Content {
    pub tv: Vec<Entry>,
    pub radio: Vec<Entry>,
    /// The Retro channels as list rows: name and group; the address stays empty (the Archive query is not an address).
    pub retro: Vec<Entry>,
}

/// The user's text when it holds a channel, else the built-in one.
fn playlist(user: Option<String>, built_in: &str) -> Vec<Entry> {
    let streams = |t: &str| -> Vec<Entry> { m3u::parse_str(t).into_iter().filter(|e| m3u::is_stream_url(&e.url)).collect() };
    user.map(|t| streams(&t)).filter(|l| !l.is_empty()).unwrap_or_else(|| streams(built_in))
}

/// The user's text when it holds a channel, else the built-in one.
fn retro_list(user: Option<String>, built_in: &str) -> Vec<Entry> {
    user.map(|t| retro_rows(&t)).filter(|l| !l.is_empty()).unwrap_or_else(|| retro_rows(built_in))
}

fn retro_rows(text: &str) -> Vec<Entry> {
    retro::parse_channels(text)
        .into_iter()
        .map(|c| Entry { name: c.name, group: (!c.group.is_empty()).then_some(c.group), ..Default::default() })
        .collect()
}

impl Content {
    /// `dir` is the config folder (`None`: only the built-in lists).
    pub fn load(dir: Option<&Path>) -> Self {
        let read = |name: &str| dir.and_then(|d| std::fs::read_to_string(d.join(name)).ok());
        Self {
            tv: playlist(read("channels.m3u"), TV_M3U),
            radio: playlist(read("radio.m3u"), RADIO_M3U),
            retro: retro_list(read("retro.txt"), RETRO_TXT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_lists_are_the_owners_and_every_channel_has_a_group_and_an_address() {
        let c = Content::load(None);
        assert!(c.tv.len() >= 60, "{}", c.tv.len());
        assert!(c.radio.len() >= 30, "{}", c.radio.len());
        assert!(c.retro.len() >= 49, "{}", c.retro.len());
        for e in c.tv.iter().chain(&c.radio) {
            assert!(m3u::is_stream_url(&e.url), "{e:?}");
            assert!(e.group.is_some(), "{e:?}");
        }
    }

    #[test]
    fn a_user_file_replaces_the_built_in_one_only_when_it_has_a_channel() {
        let own = "#EXTM3U\n#EXTINF:-1 group-title=\"Mine\",One\nhttps://one.example/a.m3u8\n";
        let l = playlist(Some(own.into()), TV_M3U);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].name, "One");
        assert!(playlist(Some("garbage".into()), TV_M3U).len() >= 60, "an unreadable file falls back");
        assert!(playlist(None, TV_M3U).len() >= 60);
    }

    #[test]
    fn retro_rows_keep_name_and_group() {
        let r = retro_rows("# c\nCinéma muet | Cinéma | collection:silent_films\nbad line\nSans groupe || q\n");
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].name.as_str(), r[0].group.as_deref()), ("Cinéma muet", Some("Cinéma")));
        assert_eq!(r[1].group, None);
    }

    #[test]
    fn files_in_the_config_folder_are_read() {
        let dir = std::env::temp_dir().join(format!("zerotivi-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("retro.txt"), "A | g | q\n").unwrap();
        let c = Content::load(Some(&dir));
        assert_eq!(c.retro.len(), 1, "the user's file wins");
        assert!(c.tv.len() >= 60);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
