//! Writes one PNG per visualiser effect: `cargo run -p zerotivi-ui --example demo_png -- DIR [WIDTH HEIGHT]`
use std::path::Path;

use zerotivi_ui::demo::{fake_level, Visualizer};
use zerotivi_ui::{screenshot, Canvas};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: demo_png DIR [WIDTH HEIGHT]");
    let w: i32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(320);
    let h: i32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(170);
    std::fs::create_dir_all(&dir).expect("create the folder");
    let mut v = Visualizer::new(2026);
    for _ in 0..5 {
        let mut c = Canvas::new(w, h, 0);
        let t = 3_000;
        v.draw(&mut c, t, fake_level(t));
        let path = Path::new(&dir).join(format!("{}.png", v.effect().name()));
        screenshot::write_png(&path, &c.to_rgba(), w as u32, h as u32).expect("write the picture");
        println!("{}", path.display());
        v.next_effect();
    }
}
