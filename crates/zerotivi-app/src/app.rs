// SPDX-License-Identifier: MIT
//! Application state and keys of the first ZeroTivi screen: tabs, channel selection and quitting.
//! It does no I/O and starts nothing; the main loop owns the screen and the keyboard.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use zerotivi_core::catalog;
use zerotivi_core::iptv;
use zerotivi_core::m3u::Entry;
use zerotivi_core::radio;
use zerotivi_core::retro::{self as retro_core, Schedule};
use zerotivi_ui::demo::Visualizer;
use zerotivi_ui::i18n::{tr, Lang, Str};
use zerotivi_ui::screens::{Picker, PlaybackView, RetroGuide, RetroNext, Status, View, VizView, BROWSE_TAB};

use crate::content::Content;
use crate::input::Key;
use crate::player::{self, State as PlayerState};
use crate::retro::RetroAnswer;
use crate::tv::{Loaded, Reason};

/// The visualiser's frame period (about 15 images a second) and how long an effect stays.
pub const VIZ_FRAME_MS: u64 = 66;
const VIZ_SWITCH_MS: u64 = 20_000;

/// What marks a favourite as audio only in `favourites.m3u` (its `tvg-id`), for stations that do not look like audio.
const AUDIO_MARK: &str = "audio";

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

/// What the keys ask of the main loop, which owns the external screen and the network workers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// `E`: switch to or from the external screen.
    ToggleExt,
    /// The answer to "do you see the picture on the external screen?".
    Answer(bool),
    /// Fetch this iptv-org list for the Browse tab (the app is already marked as loading).
    Load(iptv::List),
    /// `L` then Enter: the interface language changed (save it, load its font).
    SetLang(Lang),
    /// The favourites changed: write them (in this order) to `favourites.m3u`.
    SaveFavourites(Vec<Entry>),
    /// Fetch these Radio Browser stations for the Browse tab (the app is already marked as loading).
    LoadRadio(radio::Query),
    /// Fetch the Retro schedule of the channel at this index in `Content.retro` (the app is already marked as loading).
    LoadRetro { index: usize, channel: retro_core::Channel },
    /// Enter on a Retro channel: find the address of what is on now (`id`) and play it from `offset` seconds in.
    PlayRetro { index: usize, id: String, name: String, offset: u32 },
    /// Enter on a TV, Radio or Browse row: play this address (`audio_only` on Radio or an audio URL).
    Play { name: String, url: String, audio_only: bool },
    /// Esc while playing: stop the player and go back to the list (it does not quit the app).
    StopPlayback,
}

/// The playback shown on top of the list: its name, the player's latest state and latest RGB565LE frame.
struct Playback {
    name: String,
    /// Without video: the visualiser is shown in place of a picture.
    audio_only: bool,
    state: PlayerState,
    frame: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PickKind {
    Country,
    Category,
    Lang,
}

/// An open picker: the codes it can give and the names shown.
struct PickerState {
    kind: PickKind,
    codes: Vec<&'static str>,
    names: Vec<String>,
    selected: usize,
}

/// The programmes of a Retro channel, opened with Enter: what is on now first, then what follows.
struct RetroList {
    channel: usize,
    title: String,
    items: Vec<String>,
    /// (id, name, seconds to skip) of each row.
    entries: Vec<(String, String, u32)>,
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
    /// `R` on the Browse tab: the list holds Radio Browser stations (audio) instead of iptv-org channels.
    radio_mode: bool,
    /// Which stations the Browse tab shows in radio mode (a country, or a genre).
    radio_query: radio::Query,
    /// The Browse list was asked for (it is fetched when the tab is first shown, not at start).
    browse_asked: bool,
    /// The invented sample list of the Favs tab.
    favs: Vec<Entry>,
    loading: bool,
    /// A message about the Browse list: cache or failure reason, kept until the next answer.
    notice: Option<Str>,
    /// The last channel picked with Enter on Favs (name and quality, no playback).
    pick: Option<String>,
    /// The current playback session, if any; the main loop mirrors the player's state and frames here.
    playback: Option<Playback>,
    /// The radio visualiser, the time it is drawn at (ms since the app started) and when its effect last changed.
    viz: std::cell::RefCell<Visualizer>,
    viz_ms: u64,
    viz_switched: u64,
    picker: Option<PickerState>,
    retro_list: Option<RetroList>,
    status: Status,
    intent: Option<Intent>,
    dirty: bool,
    /// The deterministic Retro schedules already built, by channel index.
    retro_schedules: HashMap<usize, Schedule>,
    /// The Retro channel index the worker is building a schedule for, if any.
    retro_pending: Option<usize>,
    /// The last Retro failure and the channel it belongs to, kept until that channel is asked again.
    retro_error: Option<(usize, Str)>,
    /// The Retro detail panel (now, time left, next titles) is open.
    retro_open: bool,
    /// Unix seconds; injected so that tests do not depend on the real time.
    clock: Box<dyn Fn() -> i64>,
    last_clock: i64,
}

fn system_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

const RETRO_NEXT: usize = 3;
/// The programme list shows what is on now and what follows in the next 24 hours, at most this many rows.
const RETRO_LIST_HORIZON_S: i64 = 24 * 3600;
const RETRO_LIST_MAX: usize = 60;

/// "+23m" or "+1h05": when a programme starts, from now.
fn in_label(secs: i64) -> String {
    let m = secs.max(0) / 60;
    if m < 60 {
        format!("+{m}m")
    } else {
        format!("+{}h{:02}", m / 60, m % 60)
    }
}
const RETRO_HORIZON_S: i64 = 24 * 3600;

/// What is on `schedule` at `now` and the next titles (at most `RETRO_NEXT`), from the core clock functions.
fn guide_at(schedule: &Schedule, now: i64) -> RetroGuide {
    let slots = schedule.upcoming(now, RETRO_HORIZON_S, RETRO_NEXT + 1);
    let first = slots.first().copied().unwrap_or_else(|| schedule.at(now));
    RetroGuide {
        now: schedule.programme(first.index).title.clone(),
        remaining: first.remaining(),
        next: slots
            .iter()
            .skip(1)
            .map(|s| RetroNext { title: schedule.programme(s.index).title.clone(), secs: u32::try_from(s.end - s.start).unwrap_or(0) })
            .collect(),
    }
}

impl App {
    /// `country` is the iptv-org code the Browse tab starts with. Uses the system clock for the Retro tab.
    pub fn new(lang: Lang, arrows: [char; 4], content: Content, country: &str) -> Self {
        Self::with_clock(lang, arrows, content, country, system_now)
    }

