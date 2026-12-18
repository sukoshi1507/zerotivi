// SPDX-License-Identifier: MIT
//! Application state and keys of the first ZeroTivi screen: tabs, channel selection and quitting.
//! It does no I/O and starts nothing; the main loop owns the screen and the keyboard.

use zerotivi_core::catalog;
use zerotivi_core::iptv;
use zerotivi_core::m3u::Entry;
use zerotivi_ui::i18n::{Lang, Str};
use zerotivi_ui::screens::{Picker, PlaybackView, Status, View, BROWSE_TAB};

use crate::content::Content;
use crate::input::Key;
use crate::player::{self, State as PlayerState};
use crate::tv::{Loaded, Reason};

/// Six invented example channels: no real broadcaster, no real stream address.
pub const SAMPLE_M3U: &str = "\
#EXTM3U
#EXTINF:-1 tvg-id=\"atelier.demo\" group-title=\"Exemple\",Atelier Cinéma
https://atelier.example/live.m3u8
#EXTINF:-1 tvg-id=\"jardin.demo\" group-title=\"Exemple\",Jardin des Sons
https://jardin.example/live.m3u8
#EXTINF:-1 tvg-id=\"horloge.demo\" group-title=\"Exemple\",Horloge Douce
https://horloge.example/live.m3u8
#EXTINF:-1 tvg-id=\"mappemonde.demo\" group-title=\"Exemple\",Mappemonde
https://mappemonde.example/live.m3u8
#EXTINF:-1 tvg-id=\"cuisine.demo\" group-title=\"Exemple\",Cuisine Céleste
https://cuisine.example/live.m3u8
#EXTINF:-1 tvg-id=\"etoiles.demo\" group-title=\"Exemple\",Étoiles du Soir
https://etoiles.example/live.m3u8
";

/// The built-in list, parsed by [`zerotivi_core::m3u`].
pub fn sample_channels() -> Vec<Entry> {
    zerotivi_core::m3u::parse_str(SAMPLE_M3U)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Tv,
    Retro,
    Radio,
    Browse,
    Favs,
}

impl Tab {
    fn index(self) -> usize {
        match self {
            Tab::Tv => 0,
            Tab::Retro => 1,
            Tab::Radio => 2,
            Tab::Browse => 3,
            Tab::Favs => 4,
        }
    }

    fn from_index(i: usize) -> Tab {
        match i {
            0 => Tab::Tv,
            1 => Tab::Retro,
            2 => Tab::Radio,
            3 => Tab::Browse,
            _ => Tab::Favs,
        }
    }

    fn next(self) -> Tab {
        Tab::from_index((self.index() + 1) % 5)
    }

    fn prev(self) -> Tab {
        Tab::from_index((self.index() + 4) % 5)
    }
}

/// What the keys ask of the main loop, which owns the external screen and the network worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// `E`: switch to or from the external screen.
    ToggleExt,
    /// The answer to "do you see the picture on the external screen?".
    Answer(bool),
    /// Fetch this iptv-org list for the Browse tab (the app is already marked as loading).
    Load(iptv::List),
    /// Enter on a TV, Radio or Browse row: play this address (`audio_only` on Radio or an audio URL).
    Play { name: String, url: String, audio_only: bool },
    /// Esc while playing: stop the player and go back to the list (it does not quit the app).
    StopPlayback,
}

