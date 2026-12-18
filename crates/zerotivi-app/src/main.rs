// SPDX-License-Identifier: MIT
//! ZeroTivi: internet TV and radio for the CardputerZero.
//!
//!   zerotivi [--lang fr|en|ja|zh] [--demo home|starting|confirm|external|notice|loading|error|picker --png OUT.png]
//!   zerotivi --ffmpeg-probe
//!
//! `--demo SCENE --png` renders a screen to a file and exits (no display, no keyboard, no settings read, no network,
//! no disk cache). `--ffmpeg-probe` only checks that `ffmpeg` exists (prints `ffmpeg missing` and exits 1 if not).
//! `E` switches to the external screen of the display kit (see `ext.rs`). The Browse tab asks iptv-org
//! for a country's or a category's list on a worker thread (see `tv.rs`); `P` and `G` pick them. The Retro tab asks the
//! Internet Archive for the selected channel's schedule on a worker thread (see `retro.rs`) and shows what is on now.
//! Enter plays a TV, Radio or Browse row through the external `ffmpeg` binary (see `player.rs`); Esc stops playback.

mod app;
mod content;
mod ext;
mod fb;
mod gh0st;
mod input;
mod net;
mod player;
mod retro;
mod tv;
mod variant;

use app::{App, Intent};
use input::{Key, KeyRouter, Keypad, Routed};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use zerotivi_core::settings::{Output, Settings};
use zerotivi_ui::i18n::Str;
use zerotivi_ui::screens::Status;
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
    if args.iter().any(|a| a == "--ffmpeg-probe") {
        match player::ffmpeg_probe("ffmpeg") {
            Ok(path) => println!("ffmpeg: {}", path.display()),
            Err(_) => {
                println!("ffmpeg missing");
                std::process::exit(1);
            }
        }
        return;
    }
    let demo = args.iter().any(|a| a == "--demo");
    let scene = arg_value(&args, "--demo");
    let status = match scene.as_deref() {
        None | Some("home" | "loading" | "error" | "picker" | "radio" | "lang") => Status::None,
        Some("starting") => Status::Starting,
        Some("confirm") => Status::Confirm,
        Some("external") => Status::ExternalOn,
        Some("notice") => Status::Notice(Str::NoticeBusy),
        Some(_) => fail("--demo home|starting|confirm|external|notice|loading|error|picker"),
    };
    let png = arg_value(&args, "--png");
    // The demo only draws a screen: it never reads the network or the cache, so it needs an output file.
    if demo && png.is_none() {
        fail("--demo needs --png OUT.png (the demo never uses the network)");
    }
    // A capture is deterministic: fixed language unless --lang says otherwise, and the default settings.
    let capture = png.is_some() || demo;
    let settings = if capture { Settings::default() } else { load_settings() };
    // --lang wins, then the language chosen with `L` (saved), then the system's.
    let lang = match arg_value(&args, "--lang") {
        Some(l) => Lang::from_code(&l),
        None if capture => Lang::default(),
        None => match &settings.lang {
            Some(saved) => Lang::from_code(saved),
            None => Lang::from_code(&std::env::var("LANG").unwrap_or_default()),
        },
    };
    // The demo never touches the network, the cache or the user's files: only the built-in lists.
    let dir = if capture { None } else { config_dir() };
    let locale = if capture { None } else { tv::locale_from_env() };
    let content = content::Content::load(dir.as_deref());
    let country = tv::country_code(settings.country.as_deref(), locale.as_deref(), lang);
    let mut app = App::new(lang, settings.arrows, content, &country);
    app.set_status(status);
    match scene.as_deref() {
        Some("loading") => {
            app.tab = app::Tab::Browse;
            app.set_loading(true);
        }
        Some("error") => {
            app.tab = app::Tab::Browse;
            app.set_notice(Some(Str::NoticeNoNetwork));
        }
        Some("lang") => app.on_key(Key::Char('l')),
        Some("radio") => {
            for key in [Key::Tab, Key::Tab, Key::Enter] {
                app.on_key(key);
            }
            app.set_play_state(player::State::Playing);
            app.tick_viz(3_000);
        }
        Some("picker") => {
            for key in [Key::Tab, Key::Tab, Key::Tab, Key::Char('p'), Key::Down] {
                app.on_key(key);
            }
        }
        _ => {}
    }
    let fonts = Fonts::load(app.lang).unwrap_or_else(|e| fail(&e));
    if let Some(out) = png {
        // These screens have no animation: the same arguments give the same pixels at any time.
        let mut canvas = Canvas::new(SCREEN_W, SCREEN_H, 0);
        screens::render(&mut canvas, &fonts, &app.view());
        screenshot::write_png(Path::new(&out), &canvas.to_rgba(), SCREEN_W as u32, SCREEN_H as u32).unwrap_or_else(|e| fail(&e));
        return;
    }
    run(app, fonts, settings);
}