    /// Like [`App::new`], with an injected clock returning Unix seconds (tests use a fixed time).
    pub fn with_clock(lang: Lang, arrows: [char; 4], content: Content, country: &str, clock: impl Fn() -> i64 + 'static) -> Self {
        let last_clock = clock();
        let favs = content.favs.clone();
        Self {
            lang,
            want_quit: false,
            tab: Tab::Tv,
            selected: [0; 5],
            arrows,
            content,
            browse: Vec::new(),
            source: iptv::List::Country(country.to_string()),
            radio_mode: false,
            radio_query: radio::Query::Country(country.to_string()),
            browse_asked: false,
            favs,
            loading: false,
            notice: None,
            pick: None,
            playback: None,
            viz: std::cell::RefCell::new(Visualizer::new(0x5eed)),
            viz_ms: 0,
            viz_switched: 0,
            picker: None,
            retro_list: None,
            status: Status::None,
            intent: None,
            dirty: true,
            retro_schedules: HashMap::new(),
            retro_pending: None,
            retro_error: None,
            retro_open: false,
            clock: Box::new(clock),
            last_clock,
        }
    }

    pub fn selected(&self) -> usize {
        self.selected[self.tab.index()]
    }

    pub fn view(&self) -> View<'_> {
        let browse = self.tab == Tab::Browse;
        let retro = self.tab == Tab::Retro;
        let selected = self.selected();
        let play = self.playback.as_ref().map(|pb| PlaybackView {
            name: &pb.name,
            state: pb.state.label(),
            frame: pb.frame.as_deref(),
            viz: (pb.audio_only && !matches!(pb.state, PlayerState::Failed(_)))
                .then_some(VizView { visualizer: &self.viz, t_ms: self.viz_ms }),
        });
        View {
            status: self.status,
            lang: self.lang,
            tab: self.tab.index(),
            selected,
            list: self.current_list(),
            loading: browse && self.loading,
            empty: if retro {
                Str::NoRetro
            } else if self.tab == Tab::Favs {
                Str::NoFavs
            } else {
                Str::NoChannels
            },
            notice: if browse { self.notice } else { None },
            pick: self.pick.as_deref(),
            picker: match (&self.picker, &self.retro_list) {
                (Some(p), _) => Some(Picker {
                    title: tr(
                        self.lang,
                        match p.kind {
                            PickKind::Country => Str::PickCountry,
                            PickKind::Category => Str::PickCategory,
                            PickKind::Lang => Str::PickLang,
                        },
                    ),
                    items: &p.names,
                    selected: p.selected,
                }),
                (None, Some(l)) => Some(Picker { title: &l.title, items: &l.items, selected: l.selected }),
                (None, None) => None,
            },
            retro: if retro { self.retro_guide() } else { None },
            retro_loading: retro && self.retro_pending == Some(selected),
            retro_notice: if retro { self.retro_notice() } else { None },
            retro_open: retro && self.retro_open,
            play,
        }
    }

    /// What is on the selected Retro channel at the injected clock's time, once its schedule is known.
    fn retro_guide(&self) -> Option<RetroGuide> {
        let schedule = self.retro_schedules.get(&self.selected())?;
        Some(guide_at(schedule, (self.clock)()))
    }

    /// The last Retro failure when it belongs to the selected channel.
    fn retro_notice(&self) -> Option<Str> {
        self.retro_error.as_ref().filter(|(i, _)| *i == self.selected()).map(|(_, s)| *s)
    }

    /// Updates the clock-driven screen: the Retro tab is redrawn when the second changed and its guide is known.
    pub fn tick(&mut self) {
        let now = (self.clock)();
        if now != self.last_clock {
            self.last_clock = now;
            if self.clock_ticking() {
                self.dirty = true;
            }
        }
    }

