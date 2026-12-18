// SPDX-License-Identifier: MIT
//! A demoscene-style visualiser for the radio: five effects drawn from the time and a pulse in `0.0..=1.0`.
//!
//! There is no audio analysis, so the pulse is made up (`fake_level`). Drawing is a pure function of the seed, the
//! time and the level (the only state kept is what depends on the canvas size), so a frame can be compared in a test.
//! Made to be cheap on a small ARM board: sine and colour tables are built once, the tunnel is mapped once per size,
//! and the plasma is computed on 2x2 blocks.

use crate::canvas::{Canvas, Rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Plasma,
    CopperBars,
    Starfield,
    Tunnel,
    Scope,
}

const EFFECTS: [Effect; 5] = [Effect::Plasma, Effect::CopperBars, Effect::Starfield, Effect::Tunnel, Effect::Scope];

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::Plasma => "plasma",
            Effect::CopperBars => "copper",
            Effect::Starfield => "stars",
            Effect::Tunnel => "tunnel",
            Effect::Scope => "scope",
        }
    }
}

/// A tiny xorshift generator: the same seed always gives the same stars.
struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// A number in `-range..range`.
    fn signed(&mut self, range: i32) -> i32 {
        (self.next() % (2 * range as u32)) as i32 - range
    }
}

struct Star {
    x: i32,
    y: i32,
    z0: u32,
}

const STARS: usize = 160;

/// What the tunnel needs per pixel, for one canvas size.
struct TunnelMap {
    w: i32,
    h: i32,
    /// (angle 0..255, depth 0..255) of each pixel.
    cells: Vec<(u8, u8)>,
}

pub struct Visualizer {
    effect: usize,
    /// `sin` scaled to -127..=127 over 256 steps.
    sin: [i8; 256],
    /// Colours of the effects: a smooth loop through the family's accent colours.
    pal: [Rgb; 256],
    stars: Vec<Star>,
    tunnel: Option<TunnelMap>,
}

/// The sine of a phase (any integer, 256 per turn), -127..=127.
fn sine(table: &[i8; 256], phase: i32) -> i32 {
    i32::from(table[(phase & 255) as usize])
}

/// Every channel of `c` times `k / 256` (`k` up to 256).
fn shade(c: Rgb, k: u32) -> Rgb {
    let ch = |s: u32| ((((c >> s) & 255) * k) >> 8).min(255) << s;
    ch(16) | ch(8) | ch(0)
}

fn add(a: Rgb, b: Rgb) -> Rgb {
    let ch = |s: u32| ((((a >> s) & 255) + ((b >> s) & 255)).min(255)) << s;
    ch(16) | ch(8) | ch(0)
}

/// A beat-like pulse around 120 BPM with a slow swell, 0.0..=1.0. Same time, same value.
pub fn fake_level(t_ms: u64) -> f32 {
    let phase = (t_ms % 500) as f32 / 500.0;
    let beat = (1.0 - phase).powi(3);
    let swell = 0.65 + 0.35 * (t_ms as f32 / 4000.0).sin();
    (0.2 + 0.8 * beat * swell).clamp(0.0, 1.0)
}

impl Visualizer {
    pub fn new(seed: u32) -> Self {
        let mut sin = [0i8; 256];
        for (i, v) in sin.iter_mut().enumerate() {
            *v = ((i as f32 * std::f32::consts::TAU / 256.0).sin() * 127.0).round() as i8;
        }
        let mut pal = [0; 256];
        for (i, c) in pal.iter_mut().enumerate() {
            let p = i as f32 * std::f32::consts::TAU / 256.0;
            // Orange, cyan and a dark red mixed along the loop.
            let r = 0.5 + 0.5 * p.sin();
            let g = 0.5 + 0.5 * (p + 2.1).sin();
            let b = 0.5 + 0.5 * (p + 4.2).sin();
            let to = |v: f32| (v * 255.0) as u32;
            *c = (to(r) << 16) | (to(g * 0.8) << 8) | to(b);
        }
        let mut rng = Rng(seed | 1);
        let stars = (0..STARS).map(|_| Star { x: rng.signed(500), y: rng.signed(300), z0: rng.next() % 240 }).collect();
        Self { effect: 0, sin, pal, stars, tunnel: None }
    }

    pub fn effect(&self) -> Effect {
        EFFECTS[self.effect]
    }

    pub fn next_effect(&mut self) {
        self.effect = (self.effect + 1) % EFFECTS.len();
    }

    /// Draws the whole canvas for the time `t_ms` and a pulse `level` (clamped to 0.0..=1.0).
    pub fn draw(&mut self, canvas: &mut Canvas, t_ms: u64, level: f32) {
        if canvas.w <= 0 || canvas.h <= 0 {
            return;
        }
        let level = if level.is_nan() { 0.0 } else { level.clamp(0.0, 1.0) };
        // 256 means full brightness; the quiet part of the pulse is a bit dimmer.
        let light = 150 + (level * 106.0) as u32;
        let t = (t_ms & 0xFFFF_FFFF) as i32;
        match self.effect() {
            Effect::Plasma => self.plasma(canvas, t, light),
            Effect::CopperBars => self.copper(canvas, t, level),
            Effect::Starfield => self.starfield(canvas, t, level),
            Effect::Tunnel => self.tunnel(canvas, t, light),
            Effect::Scope => self.scope(canvas, t, level),
        }
    }

