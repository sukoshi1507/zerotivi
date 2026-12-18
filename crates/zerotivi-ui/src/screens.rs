// SPDX-License-Identifier: MIT
//! The home screen: title bar, the five tabs, the channel list and the key hints.

use crate::i18n::{tr, Lang, Str};
use crate::style::*;
use crate::widgets::Painter;
use crate::{Canvas, Fonts, SCREEN_H, SCREEN_W};
use zerotivi_core::m3u::Entry;

pub const TAB_COUNT: usize = 5;
pub const TABS: [Str; TAB_COUNT] = [Str::TabTv, Str::TabRetro, Str::TabRadio, Str::TabBrowse, Str::TabFavs];
/// Index of the TV tab (the Retro tab is [`RETRO_TAB`], the Browse tab [`BROWSE_TAB`]).
pub const TV_TAB: usize = 0;
/// Index of the Retro tab.
pub const RETRO_TAB: usize = 1;

const TAB_TOP: i32 = CONTENT_TOP + 2;
const TAB_H: i32 = 16;
const LIST_TOP: i32 = TAB_TOP + TAB_H + 2;
const ROW_H: i32 = 16;

/// What the external-screen switch has to say on the home screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    None,
    /// The panel is being powered and initialised.
    Starting,
    /// The picture is also on the external screen.
    ExternalOn,
    /// The test bands are on the external screen: ask whether the user sees them.
    Confirm,
    /// A short message in place of the key hints.
    Notice(Str),
}

/// Size the player asks ffmpeg for: the picture area above the footer.
pub const VIDEO_W: i32 = crate::SCREEN_W;
pub const VIDEO_H: i32 = FOOT_TOP;

/// The playback screen: the channel name, the player state and the latest raw RGB565LE frame.
pub struct PlaybackView<'a> {
    pub name: &'a str,
    pub state: Str,
    pub frame: Option<&'a [u8]>,
    /// Audio only: the visualiser drawn in place of the picture, at this time.
    pub viz: Option<VizView<'a>>,
}

/// The visualiser of a radio playback and the time (milliseconds since the app started) it is drawn at.
pub struct VizView<'a> {
    pub visualizer: &'a std::cell::RefCell<crate::demo::Visualizer>,
    pub t_ms: u64,
}

/// A list the user picks one item from (country, category), drawn over the channel list.
pub struct Picker<'a> {
    pub title: &'a str,
    pub items: &'a [String],
    pub selected: usize,
}

/// One programme of a Retro channel after the one on air.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetroNext {
    pub title: String,
    pub secs: u32,
}

/// What the selected Retro channel shows once its deterministic schedule is known: the programme on air, the time
/// left and the next titles. Built by the app from `Schedule::at` / `upcoming` with its clock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetroGuide {
    pub now: String,
    pub remaining: u32,
    pub next: Vec<RetroNext>,
}

pub struct View<'a> {
    pub status: Status,
    pub lang: Lang,
    pub tab: usize,
    pub selected: usize,
    /// The list of the current tab.
    pub list: &'a [Entry],
    /// The list is being fetched and there is nothing to show yet.
    pub loading: bool,
    /// What to say in place of "no channels" on an empty list.
    pub empty: Str,
    /// A message about the Browse list (cache, network error), kept until the next answer.
    pub notice: Option<Str>,
    /// A channel picked with Enter: its name and quality (no playback yet).
    pub pick: Option<&'a str>,
    pub picker: Option<Picker<'a>>,
    /// What is on the selected Retro channel now and next, once its schedule is known.
    pub retro: Option<RetroGuide>,
    /// The selected Retro channel's schedule is being fetched.
    pub retro_loading: bool,
    /// A message about the Retro tab (no programmes, network failure), kept until the next answer.
    pub retro_notice: Option<Str>,
    /// The Retro detail panel is open (Enter on the Retro tab).
    pub retro_open: bool,
    /// When set, the playback screen replaces the list.
    pub play: Option<PlaybackView<'a>>,
}