/// The playback shown on top of the list: its name, the player's latest state and latest RGB565LE frame.
struct Playback {
    name: String,
    state: PlayerState,
    frame: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickKind {
    Country,
    Category,
}

/// An open picker: the codes it can give and the names shown.
struct PickerState {
    kind: PickKind,
    codes: Vec<&'static str>,
    names: Vec<String>,
    selected: usize,
}

pub struct App {
    pub lang: Lang,
    pub want_quit: bool,
    pub tab: Tab,
    /// The selected row of each tab, so that a tab keeps its place.
    selected: [usize; 5],
    /// Up, down, left, right (`arrows=` of `settings.ini`).
    arrows: [char; 4],
    /// The owner's TV, radio and retro lists.
    content: Content,
    /// The Browse tab's iptv-org list: empty until its first answer.
    browse: Vec<Entry>,
    /// Which iptv-org list the Browse tab shows (a country, or a category).
    source: iptv::List,
    /// The Browse list was asked for (it is fetched when the tab is first shown, not at start).
    browse_asked: bool,
    /// The invented sample list of the Favs tab.
    samples: Vec<Entry>,
    loading: bool,
    /// A message about the Browse list: cache or failure reason, kept until the next answer.
    notice: Option<Str>,
    /// The last channel picked with Enter on Favs (name and quality, no playback).
    pick: Option<String>,
    /// The current playback session, if any; the main loop mirrors the player's state and frames here.
    playback: Option<Playback>,
    picker: Option<PickerState>,
    status: Status,
    intent: Option<Intent>,
    dirty: bool,
}

impl App {
    /// `country` is the iptv-org code the Browse tab starts with.
    pub fn new(lang: Lang, arrows: [char; 4], content: Content, country: &str) -> Self {
        Self {
            lang,
            want_quit: false,
            tab: Tab::Tv,
            selected: [0; 5],
            arrows,
            content,
            browse: Vec::new(),
            source: iptv::List::Country(country.to_string()),
            browse_asked: false,
            samples: sample_channels(),
            loading: false,
            notice: None,
            pick: None,
            playback: None,
            picker: None,
            status: Status::None,
            intent: None,
            dirty: true,
        }
    }

    pub fn selected(&self) -> usize {
        self.selected[self.tab.index()]
    }

    pub fn view(&self) -> View<'_> {
        let browse = self.tab == Tab::Browse;
        let play = self.playback.as_ref().map(|pb| PlaybackView { name: &pb.name, state: pb.state.label(), frame: pb.frame.as_deref() });
        View {
            status: self.status,
            lang: self.lang,
            tab: self.tab.index(),
            selected: self.selected(),
            list: self.current_list(),
            loading: browse && self.loading,
            empty: if self.tab == Tab::Retro { Str::NoRetro } else { Str::NoChannels },
            notice: if browse { self.notice } else { None },
            pick: self.pick.as_deref(),
            picker: self.picker.as_ref().map(|p| Picker {
                title: if p.kind == PickKind::Country { Str::PickCountry } else { Str::PickCategory },
                items: &p.names,
                selected: p.selected,
            }),
            play,
        }
    }

    /// The Browse list is being fetched; an existing list stays on screen.
    pub fn set_loading(&mut self, loading: bool) {
        if loading != self.loading {
            self.loading = loading;
            self.dirty = true;
        }
    }

    /// A message about the Browse list (`None` clears it).
    pub fn set_notice(&mut self, notice: Option<Str>) {
        if notice != self.notice {
            self.notice = notice;
            self.dirty = true;
        }
    }

    /// True while a playback session is on screen (even if it failed: Esc returns to the list).
    pub fn is_playing(&self) -> bool {
        self.playback.is_some()
    }

    /// Mirrors the player state into the playback screen; a change redraws.
    pub fn set_play_state(&mut self, state: PlayerState) {
        if let Some(pb) = self.playback.as_mut() {
            if pb.state != state {
                pb.state = state;
                self.dirty = true;
            }
        }
    }

    /// Shows the latest frame (raw RGB565LE) of the current playback.
    pub fn set_frame(&mut self, frame: Vec<u8>) {
        if let Some(pb) = self.playback.as_mut() {
            pb.frame = Some(frame);
            self.dirty = true;
        }
    }

    /// The worker answered: on success the list is replaced (a stale cached copy says so in the notice);
    /// on failure whatever list is shown stays and the reason is put in the notice.
    pub fn apply_load(&mut self, result: Result<Loaded, Reason>) {
        self.loading = false;
        self.pick = None;
        match result {
            Ok(loaded) => {
                self.browse = loaded.entries;
                self.clamp_selection();
                self.notice = loaded.stale.then_some(Str::NoticeStale);
            }
            Err(reason) => self.notice = Some(reason.notice()),
        }
        self.dirty = true;
    }

    fn current_list(&self) -> &[Entry] {
        match self.tab {
            Tab::Tv => &self.content.tv,
            Tab::Retro => &self.content.retro,
            Tab::Radio => &self.content.radio,
            Tab::Browse => &self.browse,
            Tab::Favs => &self.samples,
        }
    }

    fn clamp_selection(&mut self) {
        let len = self.current_list().len();
        let i = self.tab.index();
        self.selected[i] = if len == 0 { 0 } else { self.selected[i].min(len - 1) };
    }

