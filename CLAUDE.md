# ZeroTivi

Internet TV and radio for the CardputerZero, on the built-in screen or on the external SPI screen of the flip-up display
kit (EXT header). Plan and decisions: `docs/SPEC.md`. Hardware facts about the external panel, with the dead ends:
`../ScreenExpansionKit/NOTES.md`; read it before touching `zerotivi-ext/src/panel.rs`.

## Layout

- `crates/zerotivi-core`: everything testable without a device: M3U (`m3u`), the Retro schedule (`retro`), the Internet
  Archive (`archive`), iptv-org (`iptv`), settings (`settings`). No I/O, no network.
- `crates/zerotivi-proto`: wire protocol of the `zerotivi-ext` socket, the client (`client`), and the examples `ext_diag`
  (one step at a time, held on screen) and `ext_demo`.
- `crates/zerotivi-ext`: the `zerotivi-ext` service: panel driver (`panel`), 5 V rail (`power`), the real hardware
  (`hardware`), what each message does (`session`, tested with a fake panel), socket loop (`main`).
- `crates/zerotivi-ui`: canvas, font, style, widgets, `i18n` (fr, en, ja, zh), `screenshot` (PNG for `--png`) and the screens
  (`screens`). Common layer copied from `../ZeroJanKenPon`.
- `crates/zerotivi-app`: the `zerotivi` binary: `fb`, `input`, `gh0st.rs` (copied, unchanged), `app` (state and keys), `main`.
  `ext` is the `E` switch: a state machine (tested with a fake link) and two ways to reach the panel, the same session code behind both:
  **direct** (default: the app opens the SPI, GPIO and the 5 V rail itself, as the sandbox leaves them to the user's groups) or the
  **service** (`ZEROTIVI_EXT_MODE=service`: socket client of `zerotivi-ext` plus the systemd user unit, only outside the sandbox).
  Today: the TV and Radio tabs show the owner's lists (`data/channels.m3u`, `data/radio.m3u`, built in through `content.rs`, overridden by
  `~/.config/zerotivi/<same name>`), the Retro tab shows `data/retro.txt` (built in, same override rule); the Browse tab asks iptv-org on one
  worker thread in `tv.rs` when first shown (`~/.cache/zerotivi`, start country from `Settings.country` else the locale else the
  language), `P` picks a country (`zerotivi_core::catalog`, saved) and `G` a category; Favs keeps the six invented samples; Enter shows
  the picked channel's name and quality. Playback is the external `ffmpeg` (`player.rs`: video as RGB565 on a pipe, audio to `plughw:CARD=ES8389Audio,DEV=0`; HLS master playlists are read first and the variant at most 360 lines tall is played, `hls.rs` + `variant.rs`); Retro: Enter lists a channel's programmes, Enter plays one (`retro.rs` worker looks the Archive address up; restarts from 0 if a seek ends before any picture).
- `packaging/build-deb.sh` builds `dist/ZeroTivi_<version>_rev1_arm64.deb` (both binaries, the `.desktop`, the icon). `packaging/icon.png`
  is a placeholder drawn by `cargo run -p zerotivi-ui --example icon`; replace it with a real family logo (`../zerostack-logos`).
- The app writes its messages to `~/.local/share/zerotivi/zerotivi.log` (truncated at each start; the Gh0st shell keeps stderr and no
  journal is readable from `ssh`). Read it with `ssh`, after the owner has tried.
- `crates/zerotivi-app/src/net.rs`: bounded `curl`, disk cache, loaders for iptv-org and the Archive; tested with a fake runner only (the real
  `curl` and the servers are **not tried**). `load_iptv_cached` (used by the TV tab) also reports a stale cached copy
  and works without a cache.