fn tab_bar(p: &mut Painter, lang: Lang, active: usize) {
    let active = active.min(TAB_COUNT - 1);
    p.rect(INSET, TAB_TOP, INNER_W, TAB_H, BAR);
    for (i, &s) in TABS.iter().enumerate() {
        let x0 = INSET + i as i32 * INNER_W / TAB_COUNT as i32;
        let x1 = INSET + (i as i32 + 1) * INNER_W / TAB_COUNT as i32;
        let (fill, ink, bold) = if i == active { (ACCENT, CREAM, true) } else { (SURFACE, DIM, false) };
        if i > 0 {
            p.rect(x0 - 1, TAB_TOP, 1, TAB_H, BACKGROUND);
        }
        p.rect(x0, TAB_TOP, x1 - x0, TAB_H, fill);
        p.text_centered(tr(lang, s), 9, bold, ink, x0, TAB_TOP, x1 - x0, TAB_H);
    }
    p.rect(INSET, TAB_TOP + TAB_H, INNER_W, 1, BORDER);
}

/// Only the rows around `selected` are drawn: the list stays cheap with thousands of entries.
/// `label(i)` gives the text of row `i` and, when there is one, a small group shown at the right.
fn rows<'a>(p: &mut Painter, selected: usize, len: usize, label: impl Fn(usize) -> (&'a str, Option<&'a str>)) {
    let rows = (((FOOT_TOP - LIST_TOP) / ROW_H).max(1)) as usize;
    let selected = selected.min(len.saturating_sub(1));
    let first = if selected >= rows { selected + 1 - rows } else { 0 };
    for i in (first..len).take(rows) {
        let y = LIST_TOP + (i - first) as i32 * ROW_H;
        let chosen = i == selected;
        if chosen {
            p.canvas.fill_rounded(INSET, y, INNER_W, ROW_H - 1, SURFACE);
            p.rect(INSET, y, 3, ROW_H - 1, ACCENT);
        }
        let (name, group) = label(i);
        let name_x = INSET + 10;
        let mut name_w = INNER_W - 16;
        if let Some(g) = group {
            let g = p.fonts.clip(g, 8, false, INNER_W / 3);
            let gw = p.fonts.width(&g, 8, false);
            p.text(&g, 8, false, DIM, INSET + INNER_W - gw - 6, y + 4, None);
            name_w -= gw + 8;
        }
        p.text(name, 10, chosen, if chosen { TEXT } else { CREAM }, name_x, y + 2, Some(name_w));
    }
}

fn channel_list(p: &mut Painter, view: &View) {
    let list = view.list;
    if list.is_empty() {
        let s = if view.loading { Str::Loading } else { view.empty };
        p.text_centered(tr(view.lang, s), 10, false, DIM, INSET, LIST_TOP, INNER_W, 40);
        return;
    }
    rows(p, view.selected, list.len(), |i| (list[i].name.as_str(), list[i].group.as_deref()));
}

fn picker_list(p: &mut Painter, picker: &Picker) {
    let title = p.fonts.clip(picker.title, 9, true, INNER_W - 20);
    p.text(&title, 9, true, GOLD, INSET + 10, LIST_TOP, None);
    // The title takes the first row.
    let items = picker.items;
    let shown = ((FOOT_TOP - LIST_TOP) / ROW_H - 1).max(1) as usize;
    let selected = picker.selected.min(items.len().saturating_sub(1));
    let first = if selected >= shown { selected + 1 - shown } else { 0 };
    for i in (first..items.len()).take(shown) {
        let y = LIST_TOP + ROW_H + (i - first) as i32 * ROW_H;
        let chosen = i == selected;
        if chosen {
            p.canvas.fill_rounded(INSET, y, INNER_W, ROW_H - 1, SURFACE);
            p.rect(INSET, y, 3, ROW_H - 1, ACCENT);
        }
        p.text(&items[i], 10, chosen, if chosen { TEXT } else { CREAM }, INSET + 10, y + 2, Some(INNER_W - 16));
    }
}

/// `h:mm:ss` (or `m:ss` under an hour): a time left or a programme length.
pub fn fmt_duration(secs: u32) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// One line in the gap above the footer on the Retro tab: what is on now and the time left, while the schedule is
/// loading, or the notice. The footer keeps its key hints.
fn retro_line(p: &mut Painter, view: &View) {
    let y = FOOT_TOP - 11;
    if view.retro_loading {
        p.text(tr(view.lang, Str::Loading), 9, false, DIM, INSET + 10, y, Some(INNER_W - 16));
        return;
    }
    let Some(g) = &view.retro else { return };
    let time = fmt_duration(g.remaining);
    let tw = p.fonts.width(&time, 9, true);
    p.text(&time, 9, true, GOLD, INSET + INNER_W - 6 - tw, y, None);
    let line = format!("{}: {}", tr(view.lang, Str::RetroNow), g.now);
    p.text(&line, 9, false, PRIMARY, INSET + 10, y, Some(INNER_W - 16 - tw - 8));
}

