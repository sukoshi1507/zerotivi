//! Renders a provisional app icon (a small TV on a dark tile) to a PNG:
//! `cargo run -p zerotivi-ui --example icon -- packaging/icon.png [size]`
//! Placeholder: to be replaced by a real logo of the family (`../zerostack-logos`).
use std::path::Path;

use zerotivi_ui::style::{ACCENT, BACKGROUND, CREAM, PRIMARY, SURFACE};
use zerotivi_ui::{screenshot, Canvas, Fonts, Lang};

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "icon.png".into());
    let n: i32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(256);
    let k = n as f32 / 256.0;
    let s = |v: f32| (v * k).round() as i32;
    let mut c = Canvas::new(n, n, BACKGROUND);
    // antenna
    c.fill_rect(s(96.0), s(22.0), s(6.0), s(40.0), CREAM);
    c.fill_rect(s(154.0), s(22.0), s(6.0), s(40.0), CREAM);
    // the set: a rounded body with a screen
    c.fill_rounded(s(28.0), s(56.0), s(200.0), s(136.0), ACCENT);
    c.fill_rounded(s(40.0), s(68.0), s(176.0), s(112.0), SURFACE);
    c.fill_rounded(s(48.0), s(76.0), s(160.0), s(96.0), 0x0b0b10);
    // a play mark on the screen
    for row in 0..s(48.0) {
        let half = (row.min(s(48.0) - row) as f32 * 0.95) as i32;
        c.fill_rect(s(106.0), s(100.0) + row, half.max(1), 1, PRIMARY);
    }
    let fonts = Fonts::load(Lang::En).expect("Noto fonts");
    let w = fonts.width("TV", s(30.0) as u32, true);
    fonts.draw(&mut c, "TV", (n - w) / 2, s(200.0), s(30.0) as u32, true, CREAM);
    screenshot::write_png(Path::new(&out), &c.to_rgba(), n as u32, n as u32).expect("write the icon");
}