    fn plasma(&self, c: &mut Canvas, t: i32, light: u32) {
        let (w, h) = (c.w, c.h);
        let mut y = 0;
        while y < h {
            let mut x = 0;
            while x < w {
                let v = sine(&self.sin, x * 2 + t / 9)
                    + sine(&self.sin, y * 3 + t / 7)
                    + sine(&self.sin, (x + y) + t / 11)
                    + sine(&self.sin, (x - y) * 2 - t / 13);
                let col = shade(self.pal[((v / 3 + 128 + t / 24) & 255) as usize], light);
                c.fill_rect(x, y, 2, 2, col);
                x += 2;
            }
            y += 2;
        }
    }

    fn copper(&self, c: &mut Canvas, t: i32, level: f32) {
        let (w, h) = (c.w, c.h);
        c.fill_rect(0, 0, w, h, 0x08080c);
        let bars = 7;
        let half = 5 + (level * 5.0) as i32;
        // Drawn from the back to the front so a near bar covers a far one.
        for b in 0..bars {
            let phase = b * 37;
            let centre = h / 2 + sine(&self.sin, t / 6 + phase) * (h / 2 - half - 1).max(0) / 127;
            let hue = (b * 36 + t / 30) & 255;
            for dy in -half..=half {
                // A bright core and soft edges.
                let k = 256 - (dy.abs() * 200 / half.max(1)) as u32;
                let col = shade(self.pal[((hue + dy * 2) & 255) as usize], k);
                c.fill_rect(0, centre + dy, w, 1, col);
            }
        }
    }

    fn starfield(&self, c: &mut Canvas, t: i32, level: f32) {
        let (w, h) = (c.w, c.h);
        c.fill_rect(0, 0, w, h, 0x05050a);
        let (cx, cy) = (w / 2, h / 2);
        for s in &self.stars {
            // z runs from far (255) to near (16) and starts again.
            let z = 255 - ((s.z0 as i32 + t / 14) % 240);
            let sx = cx + s.x * 64 / z * w / 320;
            let sy = cy + s.y * 64 / z * h / 170;
            let near = (255 - z) as u32; // 0 far .. 239 near
            let k = (120 + near / 2 + (level * 60.0) as u32).min(256);
            let col = shade(if near > 150 { 0xfff0d8 } else { 0x9fd8ff }, k);
            let size = if near > 190 { 2 } else { 1 };
            c.fill_rect(sx, sy, size, size, col);
        }
    }