/// The Retro detail panel (Enter on the Retro tab): the channel, "now: title", the time left and the next titles.
fn retro_detail(p: &mut Painter, view: &View) {
    let (x, y, w, h) = (INSET, LIST_TOP, INNER_W, FOOT_TOP - LIST_TOP);
    p.canvas.bordered(x, y, w, h, SURFACE, 1, BORDER);
    let (ix, iw) = (x + 8, w - 16);
    let channel = view.list.get(view.selected).map_or("", |e| e.name.as_str());
    p.text(channel, 10, true, GOLD, ix, y + 4, Some(iw));
    if let Some(g) = &view.retro {
        let now = format!("{}: {}", tr(view.lang, Str::RetroNow), g.now);
        p.text(&now, 10, true, TEXT, ix, y + 18, Some(iw));
        let left = format!("{} {}", fmt_duration(g.remaining), tr(view.lang, Str::RetroLeft));
        p.text(&left, 9, false, PRIMARY, ix, y + 32, Some(iw));
        if !g.next.is_empty() {
            let next = format!("{}:", tr(view.lang, Str::RetroNext));
            p.text(&next, 9, true, GOLD, ix, y + 46, Some(iw));
            let mut row_y = y + 59;
            for n in &g.next {
                let dur = fmt_duration(n.secs);
                let dw = p.fonts.width(&dur, 9, false);
                p.text(&n.title, 9, false, CREAM, ix, row_y, Some(iw - dw - 6));
                p.text(&dur, 9, false, DIM, ix + iw - dw, row_y, None);
                row_y += 13;
            }
        }
    } else if view.retro_loading {
        p.text_centered(tr(view.lang, Str::Loading), 10, false, DIM, INSET, y, w, h);
    } else if let Some(s) = view.retro_notice {
        p.text_centered(tr(view.lang, s), 9, true, GOLD, INSET, y, w, h);
    }
}

pub fn render(canvas: &mut Canvas, fonts: &Fonts, view: &View) {
    let mut p = Painter { canvas, fonts };
    if let Some(play) = &view.play {
        playback(&mut p, view.lang, play);
        return;
    }
    p.rect(0, 0, SCREEN_W, SCREEN_H, BACKGROUND);
    p.frame();
    p.bar("ZeroTivi", tr(view.lang, Str::Subtitle));
    tab_bar(&mut p, view.lang, view.tab);
    let retro_detail_open = view.picker.is_none() && view.retro_open && view.tab == RETRO_TAB;
    match &view.picker {
        Some(picker) => picker_list(&mut p, picker),
        None if retro_detail_open => retro_detail(&mut p, view),
        None => channel_list(&mut p, view),
    }
    if !retro_detail_open && view.picker.is_none() && view.tab == RETRO_TAB {
        retro_line(&mut p, view);
    }
    match view.status {
        Status::Confirm => {
            confirm_box(&mut p, view.lang);
            p.footer(&[("O", tr(view.lang, Str::HintYes)), ("N", tr(view.lang, Str::HintNo))]);
        }
        Status::Starting => notice_bar(&mut p, view.lang, Str::StartingExt),
        Status::Notice(s) => notice_bar(&mut p, view.lang, s),
        Status::ExternalOn => p.footer(&footer_hints(view.lang, view.tab)),
        Status::None => {
            if view.picker.is_some() {
                p.footer(&picker_hints(view.lang));
            } else if let Some(pick) = view.pick {
                message_bar(&mut p, pick);
            } else if let Some(s) = view.notice {
                notice_bar(&mut p, view.lang, s);
            } else if retro_detail_open {
                p.footer(&[("Esc", tr(view.lang, Str::HintBack))]);
            } else if let Some(s) = view.retro_notice {
                notice_bar(&mut p, view.lang, s);
            } else {
                p.footer(&footer_hints(view.lang, view.tab));
            }
        }
    }
    if view.status == Status::ExternalOn {
        p.text_right("EXT", 9, true, GOLD, INSET + 6, INSET + 3);
    }
}

fn notice_bar(p: &mut Painter, lang: Lang, s: Str) {
    p.rect(INSET, FOOT_TOP, INNER_W, FOOT_H, BAR);
    p.rect(INSET, FOOT_TOP, INNER_W, 1, BORDER);
    p.text_centered(tr(lang, s), 9, true, GOLD, INSET, FOOT_TOP + 1, INNER_W, FOOT_H - 1);
}