    /// True when the visible screen depends on the clock (the Retro tab with a schedule already built).
    pub fn clock_ticking(&self) -> bool {
        self.tab == Tab::Retro && self.retro_schedules.contains_key(&self.selected())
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

    /// The Retro worker answered for a channel: its schedule is kept by index, or the short reason is kept for that
    /// channel until it is asked again.
    pub fn apply_retro(&mut self, answer: RetroAnswer) {
        let RetroAnswer { index, result } = answer;
        if self.retro_pending == Some(index) {
            self.retro_pending = None;
        }
        match result {
            Ok(schedule) => {
                self.retro_schedules.insert(index, schedule);
                if self.retro_error.as_ref().is_some_and(|(i, _)| *i == index) {
                    self.retro_error = None;
                }
            }
            Err(reason) => self.retro_error = Some((index, reason.notice())),
        }
        self.dirty = true;
    }

    /// True while the visualiser is on screen: the main loop then wakes about 15 times a second.
    pub fn viz_active(&self) -> bool {
        self.playback.as_ref().is_some_and(|pb| pb.audio_only && pb.frame.is_none() && !matches!(pb.state, PlayerState::Failed(_)))
    }

    /// How long until the visualiser's next picture is due (so the main loop sleeps just that long and not a whole
    /// frame period after the time spent drawing and showing the last one).
    pub fn viz_due_in(&self, ms: u64) -> std::time::Duration {
        std::time::Duration::from_millis((self.viz_ms + VIZ_FRAME_MS).saturating_sub(ms).max(1))
    }

    /// Moves the visualiser's clock (ms since the app started); it redraws at most every 66 ms and changes effect
    /// every 20 s.
    pub fn tick_viz(&mut self, ms: u64) {
        if !self.viz_active() || ms < self.viz_ms + VIZ_FRAME_MS {
            return;
        }
        self.viz_ms = ms;
        if ms >= self.viz_switched + VIZ_SWITCH_MS {
            self.viz_switched = ms;
            self.viz.borrow_mut().next_effect();
        }
        self.dirty = true;
    }

    /// True once a picture of the current playback has arrived.
    pub fn has_frame(&self) -> bool {
        self.playback.as_ref().is_some_and(|pb| pb.frame.is_some())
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
            Err(Reason::NoChannels) if self.radio_mode => self.notice = Some(Str::NoticeNoStations),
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
            Tab::Favs => &self.favs,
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
            if self.tab == Tab::Retro {
                self.retro_open = false;
                self.ask_retro();
            }
            self.dirty = true;
        }
    }

    /// Asks for the Browse list once (the first time the tab is shown).
    fn ask_browse_once(&mut self) {
        if !self.browse_asked {
            self.browse_asked = true;
            self.loading = true;
            self.intent = Some(self.browse_intent());
        }
    }

    /// The request for what the Browse tab is set to show.
    fn browse_intent(&self) -> Intent {
        if self.radio_mode {
            Intent::LoadRadio(self.radio_query.clone())
        } else {
            Intent::Load(self.source.clone())
        }
    }

    /// True when this entry of the current tab is played without video.
    fn is_audio(&self, e: &Entry) -> bool {
        self.tab == Tab::Radio || (self.tab == Tab::Browse && self.radio_mode) || e.tvg_id.as_deref() == Some(AUDIO_MARK)
    }

    /// `B`: the selected entry joins the favourites, or leaves them when it is one already. The answer goes to the
    /// message bar and the main loop is asked to write the file.
    fn toggle_favourite(&mut self) {
        let Some(mut e) = self.current_list().get(self.selected()).cloned() else { return };
        if e.url.trim().is_empty() {
            return;
        }
        let label = iptv::clean_name(&e.name);
        let removed = zerotivi_core::m3u::remove(&mut self.favs, &e.url);
        if removed {
            self.pick = Some(format!("{}: {label}", tr(self.lang, Str::FavRemoved)));
            let i = Tab::Favs.index();
            let len = self.favs.len();
            self.selected[i] = if len == 0 { 0 } else { self.selected[i].min(len - 1) };
        } else {
            if self.is_audio(&e) {
                e.tvg_id = Some(AUDIO_MARK.to_string());
            }
            e.name = label.clone();
            zerotivi_core::m3u::add(&mut self.favs, e);
            self.pick = Some(format!("{}: {label}", tr(self.lang, Str::FavAdded)));
        }
        self.intent = Some(Intent::SaveFavourites(self.favs.clone()));
        self.dirty = true;
    }

    /// `R`: the Browse tab shows radio stations, or TV channels again. The other list is asked for again (the disk
    /// cache answers when it is fresh).
    fn toggle_radio(&mut self) {
        self.radio_mode = !self.radio_mode;
        self.browse_asked = true;
        self.browse.clear();
        self.selected[Tab::Browse.index()] = 0;
        self.notice = None;
        self.loading = true;
        self.intent = Some(self.browse_intent());
        self.dirty = true;
    }

    /// Asks for the selected Retro channel's schedule when it is not known yet. Only one channel is ever asked.
    fn ask_retro(&mut self) {
        if self.tab != Tab::Retro {
            return;
        }
        let index = self.selected();
        if self.retro_schedules.contains_key(&index) {
            return;
        }
        if self.retro_pending == Some(index) {
            return;
        }
        let Some(channel) = self.content.retro_channel(index).cloned() else { return };
        self.retro_pending = Some(index);
        if self.retro_error.as_ref().is_some_and(|(i, _)| *i == index) {
            self.retro_error = None;
        }
        self.intent = Some(Intent::LoadRetro { index, channel });
    }