    /// What the external-screen switch has to say (set by the main loop). A change redraws.
    pub fn status(&self) -> Status {
        self.status
    }

    pub fn set_status(&mut self, status: Status) {
        if status != self.status {
            self.status = status;
            self.dirty = true;
        }
    }

    pub fn take_intent(&mut self) -> Option<Intent> {
        self.intent.take()
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Maps the four configured letters to the direction keys; anything else is unchanged.
    fn direction(&self, key: Key) -> Key {
        let Key::Char(c) = key else { return key };
        let c = c.to_ascii_lowercase();
        let arrows = self.arrows.map(|a| a.to_ascii_lowercase());
        for (i, a) in arrows.iter().enumerate() {
            if *a == c {
                return [Key::Up, Key::Down, Key::Left, Key::Right][i];
            }
        }
        key
    }

    fn move_selection(&mut self, down: bool) {
        let len = self.current_list().len();
        if len == 0 {
            return;
        }
        let cur = self.selected();
        let next = if down { (cur + 1) % len } else { (cur + len - 1) % len };
        if next != cur {
            self.selected[self.tab.index()] = next;
            self.dirty = true;
        }
    }

    /// Asks for the Browse list once (the first time the tab is shown).
    fn ask_browse_once(&mut self) {
        if !self.browse_asked {
            self.browse_asked = true;
            self.loading = true;
            self.intent = Some(Intent::Load(self.source.clone()));
        }
    }

    fn switch_tab(&mut self, forward: bool) {
        let next = if forward { self.tab.next() } else { self.tab.prev() };
        if next != self.tab {
            self.tab = next;
            self.clamp_selection();
            if next == Tab::Browse {
                self.ask_browse_once();
            }
            self.dirty = true;
        }
    }

    fn open_picker(&mut self, kind: PickKind) {
        let lang = self.lang as usize;
        let current = match (kind, &self.source) {
            (PickKind::Country, iptv::List::Country(c)) | (PickKind::Category, iptv::List::Category(c)) => Some(c.as_str()),
            _ => None,
        };
        let items = if kind == PickKind::Country { catalog::COUNTRIES } else { catalog::CATEGORIES };
        let selected = current.and_then(|c| items.iter().position(|(code, _)| *code == c)).unwrap_or(0);
        self.picker = Some(PickerState {
            kind,
            codes: items.iter().map(|(c, _)| *c).collect(),
            names: items.iter().map(|(_, n)| catalog::name(n, lang).to_string()).collect(),
            selected,
        });
        self.dirty = true;
    }

    /// Keys while a picker is open: only moving, choosing and leaving count.
    fn on_picker_key(&mut self, key: Key) {
        let key = self.direction(key);
        let Some(p) = self.picker.as_mut() else { return };
        match key {
            Key::Up => p.selected = (p.selected + p.codes.len() - 1) % p.codes.len(),
            Key::Down => p.selected = (p.selected + 1) % p.codes.len(),
            Key::Esc => self.picker = None,
            Key::Enter => {
                let code = p.codes[p.selected].to_string();
                let list = if p.kind == PickKind::Country { iptv::List::Country(code) } else { iptv::List::Category(code) };
                self.picker = None;
                self.source = list.clone();
                self.browse_asked = true;
                self.browse.clear();
                self.selected[Tab::Browse.index()] = 0;
                self.notice = None;
                self.loading = true;
                self.intent = Some(Intent::Load(list));
            }
            _ => return,
        }
        self.dirty = true;
    }

    /// A key went down. Only presses arrive here: long presses stay ignored, as Gh0st OS reserves long Esc and
    /// long Tab.
    pub fn on_key(&mut self, key: Key) {
        // While the question is on, only the answer counts; Esc means no (it must not quit the app by surprise).
        if self.status == Status::Confirm {
            match key {
                Key::Char('o' | 'O' | 'y' | 'Y') => self.intent = Some(Intent::Answer(true)),
                Key::Char('n' | 'N') | Key::Esc => self.intent = Some(Intent::Answer(false)),
                _ => {}
            }
            return;
        }
        if self.picker.is_some() {
            self.on_picker_key(key);
            return;
        }
        // While a playback is on screen only Esc counts: it stops playback and does not quit the app.
        if self.playback.is_some() {
            if key == Key::Esc {
                self.playback = None;
                self.intent = Some(Intent::StopPlayback);
                self.dirty = true;
            }
            return;
        }
        if self.pick.take().is_some() {
            self.dirty = true;
        }
        let browse = self.tab.index() == BROWSE_TAB;
        match self.direction(key) {
            Key::Char('e' | 'E') => self.intent = Some(Intent::ToggleExt),
            Key::Char('p' | 'P') if browse => self.open_picker(PickKind::Country),
            Key::Char('g' | 'G') if browse => self.open_picker(PickKind::Category),
            Key::Esc => {
                self.want_quit = true;
                self.dirty = true;
            }
            Key::Tab => self.switch_tab(true),
            Key::Left => self.switch_tab(false),
            Key::Right => self.switch_tab(true),
            Key::Up => self.move_selection(false),
            Key::Down => self.move_selection(true),
            Key::Enter => match self.tab {
                Tab::Tv | Tab::Radio | Tab::Browse => {
                    if let Some(e) = self.current_list().get(self.selected()).cloned() {
                        if !e.url.trim().is_empty() {
                            let name = pick_label(&e);
                            let audio_only = self.tab == Tab::Radio || player::looks_audio_only(&e.url);
                            self.playback = Some(Playback { name: name.clone(), state: PlayerState::Starting, frame: None });
                            self.intent = Some(Intent::Play { name, url: e.url, audio_only });
                            self.dirty = true;
                        }
                    }
                }
                // Retro rows have no stream address: Enter does nothing there.
                Tab::Retro => {}
                // Favs keeps the invented samples: Enter only shows the picked name and quality.
                Tab::Favs => {
                    if let Some(label) = self.current_list().get(self.selected()).map(pick_label) {
                        self.pick = Some(label);
                        self.dirty = true;
                    }
                }
            },
            _ => {}
        }
    }
}

/// "Name (720p)": the tags and quality dropped from the name, then the quality put back when known.
fn pick_label(e: &Entry) -> String {
    let name = iptv::clean_name(&e.name);
    match iptv::quality(&e.name) {
        Some(height) => format!("{name} ({height}p)"),
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use zerotivi_core::settings::Settings;

    fn app() -> App {
        App::new(Lang::Fr, Settings::default().arrows, Content::load(None), "fr")
    }

    fn entry(name: &str) -> Entry {
        Entry { name: name.into(), url: format!("https://streams.example/{}", name.len()), ..Default::default() }
    }

    fn app_with_tv(tv: Vec<Entry>) -> App {
        App::new(Lang::En, Settings::default().arrows, Content { tv, ..Default::default() }, "fr")
    }

    fn go_to_browse(a: &mut App) {
        for _ in 0..3 {
            a.on_key(Key::Tab);
        }
        assert_eq!(a.tab, Tab::Browse);
    }

    #[test]
    fn the_sample_has_six_entries_with_invented_addresses() {
        let channels = sample_channels();
        assert_eq!(channels.len(), 6);
        let mut names = BTreeSet::new();
        for e in &channels {
            assert!(names.insert(e.name.clone()), "duplicate name {}", e.name);
            assert!(e.url.contains(".example/"), "not an example address: {}", e.url);
        }
    }

    #[test]
    fn each_tab_shows_its_own_list() {
        let mut a = app();
        let tv_len = a.view().list.len();
        assert!(tv_len >= 60, "the owner's TV list");
        assert_eq!(a.view().list[0].group.as_deref(), Some("France"));
        a.on_key(Key::Tab);
        assert!(a.view().list.len() >= 49, "the built-in retro list");
        a.on_key(Key::Tab);
        assert!(a.view().list.len() >= 30, "the owner's radio list");
        a.on_key(Key::Tab);
        assert!(a.view().list.is_empty(), "Browse waits for iptv-org");
        a.on_key(Key::Tab);
        assert_eq!(a.view().list.len(), 6, "Favs keeps the samples");
        a.on_key(Key::Tab);
        assert_eq!(a.view().list.len(), tv_len);
    }

    #[test]
    fn every_tab_keeps_its_selected_row() {
        let mut a = app();
        a.on_key(Key::Down);
        a.on_key(Key::Down);
        assert_eq!(a.selected(), 2);
        a.on_key(Key::Tab);
        a.on_key(Key::Tab);
        a.on_key(Key::Down);
        assert_eq!(a.selected(), 1);
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.selected(), 2);
    }

    #[test]
    fn arrows_and_letters_move_and_tabs_cycle() {
        let mut a = app_with_tv((0..6).map(|i| entry(&format!("Channel {i}"))).collect());
        assert!(a.take_dirty());
        assert!(!a.take_dirty());
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        a.on_key(Key::Right);
        assert_eq!(a.tab, Tab::Radio);
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Favs);
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Tv);