- Browse tab, `R`: Radio Browser stations (`zerotivi_core::radio`, `net::load_radio_cached` with host failover, same worker as iptv-org in `tv.rs`; `P` country, `G` genre from `catalog::RADIO_TAGS`). Written 2026-12-18, rev11 checked by the owner on the device ("tout se passe bien"; which stations and genres were tried was not said).
- Favourites, `B` (not `F`: it is the default Up arrow): `favourites.m3u` in the config folder, `Intent::SaveFavourites`. Written 2026-12-18, rev12 checked by the owner on the device ("ça fonctionne").
- `zerotivi-ui/src/demo.rs`: the demoscene visualiser (plasma, copper bars, stars, tunnel, scope) driven by a made-up pulse; shown by the playback screen for audio only (radio, `V` changes the effect, it changes by itself every 20 s, redrawn about 15 times a second), owner: "c'est ok" on the device (rev13); **speed on the CM0: rev16 gave 9.5 to 10 frames/s with a draw of 0.4 to 1.9 ms (the time went to the sleep after each frame); rev17 sleeps only until the next frame is due and gives 15.3 frames/s, draw 0.6 to 2.3 ms, draw+show 1.5 to 4.2 ms: no optimisation needed; `zerotivi.log` has a `visualiser:` line every 5 s** (PNGs: `cargo run -p zerotivi-ui --example demo_png -- DIR`). An OpenCode `build` agent on Mimo via Tor was tried first and produced nothing in 14 minutes; written here instead.
- rev14 checked by the owner on the device ("c'est bon"): video centred, lowest picture per channel on Browse.
- Language picker, `L` on any list screen: names written in their own language, saved as `lang=` in `settings.ini` (`--lang` wins, then the saved one, then `$LANG`); the font is reloaded when the face changes (zh). Written 2026-12-18, rev15 checked by the owner on the device ("testé avec succès"). In the footer `↑↓` lost its label and French `fav` is short to make six hints fit 320 px.
- Audio output (rev17): the app plays through PipeWire's PulseAudio socket (`ffmpeg -f pulse`) when `$XDG_RUNTIME_DIR/pulse/native` accepts a connection, so the Gh0st OS volume (Fn+S, the sink volume) now applies; else the ES8389 card directly (`plughw`, no system volume); `ZEROTIVI_AUDIO` forces one. The app's own `volume` setting (70 %) still multiplies. The log says `audio output: ...` at each play. Reason: the owner found that Fn+S did not lower the streams. Checked by the owner on the device (rev17, "c'est bon"): Fn+S now lowers the streams; the log says `audio output: pulse`, so the sandbox lets the app reach the socket.
- Not written yet: a cleaned channel list beyond the first pass (checked 2026-12-18 from France: 56 of 64 flux in `data/channels.m3u` answered; the 8 that did not are in `data/channels-elsewhere.m3u`, not built in, for people in other countries; a flux that answers can still be slow, which was not measured). Do not copy `gh0st.rs` from `zerocart` (its copy diverges).
- `docs/SPEC.md` is in French; it is the reverse-engineering notes and the design, not a promise.

## Commands

```sh
mise x rust@stable -- cargo test --release            # or plain: cargo test
cargo fmt --all && cargo clippy --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked
packaging/check-version.sh                            # Cargo.toml, app-builder.json and CHANGELOG.md agree
packaging/build-deb.sh                                # dist/ZeroTivi_0.1.0_rev1_arm64.deb
cargo build --release --target aarch64-unknown-linux-gnu -p zerotivi-app -p zerotivi-ext -p zerotivi-proto --examples
cargo run -p zerotivi-app -- --demo home --png out.png --lang fr    # one screen, no device: home, confirm, external, notice, radio, lang; fr en ja zh
```

## Rules

- **Never commit the device's network address**, a password or personal data. Ask the user for the address.
- **An app must be started by the launcher** (the `.desktop` in `/usr/share/APPLaunch/applications`, so install the `.deb`): started
  from `ssh` it shares the screen and the keyboard with the Gh0st OS shell and draws over its home screen (seen 2026-12-18).
  The services (`zerotivi-ext`) can be started by hand from `ssh`.
- Check a display change **on the device with the user looking**, and write down what they saw; a green test on the PC
  proves nothing about the panel. `ext_diag STEP` shows one step and holds it, `zerotivi-ext --probe` shows the bands.
- Only stop what you started on the device, by its process id or exact name, and check afterwards that the EXT 5 V is 0
  (`/sys/class/leds/ext_5v_out/brightness`) and that nothing of ours still runs.
- The service never claims a screen is plugged in: the panel has no MISO line.
- Do not copy code, assets, logos, fonts or channel lists from TeeVee (All Rights Reserved). Reuse of ScreenExpansionKit
  (MIT) keeps its credit in `THIRD_PARTY.md`.
- Network from the app: an external `curl` with a size and time limit (a static glibc binary resolves names badly on a
  device with another glibc, and an unbounded answer was a finding in `zerotier`), not a home-made HTTP client.
- Publishing (`czdev publish`, tags, releases) only on the user's explicit decision. Done so far: GitHub release `v0.1.0` (2026-12-18, rev17 `.deb`, private repo) at the owner's request; **not published on the M5 store**, the owner wants to add improvements first (the store entry in `app-builder.json` and `packaging/icon.png` are placeholders).

## State

