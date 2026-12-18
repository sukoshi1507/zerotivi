// SPDX-License-Identifier: MIT
//! ZeroTivi: internet TV and radio for the CardputerZero.
//!
//!   zerotivi [--lang fr|en|ja|zh] [--demo home --png OUT.png]
//!
//! `--demo home --png` renders the home screen to a file and exits (no display, no keyboard, no settings read).

mod app;
mod fb;
mod gh0st;
mod input;

use app::{sample_channels, App};
use input::{Key, KeyRouter, Keypad, Routed};
use std::path::{Path, PathBuf};
use std::time::Instant;
use zerotivi_core::settings::Settings;
use zerotivi_ui::screenshot;
use zerotivi_ui::{screens, Canvas, Fonts, Lang, SCREEN_H, SCREEN_W};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn fail(msg: &str) -> ! {
    eprintln!("zerotivi: {msg}");
    std::process::exit(1)
}

fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(PathBuf::from);
    let base = base.or_else(|| std::env::var_os("HOME").filter(|d| !d.is_empty()).map(|h| Path::new(&h).join(".config")));
    base.map(|b| b.join("zerotivi"))
}

fn load_settings() -> Settings {
    config_dir()
        .and_then(|d| std::fs::read_to_string(d.join("settings.ini")).ok())
        .map_or_else(Settings::default, |text| Settings::parse(&text))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let demo = args.iter().any(|a| a == "--demo");
    if demo && arg_value(&args, "--demo").as_deref() != Some("home") {
        fail("--demo home");
    }
    let png = arg_value(&args, "--png");
    // A capture is deterministic: fixed language unless --lang says otherwise, and the default settings.
    let capture = png.is_some() || demo;
    let lang = match arg_value(&args, "--lang") {
        Some(l) => Lang::from_code(&l),
        None if capture => Lang::default(),
        None => Lang::from_code(&std::env::var("LANG").unwrap_or_default()),
    };
    let settings = if capture { Settings::default() } else { load_settings() };
    let app = App::new(lang, settings.arrows, sample_channels());
    let fonts = Fonts::load(app.lang).unwrap_or_else(|e| fail(&e));
    if let Some(out) = png {
        // The home screen has no animation: the same arguments give the same pixels at any time.
        let mut canvas = Canvas::new(SCREEN_W, SCREEN_H, 0);
        screens::render(&mut canvas, &fonts, &app.view());
        screenshot::write_png(Path::new(&out), &canvas.to_rgba(), SCREEN_W as u32, SCREEN_H as u32).unwrap_or_else(|e| fail(&e));
        return;
    }
    run(app, &fonts);
}

fn run(mut app: App, fonts: &Fonts) {
    gh0st::catch_signals();
    // before anything that starts a program: the link's descriptor must not be inherited
    let mut shell = gh0st::Shell::new(Instant::now());
    let framebuffer = fb::Framebuffer::open(SCREEN_W as usize, SCREEN_H as usize).unwrap_or_else(|e| fail(&e));
    let mut keypads = Keypad::discover();
    if keypads.is_empty() {
        eprintln!("zerotivi: no keyboard found in /dev/input (the screen still works)");
    }
    let mut router = KeyRouter::default();
    let mut canvas = Canvas::new(SCREEN_W, SCREEN_H, 0);
    while !app.want_quit && !gh0st::quit_requested() {
        let now = Instant::now();
        match shell.follow(now, &mut keypads, &mut router, Keypad::discover) {
            Some(gh0st::Change::Pause) => {}
            Some(gh0st::Change::Resume) => framebuffer.invalidate(),
            None => {}
        }
        for kp in &mut keypads {
            for ev in kp.poll() {
                shell.touch(now);
                for r in router.on_event(ev, now) {
                    match r {
                        Routed::Down(Key::PrintScreen) => {
                            if let Err(e) = screenshot::save(&canvas.to_rgba(), SCREEN_W as u32, SCREEN_H as u32) {
                                eprintln!("zerotivi: {e}");
                            }
                        }
                        // Only a new press acts on a key: long presses are never treated as a command.
                        Routed::Down(key) if !shell.behind => app.on_key(key),
                        _ => {}
                    }
                }
            }
        }
        if shell.frame(app.take_dirty(), now) {
            screens::render(&mut canvas, fonts, &app.view());
            if let Err(e) = framebuffer.present(&canvas) {
                eprintln!("zerotivi: framebuffer: {e}");
            }
        }
        shell.sleep(keypads.iter().map(Keypad::fd), now);
    }
    // leave a black screen rather than the last picture
    canvas.fill_rect(0, 0, SCREEN_W, SCREEN_H, 0);
    let _ = framebuffer.present(&canvas);
}

#[cfg(test)]
mod tests {
    /// The version is written in two files; they must agree.
    #[test]
    fn the_store_file_has_the_version_of_the_crate() {
        let store = include_str!("../../../app-builder.json");
        assert!(store.contains(&format!("\"version\": \"{}\"", env!("CARGO_PKG_VERSION"))));
    }
}
