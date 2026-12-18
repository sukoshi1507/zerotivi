// SPDX-License-Identifier: MIT
//! Building blocks shared by the screens: frame, title bar, footer, text helpers.

use crate::canvas::{Canvas, Rgb};
use crate::font::Fonts;
use crate::style::*;
use crate::{SCREEN_H, SCREEN_W};

pub struct Painter<'a> {
    pub canvas: &'a mut Canvas,
    pub fonts: &'a Fonts,
}

impl Painter<'_> {
    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgb) {
        self.canvas.fill_rect(x, y, w, h, c);
    }

    /// One line, cut with "..." when `max_w` is given and the text is longer.
    pub fn text(&mut self, s: &str, px: u32, bold: bool, color: Rgb, x: i32, y: i32, max_w: Option<i32>) {
        match max_w {
            Some(w) => {
                let clipped = self.fonts.clip(s, px, bold, w);
                self.fonts.draw(self.canvas, &clipped, x, y, px, bold, color);
            }
            None => {
                self.fonts.draw(self.canvas, s, x, y, px, bold, color);
            }
        }
    }

    /// Wrapped text; returns the number of lines drawn.
    pub fn paragraph(&mut self, s: &str, px: u32, color: Rgb, x: i32, y: i32, w: i32) -> usize {
        let lines = self.fonts.wrap(s, px, false, w);
        let lh = self.fonts.line_height(px, false);
        for (i, l) in lines.iter().enumerate() {
            self.fonts.draw(self.canvas, l, x, y + i as i32 * lh, px, false, color);
        }
        lines.len()
    }

    pub fn text_centered(&mut self, s: &str, px: u32, bold: bool, color: Rgb, x: i32, y: i32, w: i32, h: i32) {
        let tw = self.fonts.width(s, px, bold);
        let th = self.fonts.line_height(px, bold);
        self.fonts.draw(self.canvas, s, x + (w - tw) / 2, y + (h - th) / 2, px, bold, color);
    }

    pub fn text_right(&mut self, s: &str, px: u32, bold: bool, color: Rgb, right_margin: i32, y: i32) {
        let w = self.fonts.width(s, px, bold);
        self.text(s, px, bold, color, SCREEN_W - right_margin - w, y, None);
    }

    /// Cream outline, red band, dark line, gold studs (same frame as ZeroTag).
    pub fn frame(&mut self) {
        let (w, h) = (SCREEN_W, SCREEN_H);
        self.rect(0, 0, w, 1, CREAM);
        self.rect(0, h - 1, w, 1, CREAM);
        self.rect(0, 0, 1, h, CREAM);
        self.rect(w - 1, 0, 1, h, CREAM);
        self.rect(1, 1, w - 2, 2, ACCENT);
        self.rect(1, h - 3, w - 2, 2, ACCENT);
        self.rect(1, 1, 2, h - 2, ACCENT);
        self.rect(w - 3, 1, 2, h - 2, ACCENT);
        self.rect(3, 3, w - 6, 1, BACKGROUND);
        self.rect(3, h - 4, w - 6, 1, BACKGROUND);
        self.rect(3, 3, 1, h - 6, BACKGROUND);
        self.rect(w - 4, 3, 1, h - 6, BACKGROUND);
        for (x, y) in [(0, 0), (w - 2, 0), (0, h - 2), (w - 2, h - 2)] {
            self.rect(x, y, 2, 2, BACKGROUND);
        }
        for (x, y) in [(INSET, INSET), (w - INSET - 2, INSET), (INSET, h - INSET - 2), (w - INSET - 2, h - INSET - 2)] {
            self.rect(x, y, 2, 2, PRIMARY);
        }
    }

    /// Title bar: a status dot, the title and a subtitle.
    pub fn bar(&mut self, title: &str, subtitle: &str) {
        self.rect(INSET, INSET, INNER_W, BAR_H, SURFACE);
        self.rect(INSET, INSET + BAR_H - 1, INNER_W, 1, ACCENT);
        self.canvas.fill_circle(INSET as f32 + 11.0, INSET as f32 + 8.5, 3.5, PRIMARY);
        self.text(title, 12, true, TEXT, INSET + 22, INSET + 2, None);
        let sx = INSET + 22 + self.fonts.width(title, 12, true) + 8;
        self.text(subtitle, 10, false, DIM, sx, INSET + 3, Some(SCREEN_W - sx - 52));
    }

    /// At the right of the title bar: the key that changes the language, and the current one.
    pub fn lang_key(&mut self, code: &str) {
        let code = code.to_uppercase();
        let kw = self.fonts.width("F2", 9, false) + 8;
        let x = SCREEN_W - INSET - 6 - kw - 3 - self.fonts.width(&code, 9, false);
        self.canvas.bordered(x, INSET + 2, kw, 13, SURFACE, 2, CREAM);
        self.text_centered("F2", 9, false, TEXT, x + 2, INSET + 4, kw - 4, 9);
        self.text(&code, 9, false, DIM, x + kw + 3, INSET + 2, None);
    }

    /// Footer: key caps with their labels.
    pub fn footer(&mut self, hints: &[(&str, &str)]) {
        self.rect(INSET, FOOT_TOP, INNER_W, FOOT_H, BAR);
        self.rect(INSET, FOOT_TOP, INNER_W, 1, BORDER);
        let mut x = INSET + 6;
        for (key, label) in hints {
            let kw = self.fonts.width(key, 9, false) + 8;
            self.canvas.bordered(x, FOOT_TOP + 3, kw, 13, SURFACE, 2, CREAM);
            self.text_centered(key, 9, false, TEXT, x + 2, FOOT_TOP + 5, kw - 4, 9);
            self.text(label, 9, false, DIM, x + kw + 3, FOOT_TOP + 3, None);
            x += kw + 3 + self.fonts.width(label, 9, false) + 7;
        }
    }

    /// The width the footer needs for these hints.
    pub fn footer_width(&self, hints: &[(&str, &str)]) -> i32 {
        hints.iter().map(|(k, l)| self.fonts.width(k, 9, false) + 8 + 3 + self.fonts.width(l, 9, false) + 7).sum::<i32>() - 7
    }
}