        a.on_key(Key::Down);
        assert_eq!(a.selected(), 1);
        a.on_key(Key::Up);
        a.on_key(Key::Up);
        assert_eq!(a.selected(), 5);
        a.on_key(Key::Down);
        assert_eq!(a.selected(), 0);
        a.take_dirty();
        a.on_key(Key::Char('x'));
        assert_eq!(a.selected(), 1);
        a.on_key(Key::Char('F'));
        assert_eq!(a.selected(), 0);
        assert!(a.take_dirty());
        a.on_key(Key::Char('q'));
        assert!(!a.take_dirty());
        assert!(!a.want_quit);
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }

    #[test]
    fn the_arrows_setting_changes_the_movement_letters() {
        let mut a = App::new(Lang::Ja, Settings::parse("arrows=wsad\n").arrows, Content::load(None), "jp");
        a.on_key(Key::Char('s'));
        assert_eq!(a.selected(), 1);
        a.on_key(Key::Char('a'));
        assert_eq!(a.tab, Tab::Favs);
        a.on_key(Key::Char('d'));
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Char('x'));
        assert_eq!(a.selected(), 1, "old default letters no longer move");
    }

    #[test]
    fn e_asks_for_the_external_screen_and_the_question_takes_only_its_answers() {
        let mut a = app();
        a.on_key(Key::Char('e'));
        assert_eq!(a.take_intent(), Some(Intent::ToggleExt));
        assert_eq!(a.take_intent(), None);

        a.set_status(Status::Confirm);
        assert!(a.take_dirty());
        for k in [Key::Down, Key::Tab, Key::Char('e'), Key::Char('x'), Key::Enter] {
            a.on_key(k);
            assert_eq!(a.take_intent(), None, "{k:?} is not an answer");
        }
        assert_eq!(a.selected(), 0, "the list does not move behind the question");
        for (k, yes) in [(Key::Char('o'), true), (Key::Char('Y'), true), (Key::Char('n'), false), (Key::Esc, false)] {
            a.on_key(k);
            assert_eq!(a.take_intent(), Some(Intent::Answer(yes)), "{k:?}");
            assert!(!a.want_quit, "Esc during the question does not quit");
        }
        a.set_status(Status::None);
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }

    #[test]
    fn a_new_status_redraws_and_the_same_one_does_not() {
        let mut a = app();
        a.take_dirty();
        a.set_status(Status::ExternalOn);
        assert!(a.take_dirty());
        a.set_status(Status::ExternalOn);
        assert!(!a.take_dirty());
    }

    #[test]
    fn empty_lists_and_other_keys_are_harmless() {
        let mut a = App::new(Lang::Zh, Settings::default().arrows, Content::default(), "cn");
        a.on_key(Key::Down);
        a.on_key(Key::Up);
        a.on_key(Key::Enter);
        assert!(a.view().pick.is_none());
        a.on_key(Key::Char('m'));
        assert_eq!(a.selected(), 0);
        a.on_key(Key::Char('p'));
        assert!(a.view().picker.is_none(), "P only works on Browse");
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }

    #[test]
    fn enter_on_tv_starts_playback_and_esc_stops_it_without_quitting() {
        let first = entry("Alpha News (720p) [Geo-blocked]");
        let first_url = first.url.clone();
        let mut a = app_with_tv(vec![first, entry("Plain Channel")]);
        a.take_dirty();
        a.on_key(Key::Enter);
        assert!(a.take_dirty());
        assert_eq!(a.take_intent(), Some(Intent::Play { name: "Alpha News (720p)".into(), url: first_url, audio_only: false }));
        let v = a.view();
        let play = v.play.expect("the playback screen is shown");
        assert_eq!(play.name, "Alpha News (720p)");
        assert_eq!(play.state, Str::PlayStarting);
        assert!(play.frame.is_none());
        assert_eq!(a.take_intent(), None);
        // While playing, other keys do nothing; Esc stops playback and does not quit the app.
        a.on_key(Key::Down);
        a.on_key(Key::Tab);
        assert_eq!(a.selected(), 0);
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Esc);
        assert_eq!(a.take_intent(), Some(Intent::StopPlayback));
        assert!(!a.want_quit, "Esc only stopped playback");
        assert!(a.view().play.is_none());
        assert!(a.take_dirty());
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }

    #[test]
    fn radio_plays_without_video_and_tv_audio_urls_are_audio_only() {
        let url = "https://radio.example/live.m3u8".to_string();
        let radio = Entry { name: "Radio One".into(), url: url.clone(), ..Default::default() };
        let a = Content { radio: vec![radio], ..Default::default() };
        let mut a = App::new(Lang::En, Settings::default().arrows, a, "fr");
        for _ in 0..2 {
            a.on_key(Key::Tab);
        }
        assert_eq!(a.tab, Tab::Radio);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), Some(Intent::Play { name: "Radio One".into(), url, audio_only: true }));
        assert!(a.view().play.is_some());

        let mp3 = Entry { name: "Radio MP3".into(), url: "https://radio.example/live.mp3".into(), ..Default::default() };
        let mut b = app_with_tv(vec![mp3]);
        b.on_key(Key::Enter);
        assert_eq!(
            b.take_intent(),
            Some(Intent::Play { name: "Radio MP3".into(), url: "https://radio.example/live.mp3".into(), audio_only: true })
        );
        let video = entry("Plain Channel");
        let mut c = app_with_tv(vec![video]);
        c.on_key(Key::Enter);
        assert!(matches!(c.take_intent(), Some(Intent::Play { audio_only: false, .. })));
    }

    #[test]
    fn enter_on_retro_is_ignored_and_favs_keeps_the_picked_name() {
        let mut a = app();
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), None);
        assert!(a.view().play.is_none());
        // Favs still shows the picked sample name (Left avoids the Browse tab and its fetch).
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Favs);
        a.take_dirty();
        a.on_key(Key::Enter);
        assert!(a.take_dirty());
        assert_eq!(a.view().pick, Some("Atelier Cinéma"));
        assert_eq!(a.take_intent(), None);
        assert!(a.view().play.is_none());
    }

    #[test]
    fn the_playback_state_and_frames_follow_the_player() {
        let mut a = app_with_tv(vec![entry("Plain Channel")]);
        a.on_key(Key::Enter);
        a.take_intent();
        a.take_dirty();
        a.set_play_state(PlayerState::Playing);
        assert!(a.take_dirty());
        assert_eq!(a.view().play.unwrap().state, Str::PlayPlaying);
        a.set_play_state(PlayerState::Playing);
        assert!(!a.take_dirty(), "the same state does not redraw");
        a.set_play_state(PlayerState::Failed(player::Failure::FfmpegMissing));
        assert!(a.take_dirty());
        assert_eq!(a.view().play.unwrap().state, Str::NoticeFfmpegMissing);
        let frame = vec![0xAA; 8];
        a.set_frame(frame.clone());
        assert!(a.take_dirty());
        assert_eq!(a.view().play.unwrap().frame, Some(frame.as_slice()));
        // Esc leaves a failed playback screen too.
        a.on_key(Key::Esc);
        assert_eq!(a.take_intent(), Some(Intent::StopPlayback));
        assert!(!a.want_quit);
        assert!(!a.is_playing());
    }

    #[test]
    fn browse_is_fetched_once_when_first_shown_with_the_start_country() {
        let mut a = app();
        assert_eq!(a.take_intent(), None, "nothing is fetched at start");
        go_to_browse(&mut a);
        assert_eq!(a.take_intent(), Some(Intent::Load(iptv::List::Country("fr".into()))));
        assert!(a.view().loading);
        a.on_key(Key::Tab); // Favs
        assert!(!a.view().loading, "the loading line belongs to the Browse tab");
        for _ in 0..4 {
            a.on_key(Key::Tab); // TV, Retro, Radio, Browse
        }
        assert_eq!(a.tab, Tab::Browse);
        assert_eq!(a.take_intent(), None, "asked once");
    }

    #[test]
    fn the_browse_notices_say_loading_stale_cache_and_failure() {
        let mut a = app();
        go_to_browse(&mut a);
        assert!(a.view().loading);
        let entries = vec![entry("One (480p)"), entry("Two")];
        a.apply_load(Ok(Loaded { entries: entries.clone(), stale: false }));
        assert_eq!((a.view().loading, a.view().notice), (false, None));
        assert_eq!(a.view().list, entries.as_slice());
        a.apply_load(Ok(Loaded { entries: entries.clone(), stale: true }));
        assert_eq!(a.view().notice, Some(Str::NoticeStale));
        // A failure keeps the list that is shown and names the reason.
        a.apply_load(Err(Reason::NoNetwork));
        assert_eq!(a.view().list, entries.as_slice());
        assert_eq!(a.view().notice, Some(Str::NoticeNoNetwork));
        a.apply_load(Err(Reason::CurlMissing));
        assert_eq!(a.view().notice, Some(Str::NoticeCurlMissing));
        a.apply_load(Err(Reason::NoChannels));
        assert_eq!(a.view().notice, Some(Str::NoticeNoChannels));
        // The notice is about Browse only.
        a.on_key(Key::Tab);
        assert_eq!(a.view().notice, None);
    }

    #[test]
    fn the_country_picker_starts_on_the_current_country_and_asks_for_the_choice() {
        let mut a = app();
        go_to_browse(&mut a);
        a.take_intent();
        a.apply_load(Ok(Loaded { entries: vec![entry("One")], stale: false }));
        a.on_key(Key::Char('P'));
        let pk = a.view().picker.expect("open");
        assert_eq!(pk.title, Str::PickCountry);
        assert_eq!(pk.selected, 0, "France is first");
        assert_eq!(pk.items[0], "France");
        // Only moving, choosing and leaving count while it is open.
        a.on_key(Key::Char('e'));
        a.on_key(Key::Tab);
        assert_eq!(a.take_intent(), None);
        assert_eq!(a.tab, Tab::Browse);
        a.on_key(Key::Down);
        a.on_key(Key::Up);
        a.on_key(Key::Up);
        let last = catalog::COUNTRIES.len() - 1;
        assert_eq!(a.view().picker.unwrap().selected, last, "wraps around");
        a.on_key(Key::Esc);
        assert!(a.view().picker.is_none());
        assert!(!a.want_quit, "Esc closes the picker, it does not quit");
        assert_eq!(a.view().list.len(), 1, "nothing changed");

        a.on_key(Key::Char('p'));
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        assert!(a.view().picker.is_none());
        assert_eq!(a.take_intent(), Some(Intent::Load(iptv::List::Country("be".into()))));
        assert!(a.view().loading);
        assert!(a.view().list.is_empty(), "the old country's list is dropped");
        // Reopened, it sits on the new choice.
        a.on_key(Key::Char('p'));
        assert_eq!(a.view().picker.unwrap().selected, 1);
    }

    #[test]
    fn the_category_picker_loads_a_category_and_the_names_follow_the_language() {
        let mut a = App::new(Lang::Ja, Settings::default().arrows, Content::default(), "jp");
        go_to_browse(&mut a);
        a.take_intent();
        a.on_key(Key::Char('g'));
        let pk = a.view().picker.expect("open");
        assert_eq!(pk.title, Str::PickCategory);
        assert_eq!(pk.items[1], "ニュース");
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), Some(Intent::Load(iptv::List::Category("news".into()))));
        a.on_key(Key::Char('g'));
        assert_eq!(a.view().picker.unwrap().selected, 1);
        a.on_key(Key::Esc);
        a.on_key(Key::Char('p'));
        assert_eq!(a.view().picker.unwrap().selected, 0, "the country picker does not mark a category");
    }

    #[test]
    fn five_thousand_channels_move_without_slowdown() {
        let mut a = app_with_tv((0..5000).map(|i| entry(&format!("Channel {i:05} (480p)"))).collect());
        let started = std::time::Instant::now();
        for _ in 0..4999 {
            a.on_key(Key::Down);
        }
        assert_eq!(a.selected(), 4999);
        a.on_key(Key::Down);
        assert_eq!(a.selected(), 0, "wraps around");
        a.on_key(Key::Up);
        assert_eq!(a.selected(), 4999);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "took {:?}", started.elapsed());
    }
}