/// The playback screen: the picture fills the area above the footer, and the footer line shows the channel
/// name and the player state.
fn playback(p: &mut Painter, lang: Lang, play: &PlaybackView) {
    p.rect(0, 0, SCREEN_W, SCREEN_H, 0);
    let mut effect = None;
    match (&play.viz, play.frame) {
        (_, Some(frame)) => p.canvas.put_rgb565(0, 0, VIDEO_W, VIDEO_H, frame),
        (Some(viz), None) => {
            let mut v = viz.visualizer.borrow_mut();
            // The whole screen is drawn; the footer is painted over its bottom after.
            v.draw(p.canvas, viz.t_ms, crate::demo::fake_level(viz.t_ms));
            effect = Some(v.effect().name());
        }
        (None, None) => p.text_centered(tr(lang, play.state), 12, true, DIM, 0, 0, VIDEO_W, VIDEO_H),
    }
    p.rect(INSET, FOOT_TOP, INNER_W, FOOT_H, BAR);
    p.rect(INSET, FOOT_TOP, INNER_W, 1, BORDER);
    let text = match effect {
        Some(e) => format!("{} · {} · V {e}", play.name, tr(lang, play.state)),
        None => format!("{} · {}", play.name, tr(lang, play.state)),
    };
    let clipped = p.fonts.clip(&text, 9, true, INNER_W - 12);
    p.text_centered(&clipped, 9, true, GOLD, INSET, FOOT_TOP + 1, INNER_W, FOOT_H - 1);
}

/// One line of free text (a picked channel) in the footer bar, clipped when too long.
fn message_bar(p: &mut Painter, text: &str) {
    p.rect(INSET, FOOT_TOP, INNER_W, FOOT_H, BAR);
    p.rect(INSET, FOOT_TOP, INNER_W, 1, BORDER);
    let clipped = p.fonts.clip(text, 9, true, INNER_W - 12);
    p.text_centered(&clipped, 9, true, GOLD, INSET, FOOT_TOP + 1, INNER_W, FOOT_H - 1);
}

/// Index of the Browse tab: the one where the country and category pickers apply.
pub const BROWSE_TAB: usize = 3;

/// The hints of the home screen; the Browse tab trades the tab hint for the two pickers and the Retro tab adds the
/// guide on Enter.
pub fn footer_hints(lang: Lang, tab: usize) -> Vec<(&'static str, &'static str)> {
    if tab == BROWSE_TAB {
        vec![
            ("↑↓", ""),
            ("R", tr(lang, Str::HintRadio)),
            ("P", tr(lang, Str::HintCountry)),
            ("G", tr(lang, Str::HintGenre)),
            ("E", tr(lang, Str::HintExt)),
            ("Esc", tr(lang, Str::HintQuit)),
        ]
    } else if tab == RETRO_TAB {
        vec![
            ("↑↓", tr(lang, Str::HintMove)),
            ("Enter", tr(lang, Str::HintGuide)),
            ("Tab", tr(lang, Str::HintTab)),
            ("E", tr(lang, Str::HintExt)),
            ("Esc", tr(lang, Str::HintQuit)),
        ]
    } else {
        vec![
            ("↑↓", ""),
            ("Tab", tr(lang, Str::HintTab)),
            ("B", tr(lang, Str::HintFav)),
            ("L", tr(lang, Str::HintLang)),
            ("E", tr(lang, Str::HintExt)),
            ("Esc", tr(lang, Str::HintQuit)),
        ]
    }
}

pub fn picker_hints(lang: Lang) -> [(&'static str, &'static str); 3] {
    [("↑↓", tr(lang, Str::HintMove)), ("Enter", tr(lang, Str::HintPick)), ("Esc", tr(lang, Str::HintBack))]
}

const BOX_W: i32 = 236;
const BOX_H: i32 = 56;

