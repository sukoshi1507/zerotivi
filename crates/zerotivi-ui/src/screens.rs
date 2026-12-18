// SPDX-License-Identifier: MIT
//! The home screen: title bar, the five tabs, the channel list and the key hints.

use crate::i18n::{tr, Lang, Str};
use crate::style::*;
use crate::widgets::Painter;
use crate::{Canvas, Fonts, SCREEN_H, SCREEN_W};
use zerotivi_core::m3u::Entry;

pub const TAB_COUNT: usize = 5;
pub const TABS: [Str; TAB_COUNT] = [Str::TabTv, Str::TabRetro, Str::TabRadio, Str::TabBrowse, Str::TabFavs];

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

pub struct View<'a> {
    pub status: Status,
    pub lang: Lang,
    pub tab: usize,
    pub selected: usize,
    pub channels: &'a [Entry],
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

fn channel_list(p: &mut Painter, lang: Lang, selected: usize, channels: &[Entry]) {
    if channels.is_empty() {
        p.text_centered(tr(lang, Str::NoChannels), 10, false, DIM, INSET, LIST_TOP, INNER_W, 40);
        return;
    }
    for (i, e) in channels.iter().enumerate() {
        let y = LIST_TOP + i as i32 * ROW_H;
        if y + ROW_H > FOOT_TOP {
            break; // no room left above the footer
        }
        let chosen = i == selected;
        if chosen {
            p.canvas.fill_rounded(INSET, y, INNER_W, ROW_H - 1, SURFACE);
            p.rect(INSET, y, 3, ROW_H - 1, ACCENT);
        }
        let name_x = INSET + 10;
        let name_w = INNER_W - 16;
        p.text(&e.name, 10, chosen, if chosen { TEXT } else { CREAM }, name_x, y + 2, Some(name_w));
    }
}

pub fn render(canvas: &mut Canvas, fonts: &Fonts, view: &View) {
    let mut p = Painter { canvas, fonts };
    p.rect(0, 0, SCREEN_W, SCREEN_H, BACKGROUND);
    p.frame();
    p.bar("ZeroTivi", tr(view.lang, Str::Subtitle));
    tab_bar(&mut p, view.lang, view.tab);
    channel_list(&mut p, view.lang, view.selected, view.channels);
    match view.status {
        Status::Confirm => {
            confirm_box(&mut p, view.lang);
            p.footer(&[("O", tr(view.lang, Str::HintYes)), ("N", tr(view.lang, Str::HintNo))]);
        }
        Status::Starting => notice_bar(&mut p, view.lang, Str::StartingExt),
        Status::Notice(s) => notice_bar(&mut p, view.lang, s),
        Status::ExternalOn | Status::None => p.footer(&footer_hints(view.lang)),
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

/// The hints of the home screen.
pub fn footer_hints(lang: Lang) -> [(&'static str, &'static str); 4] {
    [("↑↓", tr(lang, Str::HintMove)), ("Tab", tr(lang, Str::HintTab)), ("E", tr(lang, Str::HintExt)), ("Esc", tr(lang, Str::HintQuit))]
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
            let hints = footer_hints(lang);
            let tab_w = INNER_W / TAB_COUNT as i32;
            for &s in &TABS {
                assert!(fonts.width(tr(lang, s), 9, true) <= tab_w - 2, "{lang:?} {s:?}");
            }
            let mut probe = Canvas::new(SCREEN_W, SCREEN_H, 0);
            let p = Painter { canvas: &mut probe, fonts: &fonts };
            assert!(p.footer_width(&hints) <= INNER_W - 8, "{lang:?} {}", p.footer_width(&hints));

            let mut first: Option<Vec<u8>> = None;
            for tab in 0..TAB_COUNT {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                let view = View { status: Status::None, lang, tab, selected: 5, channels: &entries };
                render(&mut c, &fonts, &view);
                assert_ne!(c.get(20, LIST_TOP + 5 * ROW_H + 5), Some(BACKGROUND), "{lang:?} {tab}");
                if tab == 0 {
                    first = Some(c.to_rgba());
                }
            }
            let mut again = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut again, &fonts, &View { status: Status::None, lang, tab: 0, selected: 5, channels: &entries });
            assert_eq!(Some(again.to_rgba()), first, "same input, same pixels ({lang:?})");

            let mut empty = Canvas::new(SCREEN_W, SCREEN_H, 0);
            render(&mut empty, &fonts, &View { status: Status::None, lang, tab: 4, selected: 0, channels: &[] });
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
            for s in [Str::StartingExt, Str::NoticeUnavailable, Str::NoticeBusy, Str::NoticeLost, Str::NoticeBack] {
                assert!(fonts.width(tr(lang, s), 9, true) <= INNER_W - 12, "{lang:?} {s:?}");
            }
            let render_status = |status| {
                let mut c = Canvas::new(SCREEN_W, SCREEN_H, 0);
                render(&mut c, &fonts, &View { status, lang, tab: 0, selected: 0, channels: &entries });
                c.to_rgba()
            };
            let plain = render_status(Status::None);
            for status in [Status::ExternalOn, Status::Confirm, Status::Starting, Status::Notice(Str::NoticeBusy)] {
                assert_ne!(render_status(status), plain, "{lang:?} {status:?} must look different");
            }
        }
    }
}