    fn tunnel_map(&mut self, w: i32, h: i32) {
        if self.tunnel.as_ref().is_some_and(|m| m.w == w && m.h == h) {
            return;
        }
        let mut cells = Vec::with_capacity((w * h) as usize);
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let angle = (dy.atan2(dx) / std::f32::consts::TAU + 0.5) * 256.0;
                let depth = (6000.0 / (dx * dx + dy * dy).sqrt().max(1.0)).min(255.0);
                cells.push((angle as u8, depth as u8));
            }
        }
        self.tunnel = Some(TunnelMap { w, h, cells });
    }

    fn tunnel(&mut self, c: &mut Canvas, t: i32, light: u32) {
        self.tunnel_map(c.w, c.h);
        let Some(map) = &self.tunnel else { return };
        let (w, h) = (c.w, c.h);
        let (turn, fly) = (t / 40, t / 5);
        for y in 0..h {
            for x in 0..w {
                let (a, d) = map.cells[(y * w + x) as usize];
                let a = i32::from(a) + turn;
                let d = i32::from(d) + fly;
                let checker = ((a >> 4) ^ (d >> 4)) & 1;
                let idx = (d / 2 + t / 30) & 255;
                let base = self.pal[idx as usize];
                // Near the middle the tunnel is far away: it fades.
                let fade = (u32::from(map.cells[(y * w + x) as usize].1) * 2).min(256);
                let col = if checker == 0 { base } else { shade(base, 90) };
                c.set(x, y, shade(col, light * fade / 256));
            }
        }
    }

    fn scope(&self, c: &mut Canvas, t: i32, level: f32) {
        let (w, h) = (c.w, c.h);
        c.fill_rect(0, 0, w, h, 0x07070c);
        // A faint grid.
        for gx in (0..w).step_by(32) {
            c.fill_rect(gx, 0, 1, h, 0x14141c);
        }
        for gy in (0..h).step_by(21) {
            c.fill_rect(0, gy, w, 1, 0x14141c);
        }
        let amp = (h / 2 - 2).max(1) * (30 + (level * 70.0) as i32) / 100;
        let mid = h / 2;
        let wave = |x: i32| mid + (sine(&self.sin, x * 2 + t / 4) * 3 + sine(&self.sin, x * 5 - t / 3) * 2) * amp / (127 * 5);
        let mut prev = wave(0);
        for x in 0..w {
            let y = wave(x);
            let (lo, hi) = (prev.min(y), prev.max(y));
            let col = self.pal[((x * 256 / w.max(1) + t / 20) & 255) as usize];
            c.fill_rect(x, lo, 1, hi - lo + 1, col);
            // A glow above and below the line.
            c.blend(x, lo - 1, col, 90);
            c.blend(x, hi + 1, col, 90);
            c.blend(x, lo - 2, col, 40);
            c.blend(x, hi + 2, col, 40);
            prev = y;
        }
        // The beat as a small mark in the corner.
        let k = (level * 255.0) as u32;
        c.fill_rect(w - 10, 4, 6, 6, add(0x101018, shade(0xffa05a, k)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(effect: usize, w: i32, h: i32, seed: u32, t: u64, level: f32) -> Canvas {
        let mut v = Visualizer::new(seed);
        v.effect = effect;
        let mut c = Canvas::new(w, h, 0);
        v.draw(&mut c, t, level);
        c
    }

    fn differing(a: &Canvas, b: &Canvas) -> usize {
        (0..a.h).flat_map(|y| (0..a.w).map(move |x| (x, y))).filter(|&(x, y)| a.get(x, y) != b.get(x, y)).count()
    }

    #[test]
    fn every_effect_draws_on_any_size() {
        for e in 0..EFFECTS.len() {
            for (w, h) in [(320, 170), (320, 240), (1, 1), (0, 0), (0, 5), (7, 0), (3, 200)] {
                let c = frame(e, w, h, 1, 12_345, 0.5);
                assert_eq!((c.w, c.h), (w, h));
            }
        }
        // Odd levels and times do not panic.
        for (t, l) in [(0, -1.0), (u64::MAX, 2.0), (1, f32::NAN)] {
            for e in 0..EFFECTS.len() {
                frame(e, 40, 30, 0, t, l);
            }
        }
    }

    #[test]
    fn the_same_inputs_give_the_same_pixels_and_other_times_do_not() {
        for (e, effect) in EFFECTS.iter().enumerate() {
            let a = frame(e, 320, 170, 7, 4000, 0.5);
            let b = frame(e, 320, 170, 7, 4000, 0.5);
            assert_eq!(differing(&a, &b), 0, "{:?}", effect);
            let later = frame(e, 320, 170, 7, 4900, 0.5);
            assert!(differing(&a, &later) > 100, "{:?} does not move", effect);
        }
    }

    #[test]
    fn the_pulse_changes_the_picture() {
        for (e, effect) in EFFECTS.iter().enumerate() {
            let quiet = frame(e, 320, 170, 3, 2000, 0.0);
            let loud = frame(e, 320, 170, 3, 2000, 1.0);
            assert!(differing(&quiet, &loud) > 20, "{:?} ignores the level", effect);
        }
    }

    #[test]
    fn every_effect_fills_much_of_the_screen() {
        for (e, effect) in EFFECTS.iter().enumerate() {
            let black = Canvas::new(320, 170, 0);
            let c = frame(e, 320, 170, 5, 3000, 0.5);
            // The scope is a thin line on a dark grid: it covers less than the others.
            let least = if *effect == Effect::Scope { 1 } else { 10 };
            assert!(differing(&black, &c) * 100 > 320 * 170 * least, "{:?}", effect);
        }
    }

    #[test]
    fn the_seed_places_the_stars() {
        let a = frame(2, 320, 170, 1, 500, 0.5);
        let b = frame(2, 320, 170, 2, 500, 0.5);
        assert!(differing(&a, &b) > 20);
    }

    #[test]
    fn the_effects_cycle_and_have_names() {
        let mut v = Visualizer::new(1);
        let mut seen = Vec::new();
        for _ in 0..EFFECTS.len() {
            seen.push(v.effect().name());
            v.next_effect();
        }
        assert_eq!(v.effect(), Effect::Plasma, "back to the first");
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), EFFECTS.len());
    }

    #[test]
    fn the_made_up_pulse_beats_twice_a_second_and_stays_in_range() {
        let at = |ms| fake_level(ms);
        assert_eq!(at(1234), at(1234));
        // The hit is at the start of each half second and fades after it.
        assert!(at(0) > at(250), "{} {}", at(0), at(250));
        assert!(at(500) > at(750));
        for ms in (0..20_000).step_by(37) {
            assert!((0.0..=1.0).contains(&at(ms)), "{ms}");
        }
        let (min, max) = (0..4000).map(at).fold((1.0f32, 0.0f32), |(lo, hi), l| (lo.min(l), hi.max(l)));
        assert!(max - min > 0.3, "{min} {max}");
    }
}
