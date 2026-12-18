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
    /// The user's favourites (`favourites.m3u`; no built-in list).
    pub favs: Vec<Entry>,
    /// The Retro channels as list rows: name and group; the address stays empty (the Archive query is not an address).
    pub retro: Vec<Entry>,
    /// The Retro channels with their Internet Archive query, in the same order as `retro`.
    pub retro_channels: Vec<retro::Channel>,
}

/// The user's text when it holds a channel, else the built-in one.
fn playlist(user: Option<String>, built_in: &str) -> Vec<Entry> {
    let streams = |t: &str| -> Vec<Entry> { m3u::parse_str(t).into_iter().filter(|e| m3u::is_stream_url(&e.url)).collect() };
    user.map(|t| streams(&t)).filter(|l| !l.is_empty()).unwrap_or_else(|| streams(built_in))
}

/// The user's text when it holds a channel, else the built-in one.
fn retro_list(user: Option<String>, built_in: &str) -> Vec<retro::Channel> {
    let channels = |t: &str| retro::parse_channels(t);
    user.map(|t| channels(&t)).filter(|l| !l.is_empty()).unwrap_or_else(|| channels(built_in))
}

fn retro_channel_row(c: &retro::Channel) -> Entry {
    Entry { name: c.name.clone(), group: (!c.group.is_empty()).then(|| c.group.clone()), ..Default::default() }
}

#[cfg(test)]
fn retro_rows(text: &str) -> Vec<Entry> {
    retro::parse_channels(text).iter().map(retro_channel_row).collect()
}

impl Content {
    /// `dir` is the config folder (`None`: only the built-in lists).
    pub fn load(dir: Option<&Path>) -> Self {
        let read = |name: &str| dir.and_then(|d| std::fs::read_to_string(d.join(name)).ok());
        let retro_channels = retro_list(read("retro.txt"), RETRO_TXT);
        let retro = retro_channels.iter().map(retro_channel_row).collect();
        let favs = read("favourites.m3u").map(|t| playlist(Some(t), "")).unwrap_or_default();
        Self { tv: playlist(read("channels.m3u"), TV_M3U), radio: playlist(read("radio.m3u"), RADIO_M3U), favs, retro, retro_channels }
    }

    /// The Retro channel at `index` (with its Archive query), aligned with `retro`.
    pub fn retro_channel(&self, index: usize) -> Option<&retro::Channel> {
        self.retro_channels.get(index).filter(|_| index < self.retro.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_lists_are_the_owners_and_every_channel_has_a_group_and_an_address() {
        let c = Content::load(None);
        assert!(c.tv.len() >= 50, "{}", c.tv.len());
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
        assert!(playlist(Some("garbage".into()), TV_M3U).len() >= 50, "an unreadable file falls back");
        assert!(playlist(None, TV_M3U).len() >= 50);
    }

    #[test]
    fn favourites_come_from_the_users_file_only() {
        assert!(Content::load(None).favs.is_empty());
        let dir = std::env::temp_dir().join(format!("zerotivi-favs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("favourites.m3u"), "#EXTM3U\n#EXTINF:-1 tvg-id=\"audio\",FIP\nhttps://fip.example/x\nnot a stream\n")
            .unwrap();
        let favs = Content::load(Some(&dir)).favs;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(favs.len(), 1);
        assert_eq!((favs[0].name.as_str(), favs[0].tvg_id.as_deref()), ("FIP", Some("audio")));
    }

    #[test]
    fn the_channels_kept_apart_are_valid_and_not_in_the_built_in_list() {
        let apart = playlist(Some(include_str!("../../../data/channels-elsewhere.m3u").into()), "");
        assert!(apart.len() >= 8);
        let built_in = playlist(None, TV_M3U);
        assert!(apart.iter().all(|a| built_in.iter().all(|b| b.url != a.url)));
    }

    #[test]
    fn retro_rows_keep_name_and_group() {
        let r = retro_rows("# c\nCinéma muet | Cinéma | collection:silent_films\nbad line\nSans groupe || q\n");
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].name.as_str(), r[0].group.as_deref()), ("Cinéma muet", Some("Cinéma")));
        assert_eq!(r[1].group, None);
    }

    #[test]
    fn the_retro_queries_are_kept_in_order_alongside_the_rows() {
        let c = Content::load(None);
        assert_eq!(c.retro.len(), c.retro_channels.len());
        assert_eq!(c.retro_channel(0).map(|ch| ch.name.as_str()), Some(c.retro[0].name.as_str()));
        assert!(c.retro_channel(0).is_some_and(|ch| ch.query.contains("collection:classic_cartoons")));
        assert!(c.retro_channels.iter().all(|ch| !ch.query.is_empty()));
        assert!(c.retro_channel(c.retro.len()).is_none());
        let garbage = Content { retro: vec![entry_row("A")], ..Default::default() };
        assert!(garbage.retro_channel(0).is_none(), "no query, no channel");
    }

    fn entry_row(name: &str) -> Entry {
        Entry { name: name.into(), ..Default::default() }
    }

    #[test]
    fn files_in_the_config_folder_are_read() {
        let dir = std::env::temp_dir().join(format!("zerotivi-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("retro.txt"), "A | g | q\n").unwrap();
        let c = Content::load(Some(&dir));
        assert_eq!(c.retro.len(), 1, "the user's file wins");
        assert!(c.tv.len() >= 50);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
