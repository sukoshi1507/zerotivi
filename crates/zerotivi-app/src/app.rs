// SPDX-License-Identifier: MIT
//! Application state and keys of the first ZeroTivi screen: tabs, channel selection and quitting.
//! It does no I/O and starts nothing; the main loop owns the screen and the keyboard.

use zerotivi_core::m3u::Entry;
use zerotivi_ui::i18n::Lang;
use zerotivi_ui::screens::{Status, View};

use crate::input::Key;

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

/// What the keys ask of the main loop, which owns the external screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// `E`: switch to or from the external screen.
    ToggleExt,
    /// The answer to "do you see the picture on the external screen?".
    Answer(bool),
}

pub struct App {
    pub lang: Lang,
    pub want_quit: bool,
    pub tab: Tab,
    pub selected: usize,
    /// Up, down, left, right (`arrows=` of `settings.ini`).
    arrows: [char; 4],
    channels: Vec<Entry>,
    status: Status,
    intent: Option<Intent>,
    dirty: bool,
}

impl App {
    pub fn new(lang: Lang, arrows: [char; 4], channels: Vec<Entry>) -> Self {
        Self { lang, want_quit: false, tab: Tab::Tv, selected: 0, arrows, channels, status: Status::None, intent: None, dirty: true }
    }

    pub fn view(&self) -> View<'_> {
        View { status: self.status, lang: self.lang, tab: self.tab.index(), selected: self.selected, channels: &self.channels }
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
        let len = self.channels.len();
        if len == 0 {
            return;
        }
        let next = if down { (self.selected + 1) % len } else { (self.selected + len - 1) % len };
        if next != self.selected {
            self.selected = next;
            self.dirty = true;
        }
    }

    fn switch_tab(&mut self, forward: bool) {
        let next = if forward { self.tab.next() } else { self.tab.prev() };
        if next != self.tab {
            self.tab = next;
            self.dirty = true;
        }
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
        match self.direction(key) {
            Key::Char('e' | 'E') => self.intent = Some(Intent::ToggleExt),
            Key::Esc => {
                self.want_quit = true;
                self.dirty = true;
            }
            Key::Tab => self.switch_tab(true),
            Key::Left => self.switch_tab(false),
            Key::Right => self.switch_tab(true),
            Key::Up => self.move_selection(false),
            Key::Down => self.move_selection(true),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use zerotivi_core::settings::Settings;

    fn app() -> App {
        App::new(Lang::Fr, Settings::default().arrows, sample_channels())
    }

    #[test]
    fn the_sample_has_six_entries_with_invented_addresses() {
        let channels = sample_channels();
        assert_eq!(channels.len(), 6);
        let mut names = BTreeSet::new();
        for e in &channels {
            assert!(!e.name.is_empty(), "{e:?}");
            assert!(names.insert(e.name.clone()), "duplicate name {}", e.name);
            assert!(e.url.contains(".example/"), "not an example address: {}", e.url);
            assert!(zerotivi_core::m3u::is_stream_url(&e.url), "{}", e.url);
        }
    }

    #[test]
    fn arrows_and_letters_move_and_tabs_cycle() {
        let mut a = app();
        assert!(a.take_dirty());
        assert!(!a.take_dirty());
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        a.on_key(Key::Right);
        assert_eq!(a.tab, Tab::Radio);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Retro);
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Favs);
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Tv);

        assert_eq!(a.selected, 0);
        a.on_key(Key::Down);
        assert_eq!(a.selected, 1);
        a.on_key(Key::Up);
        assert_eq!(a.selected, 0);
        a.on_key(Key::Up);
        assert_eq!(a.selected, 5);
        a.on_key(Key::Down);
        assert_eq!(a.selected, 0);
        a.take_dirty();
        a.on_key(Key::Char('x'));
        assert_eq!(a.selected, 1);
        a.on_key(Key::Char('F'));
        assert_eq!(a.selected, 0);
        assert!(a.take_dirty());
        a.on_key(Key::Char('q'));
        assert!(!a.take_dirty());
        assert!(!a.want_quit);
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }

    #[test]
    fn the_arrows_setting_changes_the_movement_letters() {
        let mut a = App::new(Lang::Ja, Settings::parse("arrows=wsad\n").arrows, sample_channels());
        a.on_key(Key::Char('s'));
        assert_eq!(a.selected, 1);
        a.on_key(Key::Char('a'));
        assert_eq!(a.tab, Tab::Favs);
        a.on_key(Key::Char('d'));
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Char('w'));
        assert_eq!(a.selected, 0);
        a.on_key(Key::Char('x'));
        assert_eq!(a.selected, 0, "old default letters no longer move");
    }

    #[test]
    fn e_asks_for_the_external_screen_and_the_question_takes_only_its_answers() {
        let mut a = app();
        a.on_key(Key::Char('e'));
        assert_eq!(a.take_intent(), Some(Intent::ToggleExt));
        assert_eq!(a.take_intent(), None);
        a.on_key(Key::Char('E'));
        assert_eq!(a.take_intent(), Some(Intent::ToggleExt));

        a.set_status(Status::Confirm);
        assert!(a.take_dirty());
        for k in [Key::Down, Key::Tab, Key::Char('e'), Key::Char('x'), Key::Enter] {
            a.on_key(k);
            assert_eq!(a.take_intent(), None, "{k:?} is not an answer");
        }
        assert_eq!(a.selected, 0, "the list does not move behind the question");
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
    fn an_empty_list_and_other_keys_are_harmless() {
        let mut a = App::new(Lang::Zh, Settings::default().arrows, Vec::new());
        a.on_key(Key::Down);
        a.on_key(Key::Up);
        a.on_key(Key::Enter);
        a.on_key(Key::Char('m'));
        assert_eq!(a.selected, 0);
        assert!(!a.want_quit);
        a.on_key(Key::Esc);
        assert!(a.want_quit);
    }
}