/// The question asked while the test bands are on the external screen.
fn confirm_box(p: &mut Painter, lang: Lang) {
    let (x, y) = ((SCREEN_W - BOX_W) / 2, LIST_TOP + 12);
    p.canvas.bordered(x, y, BOX_W, BOX_H, SURFACE, 2, CREAM);
    let lines: Vec<&str> = tr(lang, Str::ConfirmExt).lines().collect();
    let line_h = 16;
    let top = y + (BOX_H - lines.len() as i32 * line_h) / 2;
    for (i, l) in lines.iter().enumerate() {
        p.text_centered(l, 11, true, TEXT, x, top + i as i32 * line_h, BOX_W, line_h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::LANGS;

    const SAMPLE: &str = "\
#EXTM3U
#EXTINF:-1 group-title=\"Demo\",Atelier Cinéma
https://atelier.example/live.m3u8
#EXTINF:-1 group-title=\"Demo\",Jardin des Sons
https://jardin.example/live.m3u8
#EXTINF:-1 group-title=\"Demo\",Horloge Douce
https://horloge.example/live.m3u8
#EXTINF:-1 group-title=\"Demo\",Mappemonde
https://mappemonde.example/live.m3u8
#EXTINF:-1 group-title=\"Demo\",Cuisine Céleste
https://cuisine.example/live.m3u8
#EXTINF:-1 group-title=\"Demo\",Étoiles du Soir
https://etoiles.example/live.m3u8
";

    fn view(status: Status, lang: Lang, tab: usize, selected: usize, list: &[Entry]) -> View<'_> {
        View {
            status,
            lang,
            tab,
            selected,
            list,
            loading: false,
            empty: Str::NoChannels,
            notice: None,
            pick: None,
            picker: None,
            retro: None,
            retro_loading: false,
            retro_notice: None,
            retro_open: false,
            play: None,
        }
    }

    fn sample_guide() -> RetroGuide {
        RetroGuide {
            now: "Patriotic Popeye and the Clockwork Machine".into(),
            remaining: 75,
            next: vec![
                RetroNext { title: "The Silent Clocks of Paris".into(), secs: 510 },
                RetroNext { title: "A Very Long Newsreel Title That Needs Clipping".into(), secs: 3_723 },
                RetroNext { title: "Rocket Pioneers".into(), secs: 90 },
            ],
        }
    }

    #[test]
    fn the_six_rows_fit_between_the_tabs_and_the_footer() {
        const { assert!(LIST_TOP + 6 * ROW_H <= FOOT_TOP) };
    }

    #[test]
    fn every_language_renders_the_home_screen_and_fits_its_labels() {
        let entries = zerotivi_core::m3u::parse_str(SAMPLE);
        assert_eq!(entries.len(), 6);
        for lang in LANGS {
            let Ok(fonts) = Fonts::load(lang) else { return }; // skipped without Noto CJK
            let hints = footer_hints(lang, 0);
            let browse_hints = footer_hints(lang, BROWSE_TAB);
            let retro_hints = footer_hints(lang, RETRO_TAB);
            let pick_hints = picker_hints(lang);
            let tab_w = INNER_W / TAB_COUNT as i32;
            for &s in &TABS {
                assert!(fonts.width(tr(lang, s), 9, true) <= tab_w - 2, "{lang:?} {s:?}");
            }
            let mut probe = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let p = Painter { canvas: &mut probe, fonts: &fonts };
            for h in [&hints[..], &browse_hints[..], &retro_hints[..], &pick_hints[..]] {
                assert!(p.footer_width(h) <= INNER_W - 8, "{lang:?} {}", p.footer_width(h));
            }

            let mut first: Option<Vec<u8>> = None;
            for tab in 0..TAB_COUNT {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                let v = view(Status::None, lang, tab, 5, &entries);
                render(&mut c, &fonts, &v);
                assert_ne!(c.get(20, LIST_TOP + 5 * ROW_H + 5), Some(BACKGROUND), "{lang:?} {tab}");
                if tab == 0 {
                    first = Some(c.to_rgba());
                }
            }
            let mut again = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut again, &fonts, &view(Status::None, lang, 0, 5, &entries));
            assert_eq!(Some(again.to_rgba()), first, "same input, same pixels ({lang:?})");

            let mut empty = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut empty, &fonts, &view(Status::None, lang, 4, 0, &[]));
        }
    }

    #[test]
    fn the_external_screen_states_fit_in_every_language() {
        let entries = zerotivi_core::m3u::parse_str(SAMPLE);
        for lang in LANGS {
            let Ok(fonts) = Fonts::load(lang) else { return };
            let mut probe = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let p = Painter { canvas: &mut probe, fonts: &fonts };
            for line in tr(lang, Str::ConfirmExt).lines() {
                assert!(fonts.width(line, 11, true) <= BOX_W - 12, "{lang:?} {line}");
            }
            assert_eq!(tr(lang, Str::ConfirmExt).lines().count(), 2);
            let yes_no = [("O", tr(lang, Str::HintYes)), ("N", tr(lang, Str::HintNo))];
            assert!(p.footer_width(&yes_no) <= INNER_W - 8);
            for s in [
                Str::StartingExt,
                Str::NoticeUnavailable,
                Str::NoticeBusy,
                Str::NoticeLost,
                Str::NoticeBack,
                Str::Loading,
                Str::NoticeNoNetwork,
                Str::NoticeCurlMissing,
                Str::NoticeNoChannels,
                Str::NoticeStale,
            ] {
                assert!(fonts.width(tr(lang, s), 9, true) <= INNER_W - 12, "{lang:?} {s:?}");
            }
            let render_status = |status| {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                render(&mut c, &fonts, &view(status, lang, 0, 0, &entries));
                c.to_rgba()
            };
            let plain = render_status(Status::None);
            for status in [Status::ExternalOn, Status::Confirm, Status::Starting, Status::Notice(Str::NoticeBusy)] {
                assert_ne!(render_status(status), plain, "{lang:?} {status:?} must look different");
            }

            // The loading placeholder (empty list) and the TV notice differ from the plain screen too.
            let mut loading = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let mut lv = view(Status::None, lang, 0, 0, &[]);
            lv.loading = true;
            render(&mut loading, &fonts, &lv);
            assert_ne!(loading.to_rgba(), plain, "{lang:?} loading");
            let mut notice = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let mut nv = view(Status::None, lang, 0, 0, &entries);
            nv.notice = Some(Str::NoticeNoNetwork);
            render(&mut notice, &fonts, &nv);
            assert_ne!(notice.to_rgba(), plain, "{lang:?} notice");
            let mut picked = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let mut pv = view(Status::None, lang, 0, 0, &entries);
            pv.pick = Some("Atelier Cinéma (720p)");
            render(&mut picked, &fonts, &pv);
            assert_ne!(picked.to_rgba(), plain, "{lang:?} pick");
        }
    }

    #[test]
    fn durations_are_written_as_minutes_seconds_or_hours_minutes_seconds() {
        assert_eq!(fmt_duration(0), "0:00");
        assert_eq!(fmt_duration(59), "0:59");
        assert_eq!(fmt_duration(60), "1:00");
        assert_eq!(fmt_duration(3599), "59:59");
        assert_eq!(fmt_duration(3600), "1:00:00");
        assert_eq!(fmt_duration(3723), "1:02:03");
        assert_eq!(fmt_duration(90_000), "25:00:00");
    }

    #[test]
    fn the_retro_guide_strings_and_panels_fit_in_every_language() {
        let entries = vec![
            Entry { name: "Cartoon Classics".into(), group: Some("Cartoons".into()), ..Default::default() },
            Entry { name: "Cinéma Français".into(), group: Some("French".into()), ..Default::default() },
        ];
        let guide = sample_guide();
        for lang in LANGS {
            let Ok(fonts) = Fonts::load(lang) else { return };
            let mut probe = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let p = Painter { canvas: &mut probe, fonts: &fonts };
            assert!(p.footer_width(&footer_hints(lang, RETRO_TAB)) <= INNER_W - 8, "{lang:?} retro hints");
            for s in [Str::RetroNow, Str::RetroNext, Str::RetroLeft, Str::NoticeNoProgrammes, Str::HintGuide] {
                assert!(fonts.width(tr(lang, s), 9, true) <= INNER_W - 16, "{lang:?} {s:?}");
            }
            // The longest time-left line and the "next" label fit inside the detail panel.
            let left = format!("25:00:00 {}", tr(lang, Str::RetroLeft));
            assert!(fonts.width(&left, 9, false) <= INNER_W - 16, "{lang:?} {left}");
            assert!(fonts.width(&format!("{}:", tr(lang, Str::RetroNext)), 9, true) <= INNER_W - 16, "{lang:?}");

            let render_view = |v: &View| {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                render(&mut c, &fonts, v);
                c.to_rgba()
            };
            let plain = render_view(&view(Status::None, lang, RETRO_TAB, 1, &entries));
            let mut v = view(Status::None, lang, RETRO_TAB, 1, &entries);
            v.retro = Some(guide.clone());
            let with_line = render_view(&v);
            assert_ne!(with_line, plain, "{lang:?} now line");
            v.retro_open = true;
            let detail = render_view(&v);
            assert_ne!(detail, with_line, "{lang:?} detail panel");
            assert_ne!(detail, plain, "{lang:?} detail panel");
            for (loading, notice) in [(true, None), (false, Some(Str::NoticeNoProgrammes)), (false, Some(Str::NoticeNoNetwork))] {
                let mut v = view(Status::None, lang, RETRO_TAB, 1, &entries);
                v.retro_loading = loading;
                v.retro_notice = notice;
                let _ = render_view(&v);
                v.retro_open = true;
                let _ = render_view(&v);
            }
            // The detail panel with no matching schedule but a notice keeps the channel name and shows the notice.
            let mut no_guide = view(Status::None, lang, RETRO_TAB, 1, &entries);
            no_guide.retro_notice = Some(Str::NoticeNoProgrammes);
            let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut c, &fonts, &no_guide);
            no_guide.retro_open = true;
            let mut opened = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut opened, &fonts, &no_guide);
            assert_ne!(opened.to_rgba(), c.to_rgba(), "{lang:?} notice panel");
        }
    }

    fn many(n: usize) -> Vec<Entry> {
        (0..n)
            .map(|i| Entry { name: format!("Channel {i:05}"), url: format!("https://streams.example/{i}"), ..Default::default() })
            .collect()
    }

    #[test]
    fn five_thousand_entries_only_draw_the_visible_window() {
        let entries = many(5000);
        let Ok(fonts) = Fonts::load(Lang::En) else { return };
        let rows = ((FOOT_TOP - LIST_TOP) / ROW_H) as usize;
        assert_eq!(rows, 6);
        let accent_row = |canvas: &Canvas| (0..rows).find(|&r| canvas.get(INSET, LIST_TOP + r as i32 * ROW_H) == Some(ACCENT));
        for &(selected, expected) in &[(0usize, 0usize), (5, 5), (6, 5), (2500, 5), (4999, 5)] {
            let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut c, &fonts, &view(Status::None, Lang::En, 0, selected, &entries));
            assert_eq!(accent_row(&c), Some(expected), "selected {selected}");
        }
    }

    #[test]
    fn a_group_is_shown_at_the_right_and_the_picker_replaces_the_list() {
        let list =
            vec![Entry { name: "France 2".into(), url: "https://a.example/x".into(), group: Some("France".into()), ..Default::default() }];
        let items: Vec<String> = ["France", "Belgique", "Suisse"].iter().map(|s| s.to_string()).collect();
        for lang in LANGS {
            let Ok(fonts) = Fonts::load(lang) else { return };
            let render_view = |v: &View| {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                render(&mut c, &fonts, v);
                c.to_rgba()
            };
            let with_group = render_view(&view(Status::None, lang, 0, 0, &list));
            let mut no_group_list = list.clone();
            no_group_list[0].group = None;
            assert_ne!(with_group, render_view(&view(Status::None, lang, 0, 0, &no_group_list)), "{lang:?}");
            let mut v = view(Status::None, lang, 3, 0, &list);
            let plain = render_view(&v);
            for title in [Str::PickCountry, Str::PickCategory] {
                assert!(fonts.width(tr(lang, title), 9, true) <= INNER_W - 20, "{lang:?}");
                v.picker = Some(Picker { title: tr(lang, title), items: &items, selected: 1 });
                assert_ne!(render_view(&v), plain, "{lang:?} picker");
            }
        }
    }

    #[test]
    fn the_picker_scrolls_to_keep_the_selection_visible() {
        let Ok(fonts) = Fonts::load(Lang::En) else { return };
        let items: Vec<String> = (0..50).map(|i| format!("Item {i}")).collect();
        let list: Vec<Entry> = vec![];
        let shown = ((FOOT_TOP - LIST_TOP) / ROW_H - 1) as usize;
        for selected in [0usize, shown - 1, shown, 25, 49] {
            let mut v = view(Status::None, Lang::En, 3, 0, &list);
            v.picker = Some(Picker { title: tr(Lang::En, Str::PickCountry), items: &items, selected });
            let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut c, &fonts, &v);
            let row = (0..shown).find(|&r| c.get(INSET, LIST_TOP + ROW_H + r as i32 * ROW_H) == Some(ACCENT));
            assert_eq!(row, Some(selected.min(shown - 1)), "selected {selected}");
        }
    }
}