/// Where the app's messages go: the Gh0st OS shell keeps them and nothing readable from outside, so they are also written to a
/// file in the app's own folder (truncated at each start).
fn log_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(PathBuf::from);
    let base = base.or_else(|| std::env::var_os("HOME").filter(|d| !d.is_empty()).map(|h| Path::new(&h).join(".local/share")));
    base.map(|b| b.join("zerotivi/zerotivi.log"))
}

/// Seconds since the app started, for the log lines that say when something happened (`+12.345s`).
fn t() -> String {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    format!("+{:.3}s", START.get_or_init(Instant::now).elapsed().as_secs_f64())
}

/// Sends stderr to the log file. Quiet when it cannot (the messages then stay where they were).
fn log_to_file() {
    use std::os::fd::AsRawFd;
    let Some(path) = log_path() else { return };
    let opened = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::File::create(&path));
    if let Ok(file) = opened {
        // SAFETY: both descriptors are valid; dup2 closes nothing we use (stderr is replaced on purpose).
        unsafe { libc::dup2(file.as_raw_fd(), 2) };
    }
}

fn save_favourites(favs: &[zerotivi_core::m3u::Entry]) {
    let Some(dir) = config_dir() else { return };
    let text = zerotivi_core::m3u::to_string(favs);
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("favourites.m3u"), text)) {
        eprintln!("zerotivi: cannot save the favourites: {e}");
    }
}

fn save_settings(s: &Settings) {
    let Some(dir) = config_dir() else { return };
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join("settings.ini"), s.to_text())) {
        eprintln!("zerotivi: cannot save the settings: {e}");
    }
}

/// Keeps `output` and `ext_confirmed` in step with the switch, writing the file only when one changed. Not called when
/// the app leaves: quitting with the external screen on must keep it chosen for the next start.
fn sync_settings(settings: &mut Settings, ext: &ext::Ext) {
    let output = match ext.phase() {
        ext::Phase::On => Output::External,
        // Starting is transient before the confirmed state is reached: keep the chosen output until then.
        ext::Phase::Starting => settings.output,
        ext::Phase::Off | ext::Phase::Confirming => Output::Internal,
    };
    if settings.output != output || settings.ext_confirmed != ext.confirmed() {
        settings.output = output;
        settings.ext_confirmed = ext.confirmed();
        save_settings(settings);
    }
}

/// Measures the visualiser on the device: the time spent drawing a frame and the frames per second, written to the log
/// every 5 s while it is on screen (the figures the optimisation will start from).
#[derive(Default)]
struct VizStats {
    since: Option<Instant>,
    frames: u32,
    draw: Duration,
    worst: Duration,
}

impl VizStats {
    fn add(&mut self, draw: Duration, now: Instant) {
        let since = *self.since.get_or_insert(now);
        self.frames += 1;
        self.draw += draw;
        self.worst = self.worst.max(draw);
        let span = now.duration_since(since);
        if span >= Duration::from_secs(5) {
            eprintln!(
                "zerotivi {}: visualiser: {:.1} frames/s, draw {:.1} ms on average, {:.1} ms at worst",
                t(),
                f64::from(self.frames) / span.as_secs_f64(),
                self.draw.as_secs_f64() * 1000.0 / f64::from(self.frames),
                self.worst.as_secs_f64() * 1000.0
            );
            *self = Self::default();
        }
    }
}