    /// Enter on the Retro tab: opens the programme list of the selected channel (the one on now first), once its
    /// schedule is known.
    fn open_retro_list(&mut self) {
        let channel = self.selected();
        let Some(schedule) = self.retro_schedules.get(&channel) else { return };
        let now = (self.clock)();
        let slots = schedule.upcoming(now, RETRO_LIST_HORIZON_S, RETRO_LIST_MAX);
        let (mut items, mut entries) = (Vec::new(), Vec::new());
        for slot in &slots {
            let prog = schedule.programme(slot.index);
            let label =
                if slot.start <= now { format!("> {}", prog.title) } else { format!("{} {}", in_label(slot.start - now), prog.title) };
            items.push(label);
            // What is on now starts where the clock says; the others from their beginning.
            let skip = if slot.start <= now { slot.offset } else { 0 };
            entries.push((prog.id.clone(), prog.title.clone(), skip));
        }
        let title = self.content.retro.get(channel).map(|e| e.name.clone()).unwrap_or_default();
        self.retro_open = false;
        self.retro_list = Some(RetroList { channel, title, items, entries, selected: 0 });
        self.dirty = true;
    }

    fn on_retro_list_key(&mut self, key: Key) {
        let key = self.direction(key);
        let Some(l) = self.retro_list.as_mut() else { return };
        match key {
            Key::Up => l.selected = (l.selected + l.items.len() - 1) % l.items.len(),
            Key::Down => l.selected = (l.selected + 1) % l.items.len(),
            Key::Esc => self.retro_list = None,
            Key::Enter => {
                let (id, name, offset) = l.entries[l.selected].clone();
                let index = l.channel;
                self.retro_list = None;
                self.playback = Some(Playback { name: name.clone(), audio_only: false, state: PlayerState::Starting, frame: None });
                self.intent = Some(Intent::PlayRetro { index, id, name, offset });
            }
            _ => return,
        }
        self.dirty = true;
    }

    /// The Retro programme's address could not be found: leave the playback screen and say why.
    pub fn retro_play_failed(&mut self, index: usize, reason: crate::retro::Reason) {
        self.playback = None;
        self.retro_error = Some((index, reason.notice()));
        self.dirty = true;
    }

    fn switch_tab(&mut self, forward: bool) {
        let next = if forward { self.tab.next() } else { self.tab.prev() };
        if next != self.tab {
            self.tab = next;
            self.clamp_selection();
            self.retro_open = false;
            if next == Tab::Browse {
                self.ask_browse_once();
            }
            if next == Tab::Retro {
                self.ask_retro();
            }
            self.dirty = true;
        }
    }

    fn open_lang_picker(&mut self) {
        self.picker = Some(PickerState {
            kind: PickKind::Lang,
            codes: zerotivi_ui::i18n::LANGS.iter().map(|l| l.code()).collect(),
            names: zerotivi_ui::i18n::LANGS.iter().map(|l| l.native_name().to_string()).collect(),
            selected: self.lang as usize,
        });
        self.dirty = true;
    }