- 2026-12-18, rev10 checked by the owner on the device: radio (France Inter, France Info), TV (France 3 smooth enough with the 360p variant, France 2 starts after ~20 s), Retro lists and plays programmes (Sitcom Gold works, slow to start). Not tried: the real `curl` DNS failures seen once in the sandbox (a network blip?), an orphan `ffmpeg` if the app is killed hard.

- 2026-12-18: `zerotivi-ext` checked on a CardputerZero by the owner, looking at the external screen: test bands, grey, white,
  red, a static bar, a bar moving slowly and at full speed, and a picture sent in 30 strips of 8 rows all as expected; the
  full-screen path ran at 35.3 frames a second with the built-in screen idle.
- Not explained: on one run of `ext_demo` the owner saw white, the bands, then white (no moving bar). Two runs later the same
  tool showed the bar. Not reproduced. If it comes back, run it several times in a row before touching the code.
- 2026-12-18, from the `.deb`, launched from the Gh0st OS home screen, owner looking at both screens: with the **Isolation of the app
  turned off**, `E` starts `zerotivi-ext` through the user unit the app wrote, the bands appear on the external screen, the question
  appears on the built-in one, and after "yes" the app's screen is on the external screen. With the Isolation **on**, `E` ended with
  "external screen unavailable": the cause was not read (the app's messages go to the Gh0st shell, no journal is readable from `ssh`).
  Cause read in the app's log (rev2): inside the sandbox `systemctl --user start` fails with "Failed to connect to user scope bus"
  (the Gh0st contract: systemd is refused, user units are read-only). Hence the direct mode. **Checked on the device (rev3, app running under
  `bwrap`, `NoNewPrivs: 1`, so with the Isolation on): `E` works, the sandbox lets the app open `/dev/spidev0.1`, `/dev/gpiochip0` and write the
  5 V file; the log is clean, `output=external` is saved.** The owner: "ça fonctionne".
- One try after "yes" showed a white external screen and the app was back on the built-in screen (`output=internal`, `ext_confirmed=1`
  saved); the next try worked. Not explained; the same white as the unexplained `ext_demo` run. If it returns: read the notice
  shown for 4 s on the built-in screen and the log.
- 2026-12-18, measured with `zerotivi-ext --cycle COUNT OFF_MS` (owner looking): the white external screen comes from switching the 5 V
  back on too soon after cutting it. A pause of 1 s left the panel white (3 cycles out of 3), 3 s and 5 s were fine (3 of 3 each), 10 s
  and 15 s fine. The app now waits for the rest of 5 s (`hardware::MIN_OFF`, `ZEROTIVI_MIN_OFF_MS` to change it) and keeps the time of the
  last cut in `~/.local/share/zerotivi/ext_off_ms`, so a quit and a quick restart are covered. Re-checked in the app (rev4, owner looking, 5 quick and slow `E` in a row): no white screen; the log shows waits of 2 to 5 s before the 5 V
  came back. The UI froze during that wait and the 1 to 6 s panel start; fixed by a worker thread (written by an OpenCode `build` agent, reviewed and
  tested here, checked on a device (rev5, owner): the arrows answer during a panel start and Esc quits at once, even during a start;
  the "starting" line was seen once only (the code path looks right; a start without cool-down lasts 1.4 s, so it may have been missed; the log has no
  times yet, so this stays open).
- Owner, 2026-12-18: quitting the app with the external screen on turns it off; starting it again turns it on again (`output=external`
  is kept when the app leaves). How the app was quit is not known (not tested: SIGTERM in under 3 s).
- 2026-12-18 (earlier): the first try started the app from `ssh`: it showed part of the Gh0st launcher and the keys did not reach it. That says
  nothing about the app; the `.deb` is the way to test it. Not tested on a device: the app (framebuffer, keyboard, SIGTERM timing),
  and the points taken for granted: `systemctl --user` and the socket in `$XDG_RUNTIME_DIR` from inside the sandbox. Also not tested: the "busy" answer when ScreenExpansionKit's mirror runs, anything under a real video, the `.deb`, the unit file.
- Git repository on `main`, remote `origin` = private GitHub repo `sukoshi1507/zerotivi` (created 2026-12-18 at the owner's request). Push only when asked.
- 2026-12-18: `zerotivi-ui` and `zerotivi-app` were scaffolded by an OpenCode `build` agent from the ZeroJanKenPon layer and then
  re-checked here (fmt, clippy `-D warnings`, doc, 94 tests, the four PNG renders looked at). The agent ran a rustup install of 1.89
  on its own (a network side effect); the MSRV check itself was not re-run here.