fn run(mut app: App, mut fonts: Fonts, mut settings: Settings) {
    log_to_file();
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| "-".into());
    eprintln!(
        "zerotivi {} uid={} XDG_RUNTIME_DIR={} HOME={} output={:?} ext_confirmed={}",
        env!("CARGO_PKG_VERSION"),
        // SAFETY: getuid has no preconditions and cannot fail.
        unsafe { libc::getuid() },
        var("XDG_RUNTIME_DIR"),
        var("HOME"),
        settings.output,
        settings.ext_confirmed
    );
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
    let service = std::env::var("ZEROTIVI_EXT_MODE").is_ok_and(|m| m == "service");
    let connect: Box<dyn ext::Connect> = if service {
        match ext::SocketConnect::from_env() {
            Ok(c) => Box::new(c),
            Err(e) => {
                eprintln!("zerotivi: external screen disabled: {e:?}");
                Box::new(ext::Unavailable)
            }
        }
    } else {
        Box::new(ext::DirectConnect)
    };
    eprintln!("zerotivi: external screen driven {}", if service { "through the zerotivi-ext service" } else { "directly" });
    let mut external = ext::Ext::new(connect, settings.ext_confirmed, Instant::now());
    if settings.output == Output::External {
        external.start(Instant::now());
        sync_settings(&mut settings, &external);
    }
    // The TV list and the Retro schedule: each on one worker thread, cancelled on quit, woken through a pipe so the
    // loop never waits on the network.
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_retro = Arc::new(AtomicBool::new(false));
    let cache = net::Cache::from_env();
    let mut tv = tv::Tv::new(Box::new(net::Curl::new(Arc::clone(&cancel))), cache.clone(), cancel);
    let mut retro = retro::Retro::new(Box::new(net::Curl::new(Arc::clone(&cancel_retro))), cache, cancel_retro);
    let mut player = player::Player::new(Box::new(player::RealSpawn::new("ffmpeg")));
    let mut variant = variant::Variant::new(Arc::new(AtomicBool::new(false)));
    // A stream waiting for its master playlist to be read: (video size, address of the playlist).
    let mut waiting: Option<(Option<player::Size>, String)> = None;
    let mut last_play_state = player::State::Stopped;
    // A Retro programme started part-way: if it ends before any picture, the file is shorter than the Archive said; try from 0.
    let mut retry_from_start: Option<player::Request> = None;
    let shell_start = Instant::now();
    let mut viz_stats = VizStats::default();
    while !app.want_quit && !gh0st::quit_requested() {
        let now = Instant::now();
        app.tick();
        app.tick_viz(u64::try_from(shell_start.elapsed().as_millis()).unwrap_or(u64::MAX));
        match shell.follow(now, &mut keypads, &mut router, Keypad::discover) {
            Some(gh0st::Change::Pause) => {}
            Some(gh0st::Change::Resume) => {
                framebuffer.invalidate();
                external.invalidate();
            }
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
        while let Some(intent) = app.take_intent() {
            match intent {
                Intent::ToggleExt => {
                    eprintln!("zerotivi {}: E pressed, external screen was {:?}", t(), external.phase());
                    external.toggle(Instant::now());
                }
                Intent::Answer(yes) => external.answer(yes, Instant::now()),
                Intent::Load(list) => {
                    eprintln!("zerotivi {}: Browse list: {list:?}", t());
                    // A country picked by the user is kept for the next start.
                    if let zerotivi_core::iptv::List::Country(code) = &list {
                        if settings.country.as_deref() != Some(code) {
                            settings.country = Some(code.clone());
                            save_settings(&settings);
                        }
                    }
                    tv.load(&list);
                }
                Intent::SaveFavourites(favs) => {
                    eprintln!("zerotivi {}: favourites: {}", t(), favs.len());
                    save_favourites(&favs);
                }
                Intent::SetLang(lang) => {
                    eprintln!("zerotivi {}: language {}", t(), lang.code());
                    settings.lang = Some(lang.code().to_string());
                    save_settings(&settings);
                    if !fonts.serves(lang) {
                        match Fonts::load(lang) {
                            Ok(f) => fonts = f,
                            Err(e) => eprintln!("zerotivi {}: cannot load the font of {}: {e}", t(), lang.code()),
                        }
                    }
                }
                Intent::LoadRadio(query) => {
                    eprintln!("zerotivi {}: Browse radio stations: {query:?}", t());
                    tv.load_radio(&query);
                }
                Intent::LoadRetro { index, channel } => {
                    eprintln!("zerotivi {}: Retro channel #{index}: {}", t(), channel.name);
                    retro.load(index, &channel);
                }
                Intent::Play { name, url, audio_only } => {
                    let video = if audio_only {
                        None
                    } else {
                        Some(player::Size { width: screens::VIDEO_W as u32, height: screens::VIDEO_H as u32 })
                    };
                    retry_from_start = None;
                    eprintln!("zerotivi {}: play {name} ({})", t(), if audio_only { "audio" } else { "video" });
                    let audio_device = std::env::var("ZEROTIVI_AUDIO")
                        .ok()
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| player::DEFAULT_AUDIO_DEVICE.into());
                    if video.is_some() && variant::is_hls(&url) {
                        variant.start(&url);
                        waiting = Some((video, url));
                    } else {
                        player.play(&player::Request { url, video, volume: settings.volume, start_secs: 0, audio_device });
                    }
                }
                Intent::PlayRetro { index, id, name, offset } => {
                    eprintln!("zerotivi {}: Retro play {name} (id {id}) from {offset}s", t());
                    retro.resolve(index, &id, offset);
                }
                Intent::StopPlayback => {
                    eprintln!("zerotivi {}: stop playback", t());
                    variant.cancel();
                    waiting = None;
                    player.stop();
                }
            }
            sync_settings(&mut settings, &external);
        }
        if let Some(frame) = player.poll() {
            app.set_frame(frame);
        }
        let play_state = player.state();
        if play_state != last_play_state {
            last_play_state = play_state;
            match play_state {
                player::State::Failed(player::Failure::FfmpegMissing) => eprintln!("zerotivi {}: playback: ffmpeg missing", t()),
                other => eprintln!("zerotivi {}: playback: {other:?}", t()),
            }
        }
        if let Some(chosen) = variant.poll() {
            if let Some((video, url)) = waiting.take() {
                if app.is_playing() {
                    if chosen != url {
                        eprintln!("zerotivi {}: HLS variant chosen: {chosen}", t());
                    }
                    let audio_device = std::env::var("ZEROTIVI_AUDIO")
                        .ok()
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| player::DEFAULT_AUDIO_DEVICE.into());
                    player.play(&player::Request { url: chosen, video, volume: settings.volume, start_secs: 0, audio_device });
                }
            }
        }
        if app.has_frame() {
            retry_from_start = None;
        }
        if matches!(play_state, player::State::Failed(player::Failure::PipeClosed | player::Failure::StreamEnded)) && app.is_playing() {
            if let Some(req) = retry_from_start.take() {
                eprintln!("zerotivi {}: ended before any picture, starting again from 0", t());
                player.play(&req);
            }
        }
        if app.is_playing() && waiting.is_none() {
            app.set_play_state(play_state);
        }
        if external.tick(now) {
            eprintln!("zerotivi {}: external screen: {:?}", t(), external.status());
            sync_settings(&mut settings, &external);
        }
        while let Some(result) = tv.poll() {
            match &result {
                Ok(loaded) => {
                    eprintln!(
                        "zerotivi {}: TV list: {} channels{}",
                        t(),
                        loaded.entries.len(),
                        if loaded.stale { " (stale cache)" } else { "" }
                    );
                }
                Err(reason) => eprintln!("zerotivi {}: TV list unavailable: {reason:?}", t()),
            }
            app.apply_load(result);
        }
        while let Some(answer) = retro.poll() {
            match &answer.result {
                Ok(schedule) => {
                    eprintln!("zerotivi {}: Retro channel #{}: {} programmes", t(), answer.index, schedule.len());
                }
                Err(reason) => eprintln!("zerotivi {}: Retro channel #{} unavailable: {reason:?}", t(), answer.index),
            }
            app.apply_retro(answer);
        }
        if let Some(answer) = retro.take_resolved() {
            match answer.result {
                // The user may have pressed Esc while the address was being looked up: only play if the screen still waits.
                Ok(r) if app.is_playing() => {
                    eprintln!("zerotivi {}: Retro address found, starting at {}s", t(), r.offset);
                    let video = Some(player::Size { width: screens::VIDEO_W as u32, height: screens::VIDEO_H as u32 });
                    let audio_device = std::env::var("ZEROTIVI_AUDIO")
                        .ok()
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| player::DEFAULT_AUDIO_DEVICE.into());
                    let req = player::Request { url: r.url, video, volume: settings.volume, start_secs: r.offset, audio_device };
                    retry_from_start = (r.offset > 0).then(|| player::Request { start_secs: 0, ..req.clone() });
                    player.play(&req);
                }
                Ok(_) => {}
                Err(reason) => {
                    eprintln!("zerotivi {}: Retro address unavailable: {reason:?}", t());
                    app.retro_play_failed(answer.index, reason);
                }
            }
        }
        let status = external.status();
        if status == Status::Starting && !matches!(app.status(), Status::Starting) {
            eprintln!("zerotivi {}: showing the starting line", t());
        }
        app.set_status(status);
        if shell.frame(app.take_dirty(), now) {
            let drawn = Instant::now();
            screens::render(&mut canvas, &fonts, &app.view());
            if app.viz_active() {
                viz_stats.add(drawn.elapsed(), now);
            }
            if let Err(e) = framebuffer.present(&canvas) {
                eprintln!("zerotivi: framebuffer: {e}");
            }
            external.present(&canvas.to_rgb565(), Instant::now());
            sync_settings(&mut settings, &external);
        }
        let ext_busy = external.busy();
        let tv_busy = tv.loading();
        let retro_busy = retro.loading();
        let var_busy = variant.pending();
        let play_busy = player.is_active() || var_busy;
        let ticking = app.clock_ticking();
        if ext_busy || tv_busy || retro_busy || play_busy || ticking {
            // A request is in a worker: include its wake pipe so the answer is handled at once.
            // Without a pipe (creation failed) poll briefly; while the Retro guide counts down, wake each 200 ms.
            let mut fds: Vec<RawFd> = keypads.iter().map(Keypad::fd).collect();
            fds.extend(shell.link.fd());
            let ext_wake = external.wake_fd();
            let tv_wake = tv.wake_fd();
            let retro_wake = retro.wake_fd();
            let play_wake = player.wake_fd();
            fds.extend(ext_wake);
            fds.extend(tv_wake);
            fds.extend(retro_wake);
            fds.extend(play_wake);
            let missing_wake = (ext_busy && ext_wake.is_none())
                || (tv_busy && tv_wake.is_none())
                || (retro_busy && retro_wake.is_none())
                || (play_busy && play_wake.is_none())
                || var_busy;
            let poll = if missing_wake {
                Duration::from_millis(20)
            } else if app.viz_active() {
                Duration::from_millis(app::VIZ_FRAME_MS)
            } else {
                Duration::from_millis(200)
            };
            let poll = external.deadline(now).map_or(poll, |d| d.min(poll));
            gh0st::wait(&fds, poll);
        } else {
            match external.deadline(now) {
                // a question or a message is waiting for its time: wake for it (the shell link is checked at least that often)
                Some(d) => gh0st::wait(&keypads.iter().map(Keypad::fd).collect::<Vec<_>>(), d.min(Duration::from_millis(200))),
                None => shell.sleep(keypads.iter().map(Keypad::fd), now),
            }
        }
    }
    player.shutdown();
    tv.shutdown();
    retro.shutdown();
    external.shutdown();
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