    fn open_picker(&mut self, kind: PickKind) {
        let lang = self.lang as usize;
        let current = if self.radio_mode {
            match (kind, &self.radio_query) {
                (PickKind::Country, radio::Query::Country(c)) | (PickKind::Category, radio::Query::Tag(c)) => Some(c.as_str()),
                _ => None,
            }
        } else {
            match (kind, &self.source) {
                (PickKind::Country, iptv::List::Country(c)) | (PickKind::Category, iptv::List::Category(c)) => Some(c.as_str()),
                _ => None,
            }
        };
        let items = match (kind, self.radio_mode) {
            (PickKind::Country, _) => catalog::COUNTRIES,
            (PickKind::Category, false) => catalog::CATEGORIES,
            (PickKind::Category, true) => catalog::RADIO_TAGS,
            (PickKind::Lang, _) => return,
        };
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
            Key::Enter if p.kind == PickKind::Lang => {
                let lang = Lang::from_code(p.codes[p.selected]);
                self.picker = None;
                self.lang = lang;
                self.intent = Some(Intent::SetLang(lang));
            }
            Key::Enter => {
                let code = p.codes[p.selected].to_string();
                let country = p.kind == PickKind::Country; // the language is handled above
                self.picker = None;
                if self.radio_mode {
                    self.radio_query = if country { radio::Query::Country(code) } else { radio::Query::Tag(code) };
                } else {
                    self.source = if country { iptv::List::Country(code) } else { iptv::List::Category(code) };
                }
                self.browse_asked = true;
                self.browse.clear();
                self.selected[Tab::Browse.index()] = 0;
                self.notice = None;
                self.loading = true;
                self.intent = Some(self.browse_intent());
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
        if self.retro_list.is_some() {
            self.on_retro_list_key(key);
            return;
        }
        // While a playback is on screen only Esc counts: it stops playback and does not quit the app.
        if self.playback.is_some() {
            if key == Key::Esc {
                self.playback = None;
                self.intent = Some(Intent::StopPlayback);
                self.dirty = true;
            } else if matches!(key, Key::Char('v' | 'V')) && self.viz_active() {
                self.viz.borrow_mut().next_effect();
                self.viz_switched = self.viz_ms;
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
            Key::Char('i' | 'I') if self.tab == Tab::Retro => {
                if !self.current_list().is_empty() {
                    self.retro_open = !self.retro_open;
                    self.dirty = true;
                }
            }
            Key::Char('r' | 'R') if browse => self.toggle_radio(),
            Key::Char('l' | 'L') => self.open_lang_picker(),
            Key::Char('b' | 'B') if self.tab != Tab::Retro => self.toggle_favourite(),
            Key::Char('p' | 'P') if browse => self.open_picker(PickKind::Country),
            Key::Char('g' | 'G') if browse => self.open_picker(PickKind::Category),
            Key::Esc => {
                if self.retro_open {
                    self.retro_open = false;
                } else {
                    self.want_quit = true;
                }
                self.dirty = true;
            }
            Key::Tab => self.switch_tab(true),
            Key::Left => self.switch_tab(false),
            Key::Right => self.switch_tab(true),
            Key::Up => self.move_selection(false),
            Key::Down => self.move_selection(true),
            Key::Enter => match self.tab {
                Tab::Tv | Tab::Radio | Tab::Browse | Tab::Favs => {
                    if let Some(e) = self.current_list().get(self.selected()).cloned() {
                        if !e.url.trim().is_empty() {
                            let name = pick_label(&e);
                            let audio_only = self.is_audio(&e) || player::looks_audio_only(&e.url);
                            self.playback = Some(Playback { name: name.clone(), audio_only, state: PlayerState::Starting, frame: None });
                            self.intent = Some(Intent::Play { name, url: e.url, audio_only });
                            self.dirty = true;
                        }
                    }
                }
                // Retro: Enter opens the channel's programme list (`I` opens the now/next panel).
                Tab::Retro => self.open_retro_list(),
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
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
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

    fn go_to_favs(a: &mut App) {
        for _ in 0..4 {
            a.on_key(Key::Tab);
        }
        assert_eq!(a.tab, Tab::Favs);
    }

    fn saved(a: &mut App) -> Vec<Entry> {
        match a.take_intent() {
            Some(Intent::SaveFavourites(v)) => v,
            other => panic!("expected SaveFavourites, got {other:?}"),
        }
    }

    #[test]
    fn l_opens_the_language_picker_and_enter_changes_the_language() {
        let mut a = app();
        assert_eq!(a.lang, Lang::Fr);
        a.on_key(Key::Char('l'));
        let pk = a.view().picker.expect("open");
        assert_eq!(pk.title, tr(Lang::Fr, Str::PickLang));
        assert_eq!(pk.items, ["Français", "English", "日本語", "中文"]);
        assert_eq!(pk.selected, 0, "the current language is marked");
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), Some(Intent::SetLang(Lang::En)));
        assert_eq!(a.lang, Lang::En);
        assert!(a.view().picker.is_none());
        // Reopened, it marks the new language; Esc leaves it unchanged.
        a.on_key(Key::Char('L'));
        assert_eq!(a.view().picker.unwrap().selected, 1);
        a.on_key(Key::Down);
        a.on_key(Key::Esc);
        assert_eq!(a.take_intent(), None);
        assert_eq!(a.lang, Lang::En);
        // It works on every tab (here Browse, whose own pickers keep working).
        go_to_browse(&mut a);
        a.take_intent();
        a.on_key(Key::Char('l'));
        a.on_key(Key::Esc);
        a.on_key(Key::Char('p'));
        assert_eq!(a.view().picker.unwrap().title, tr(Lang::En, Str::PickCountry));
    }

    #[test]
    fn b_adds_and_removes_a_favourite_and_asks_for_the_file_to_be_written() {
        let mut a = app_with_tv(vec![entry("One (720p) [Not 24/7]"), entry("Two")]);
        a.on_key(Key::Char('b'));
        let favs = saved(&mut a);
        assert_eq!(favs.len(), 1);
        assert_eq!(favs[0].name, "One", "the tags are dropped from the saved name");
        assert_eq!(favs[0].tvg_id, None, "a TV channel is not marked audio");
        assert_eq!(a.view().pick, Some("Added: One"));
        a.on_key(Key::Down);
        a.on_key(Key::Char('B'));
        assert_eq!(saved(&mut a).len(), 2);
        // Same key on the same row removes it again.
        a.on_key(Key::Char('b'));
        let favs = saved(&mut a);
        assert_eq!(favs.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["One"]);
        assert_eq!(a.view().pick, Some("Removed: Two"));
        go_to_favs(&mut a);
        assert_eq!(a.view().list.len(), 1);
    }

    #[test]
    fn favourites_play_and_leave_with_b_and_radio_ones_stay_audio_only() {
        let radio = Entry { name: "Radio One".into(), url: "https://radio.example/live".into(), ..Default::default() };
        let content = Content { radio: vec![radio], ..Default::default() };
        let mut a = App::new(Lang::En, Settings::default().arrows, content, "fr");
        a.on_key(Key::Tab);
        a.on_key(Key::Tab);
        a.on_key(Key::Char('b'));
        let favs = saved(&mut a);
        assert_eq!(favs[0].tvg_id.as_deref(), Some("audio"));
        // What the file holds comes back at the next start: Enter on Favs plays without video.
        let content = Content { favs, ..Default::default() };
        let mut b = App::new(Lang::En, Settings::default().arrows, content, "fr");
        go_to_favs(&mut b);
        b.on_key(Key::Enter);
        assert!(matches!(b.take_intent(), Some(Intent::Play { audio_only: true, .. })));
        b.on_key(Key::Esc);
        b.take_intent();
        b.on_key(Key::Char('b'));
        assert!(saved(&mut b).is_empty());
        assert!(b.view().list.is_empty());
        assert_eq!(b.view().empty, Str::NoFavs);
    }

    #[test]
    fn b_does_nothing_on_retro_or_an_empty_list() {
        let mut a = app();
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        a.take_intent(); // the schedule request of the tab
        a.on_key(Key::Char('b'));
        assert_eq!(a.take_intent(), None);
        let mut b = App::new(Lang::En, Settings::default().arrows, Content::default(), "fr");
        b.on_key(Key::Char('b'));
        assert_eq!(b.take_intent(), None);
    }

    #[test]
    fn each_tab_shows_its_own_list() {
        let mut a = app();
        let tv_len = a.view().list.len();
        assert!(tv_len >= 50, "the owner's TV list");
        assert_eq!(a.view().list[0].group.as_deref(), Some("France"));
        a.on_key(Key::Tab);
        assert!(a.view().list.len() >= 49, "the built-in retro list");
        a.on_key(Key::Tab);
        assert!(a.view().list.len() >= 30, "the owner's radio list");
        a.on_key(Key::Tab);
        assert!(a.view().list.is_empty(), "Browse waits for iptv-org");
        a.on_key(Key::Tab);
        assert!(a.view().list.is_empty(), "no favourite yet");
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
    fn a_radio_shows_the_visualiser_which_moves_changes_with_v_and_leaves_with_a_picture_or_a_failure() {
        let radio = Entry { name: "Radio One".into(), url: "https://radio.example/live".into(), ..Default::default() };
        let content = Content { radio: vec![radio], tv: vec![entry("A TV")], ..Default::default() };
        let mut a = App::new(Lang::En, Settings::default().arrows, content, "fr");
        assert!(!a.viz_active());
        a.on_key(Key::Tab);
        a.on_key(Key::Tab);
        a.on_key(Key::Enter);
        a.take_intent();
        assert!(a.viz_active());
        assert!(a.view().play.unwrap().viz.is_some());
        // It redraws at its own pace, not on every call.
        a.take_dirty();
        a.tick_viz(100);
        assert!(a.take_dirty());
        a.tick_viz(120);
        assert!(!a.take_dirty(), "too soon");
        a.tick_viz(100 + VIZ_FRAME_MS);
        assert!(a.take_dirty());
        // V changes the effect; the effect also changes by itself after 20 s.
        let first = a.viz.borrow().effect();
        a.on_key(Key::Char('v'));
        assert_ne!(a.viz.borrow().effect(), first);
        let second = a.viz.borrow().effect();
        a.tick_viz(100 + VIZ_SWITCH_MS + 10_000);
        assert_ne!(a.viz.borrow().effect(), second);
        // A failure shows the message, not the visualiser; so does a picture.
        a.set_play_state(PlayerState::Failed(crate::player::Failure::FfmpegMissing));
        assert!(!a.viz_active());
        assert!(a.view().play.unwrap().viz.is_none());
        a.on_key(Key::Esc);
        a.take_intent();
        // A TV channel has no visualiser, and the visualiser's key does nothing there.
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Tv);
        a.on_key(Key::Enter);
        assert!(!a.viz_active());
        assert!(a.view().play.unwrap().viz.is_none());
        let before = a.viz.borrow().effect();
        a.on_key(Key::Char('v'));
        assert_eq!(a.viz.borrow().effect(), before);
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
    fn enter_on_retro_never_plays_and_empty_favs_does_nothing() {
        let mut a = app();
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        a.take_intent(); // the schedule request of the tab
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), None, "no schedule yet: nothing to play");
        assert!(a.view().play.is_none());
        // Favs is empty at first and Enter on it does nothing (Left avoids the Browse tab and its fetch).
        a.on_key(Key::Left);
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Favs);
        a.on_key(Key::Enter);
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
        assert_eq!(pk.title, tr(Lang::Fr, Str::PickCountry));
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
    fn r_switches_the_browse_tab_to_radio_stations_and_back() {
        let mut a = app();
        go_to_browse(&mut a);
        a.take_intent();
        a.apply_load(Ok(Loaded { entries: vec![entry("Some TV")], stale: false }));
        a.on_key(Key::Char('r'));
        assert_eq!(a.take_intent(), Some(Intent::LoadRadio(radio::Query::Country("fr".into()))));
        assert!(a.view().list.is_empty(), "the TV list is dropped while the stations load");
        assert!(a.view().loading);
        a.apply_load(Ok(Loaded { entries: vec![entry("Some Radio")], stale: false }));
        // Enter plays a station without video.
        a.on_key(Key::Enter);
        assert!(matches!(a.take_intent(), Some(Intent::Play { audio_only: true, .. })));
        a.on_key(Key::Esc);
        a.take_intent();
        // The genre picker offers the radio genres and asks for stations, not for a TV category.
        a.on_key(Key::Char('g'));
        let pk = a.view().picker.expect("open");
        assert_eq!(pk.items[2], "Jazz");
        a.on_key(Key::Down);
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), Some(Intent::LoadRadio(radio::Query::Tag("jazz".into()))));
        a.on_key(Key::Char('p'));
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), Some(Intent::LoadRadio(radio::Query::Country("be".into()))));
        // An empty answer says stations, not channels.
        a.apply_load(Err(Reason::NoChannels));
        assert_eq!(a.view().notice, Some(Str::NoticeNoStations));
        // Back to TV: the TV country is the one before, untouched by the radio choices.
        a.on_key(Key::Char('R'));
        assert_eq!(a.take_intent(), Some(Intent::Load(iptv::List::Country("fr".into()))));
        a.apply_load(Ok(Loaded { entries: vec![entry("Some TV")], stale: false }));
        a.on_key(Key::Enter);
        assert!(matches!(a.take_intent(), Some(Intent::Play { audio_only: false, .. })));
    }

    #[test]
    fn r_does_nothing_outside_the_browse_tab() {
        let mut a = app();
        a.on_key(Key::Char('r'));
        assert_eq!(a.take_intent(), None);
        assert_eq!(a.tab, Tab::Tv);
    }

    #[test]
    fn the_category_picker_loads_a_category_and_the_names_follow_the_language() {
        let mut a = App::new(Lang::Ja, Settings::default().arrows, Content::default(), "jp");
        go_to_browse(&mut a);
        a.take_intent();
        a.on_key(Key::Char('g'));
        let pk = a.view().picker.expect("open");
        assert_eq!(pk.title, tr(Lang::Ja, Str::PickCategory));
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

    fn retro_content() -> Content {
        let channels = vec![
            retro_core::Channel { name: "Alpha".into(), group: "G".into(), query: "q-alpha".into() },
            retro_core::Channel { name: "Beta".into(), group: "G".into(), query: "q-beta".into() },
            retro_core::Channel { name: "Gamma".into(), group: "G".into(), query: "q-gamma".into() },
        ];
        let retro = channels.iter().map(|c| Entry { name: c.name.clone(), group: Some(c.group.clone()), ..Default::default() }).collect();
        Content { retro, retro_channels: channels, ..Default::default() }
    }

    fn fake_clock(start: i64) -> (Arc<AtomicI64>, impl Fn() -> i64 + 'static) {
        let now = Arc::new(AtomicI64::new(start));
        let reader = Arc::clone(&now);
        (now, move || reader.load(Ordering::SeqCst))
    }

    fn schedule(items: &[(&str, u32)]) -> Schedule {
        Schedule::new(
            items.iter().map(|&(title, secs)| retro_core::Programme { id: title.to_lowercase(), title: title.into(), secs }).collect(),
        )
        .unwrap()
    }

    #[test]
    fn enter_on_a_retro_channel_lists_its_programmes_and_enter_on_one_plays_it() {
        let (_, clock) = fake_clock(retro_core::EPOCH + 70);
        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", clock);
        a.on_key(Key::Tab);
        a.take_intent();
        a.on_key(Key::Enter);
        assert!(a.view().picker.is_none(), "no schedule yet: nothing to list");
        a.apply_retro(RetroAnswer { index: 0, result: Ok(schedule(&[("One", 60), ("Two", 120), ("Three", 600)])) });
        a.on_key(Key::Enter);
        assert_eq!(a.take_intent(), None, "Enter opens the list, it plays nothing yet");
        let list = a.view().picker.expect("the programme list");
        assert_eq!(list.title, "Alpha");
        // 70 s in: "Two" is on (10 s in), then "Three" in 110 s, then the cycle starts again with "One".
        assert_eq!(&list.items[..3], &["> Two".to_string(), "+1m Three".to_string(), "+11m One".to_string()]);
        a.on_key(Key::Esc);
        assert!(a.view().picker.is_none());
        assert!(!a.want_quit, "Esc closes the list");

        a.on_key(Key::Enter);
        a.on_key(Key::Down);
        a.on_key(Key::Enter);
        let intent = a.take_intent();
        let Some(Intent::PlayRetro { index, id, name, offset }) = intent else { panic!("{intent:?}") };
        assert_eq!((index, id.as_str(), name.as_str(), offset), (0, "three", "Three", 0), "a later programme starts from its beginning");
        assert!(a.is_playing());

        // What is on now starts where the clock says.
        a.on_key(Key::Esc);
        assert_eq!(a.take_intent(), Some(Intent::StopPlayback));
        a.on_key(Key::Enter);
        a.on_key(Key::Enter);
        let intent = a.take_intent();
        let Some(Intent::PlayRetro { id, offset, .. }) = intent else { panic!("{intent:?}") };
        assert_eq!((id.as_str(), offset), ("two", 10));
        // The address could not be found: back to the list of channels with the reason.
        a.retro_play_failed(0, crate::retro::Reason::NoNetwork);
        assert!(!a.is_playing());
        assert_eq!(a.view().retro_notice, Some(Str::NoticeNoNetwork));
        assert!(!a.has_frame());
    }

    #[test]
    fn the_retro_tab_asks_one_channel_at_a_time_and_never_at_start() {
        let (_, clock) = fake_clock(retro_core::EPOCH);
        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", clock);
        assert_eq!(a.take_intent(), None, "nothing is fetched at start");
        a.on_key(Key::Tab);
        assert_eq!(a.tab, Tab::Retro);
        let first = retro_core::Channel { name: "Alpha".into(), group: "G".into(), query: "q-alpha".into() };
        assert_eq!(a.take_intent(), Some(Intent::LoadRetro { index: 0, channel: first }));
        assert!(a.view().retro_loading);
        assert!(a.view().retro.is_none());
        assert!(!a.clock_ticking());

        a.apply_retro(RetroAnswer { index: 0, result: Ok(schedule(&[("One", 60)])) });
        assert!(!a.view().retro_loading);
        assert_eq!(a.view().retro.as_ref().unwrap().now, "One");
        assert!(a.clock_ticking());

        a.on_key(Key::Down);
        let second = retro_core::Channel { name: "Beta".into(), group: "G".into(), query: "q-beta".into() };
        assert_eq!(a.take_intent(), Some(Intent::LoadRetro { index: 1, channel: second }));
        assert!(a.view().retro.is_none(), "another channel has no guide yet");
        assert!(a.view().retro_loading);
        a.apply_retro(RetroAnswer { index: 1, result: Ok(schedule(&[("Two", 120)])) });
        assert_eq!(a.view().retro.as_ref().unwrap().now, "Two");

        a.on_key(Key::Down);
        let third = retro_core::Channel { name: "Gamma".into(), group: "G".into(), query: "q-gamma".into() };
        assert_eq!(a.take_intent(), Some(Intent::LoadRetro { index: 2, channel: third }));
        a.apply_retro(RetroAnswer { index: 2, result: Err(crate::retro::Reason::NoProgrammes) });
        assert_eq!(a.view().retro_notice, Some(Str::NoticeNoProgrammes));
        assert!(!a.view().retro_loading);

        a.on_key(Key::Up);
        assert_eq!(a.take_intent(), None, "Beta's schedule is already known");
        assert_eq!(a.view().retro.as_ref().unwrap().now, "Two");
        assert_eq!(a.view().retro_notice, None, "Gamma's notice is not Beta's");
        assert!(a.take_dirty());
        assert_eq!(a.view().list.len(), 3);
    }

    #[test]
    fn the_retro_guide_follows_the_injected_clock_and_redraws_each_second() {
        let (now, clock) = fake_clock(retro_core::EPOCH + 130);
        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", clock);
        a.on_key(Key::Tab);
        a.take_intent();
        a.apply_retro(RetroAnswer { index: 0, result: Ok(schedule(&[("First", 100), ("Second", 200), ("Third", 300)])) });
        let guide = a.view().retro.clone().expect("a guide");
        assert_eq!((guide.now.as_str(), guide.remaining), ("Second", 170));
        let next: Vec<_> = guide.next.iter().map(|n| (n.title.as_str(), n.secs)).collect();
        assert_eq!(next, [("Third", 300), ("First", 100), ("Second", 200)]);
        assert!(a.clock_ticking());

        a.take_dirty();
        a.tick();
        assert!(!a.take_dirty(), "same second, no redraw");
        now.store(retro_core::EPOCH + 299, Ordering::SeqCst);
        assert_eq!(a.view().retro.as_ref().unwrap().remaining, 1, "the view reads the injected clock");
        a.tick();
        assert!(a.take_dirty(), "a new second redraws the countdown");
        now.store(retro_core::EPOCH + 300, Ordering::SeqCst);
        let guide = a.view().retro.clone().unwrap();
        assert_eq!((guide.now.as_str(), guide.remaining), ("Third", 300));
        assert_eq!(guide.next[0].title, "First");
        a.tick();
        assert!(a.take_dirty());

        // Away from Retro the clock does not force redraws.
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Tv);
        a.take_dirty();
        now.store(retro_core::EPOCH + 400, Ordering::SeqCst);
        a.tick();
        assert!(!a.take_dirty());
        assert!(!a.clock_ticking());
    }

    #[test]
    fn i_opens_the_retro_guide_and_escape_closes_it_before_quitting() {
        let (_, clock) = fake_clock(retro_core::EPOCH);
        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", clock);
        a.on_key(Key::Tab);
        a.take_intent();
        a.apply_retro(RetroAnswer { index: 0, result: Ok(schedule(&[("One", 60)])) });
        a.take_dirty();
        a.on_key(Key::Char('i'));
        assert!(a.take_dirty());
        assert!(a.view().retro_open);
        assert_eq!(a.view().pick, None);
        a.on_key(Key::Esc);
        assert!(!a.view().retro_open);
        assert!(!a.want_quit, "Esc closes the guide first");
        a.on_key(Key::Esc);
        assert!(a.want_quit);

        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", fake_clock(retro_core::EPOCH).1);
        a.on_key(Key::Tab);
        a.take_intent();
        a.apply_retro(RetroAnswer { index: 0, result: Ok(schedule(&[("One", 60)])) });
        a.on_key(Key::Char('i'));
        assert!(a.view().retro_open);
        a.on_key(Key::Down);
        assert!(!a.view().retro_open, "moving to another channel closes the guide");
        assert!(a.view().retro.is_none());
    }

    #[test]
    fn a_retro_failure_is_shown_for_its_channel_and_asking_again_clears_it() {
        let (_, clock) = fake_clock(retro_core::EPOCH);
        let mut a = App::with_clock(Lang::En, Settings::default().arrows, retro_content(), "fr", clock);
        a.on_key(Key::Tab);
        a.take_intent();
        a.apply_retro(RetroAnswer { index: 0, result: Err(crate::retro::Reason::NoNetwork) });
        assert_eq!(a.view().retro_notice, Some(Str::NoticeNoNetwork));
        assert!(a.view().retro.is_none());
        assert!(a.view().list.len() == 3, "the channel list stays on screen");
        a.on_key(Key::Left);
        assert_eq!(a.tab, Tab::Tv);
        assert_eq!(a.view().retro_notice, None);
        assert_eq!(a.view().notice, None);
        a.on_key(Key::Right);
        assert_eq!(a.tab, Tab::Retro);
        let first = retro_core::Channel { name: "Alpha".into(), group: "G".into(), query: "q-alpha".into() };
        assert_eq!(a.take_intent(), Some(Intent::LoadRetro { index: 0, channel: first }));
        assert_eq!(a.view().retro_notice, None);
        assert!(a.view().retro_loading);
        // Pressing a move away then back retries the failed channel too.
        a.apply_retro(RetroAnswer { index: 0, result: Err(crate::retro::Reason::NoNetwork) });
        a.on_key(Key::Down);
        a.take_intent();
        a.on_key(Key::Up);
        let first = retro_core::Channel { name: "Alpha".into(), group: "G".into(), query: "q-alpha".into() };
        assert_eq!(a.take_intent(), Some(Intent::LoadRetro { index: 0, channel: first }));
        assert_eq!(a.view().retro_notice, None);
        assert!(a.view().retro_loading);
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
