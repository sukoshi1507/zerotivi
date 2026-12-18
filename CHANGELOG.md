# Changelog

## 0.1.0

First release, on GitHub only (not published on the M5 store yet; the store entry and the icon are placeholders).
Package: `ZeroTivi_0.1.0_rev17_arm64.deb`, checked on a CardputerZero (each feature below says what the owner saw).

- `zerotivi-ext`: service that owns the external 320x240 SPI screen of the flip-up display kit and shows the frames
  ZeroTivi sends on a unix socket. Checked on a CardputerZero: test bands, full-screen colours, a static bar, a moving bar
  at 35 full frames a second (idle built-in screen) and a picture sent in strips of 8 rows.
- Browse tab: `R` switches between iptv-org TV channels and Radio Browser stations (most voted working stations of a country
  or of a genre, 100 at most, `P` and `G` pick them, the answer is cached for a day and the four service hosts are tried in turn).
  Enter plays a station as audio. Tested with fakes and against the real answer's format; checked on the device by the owner (rev11).
- Favourites: `B` adds or removes the selected entry (TV, Radio, Browse, Favs); they are kept in `~/.config/zerotivi/favourites.m3u`
  (a radio station is marked `tvg-id="audio"` so it stays audio only) and Enter on the Favs tab plays them. Checked on the device by the owner (rev12).
- `zerotivi-ui`: `demo` module, a demoscene-style visualiser (plasma, copper bars, stars, tunnel, scope) for the radio; shown while a radio plays (`V` changes the
  effect, automatic change every 20 s). Not yet tried on the device.
- TV: the Browse list keeps the smallest picture of each channel (the screen is 170 lines tall); the video is now centred on the screen
  (it was stuck to the top left). `data/channels-elsewhere.m3u` keeps the 8 built-in channels that do not play from France.
  Checked on the device by the owner (rev14).
- Language picker: `L` opens the list of the four languages (each in its own name); the choice is saved in `settings.ini` and used at
  the next start. Checked on the device by the owner (rev15).
- Sound goes through PipeWire's PulseAudio socket when the app can reach it, so the Gh0st OS volume (Fn+S) lowers the streams;
  otherwise straight to the sound card as before. The visualiser runs at 15 frames a second on the CardputerZero (draw under 3 ms).
  Checked on the device by the owner (rev17).
- `zerotivi-proto`: wire protocol and client of that service, with two bring-up tools (`ext_diag`, `ext_demo`).
- `zerotivi-ui` and `zerotivi-app`: the common layer of the family (canvas, font, widgets, `gh0st.rs`, framebuffer, keys) and a
  home screen with the tabs TV / Retro / Radio / Browse / Favs and a sample list, in French, English, Japanese and Chinese.
  `zerotivi --demo home --png out.png` renders it without a device. Runs on a CardputerZero (checked from the launcher).
- `E` switches to the external screen: the app starts the `zerotivi-ext` service through a systemd user unit it writes itself,
  shows test bands on the external screen and asks whether they are seen (answer or 10 s timeout: back to the built-in screen),
  then sends every picture there, centred on the 320x240 panel. The built-in screen never goes off. Checked on a CardputerZero.
- Checked on a CardputerZero with the Isolation of the app turned off: `E`, the test bands, the question, then the app's screen on the
  external screen. With the Isolation on and the service started through systemd it said "external screen unavailable" (the sandbox
  refuses `systemctl --user`); with the app driving the panel itself (rev3) it works with the Isolation on, checked on the device.
- The app drives the external panel itself by default (the Gh0st OS sandbox refuses `systemctl --user`, so the service cannot be started
  from the app with the Isolation on); `ZEROTIVI_EXT_MODE=service` keeps the service path. A taken EXT port is reported as "in use".
- The external panel is started and fed from a worker thread: the UI no longer freezes for the 1 to 6 s of a start, a "starting" line is
  shown, only the latest picture waits, and quitting interrupts a start in progress (not yet checked on a device).
- `net.rs` (not wired into the screens yet): bounded `curl` with a cache for the iptv-org lists and the Internet Archive.
- The owner's own lists: `data/channels.m3u` (TV, 64 channels with their origin as group) and `data/radio.m3u` (30 stations) are built into the
  program and shown on the TV and Radio tabs, the group at the right of each row; a file of the same name in `~/.config/zerotivi/` replaces
  them. `data/retro.txt` (`Name | group | Archive query`, 49 channels in 6 groups) fills the Retro tab the same way.
- The Browse tab is the iptv-org list, fetched when the tab is first shown: `P` picks a country (saved in `settings.ini`), `G` a category
  (not saved). Not tried with the real `curl` and servers yet.
- The 5 V of the external screen is not switched back on within 5 s of being cut (a shorter pause left the panel white, measured on a
  CardputerZero); `zerotivi-ext --cycle COUNT OFF_MS` repeats the test bands to measure it.
- The app writes its messages (and the errors of `systemctl` and of the socket) to `~/.local/share/zerotivi/zerotivi.log`.
- `packaging/build-deb.sh`: `ZeroTivi_0.1.0_rev1_arm64.deb` with both binaries, the launcher entry and a provisional icon.
- `zerotivi-core`: M3U lists, the Retro TV schedule (same programme on every device at the same minute), Internet Archive
  and iptv-org helpers, settings.
- TV tab wired to iptv-org (2026-12-18): `tv.rs` picks the country (settings, else locale, else language), loads
  `countries/<cc>.m3u` with bounded `curl` + cache on one worker thread (cancel flag, wake pipe, latest request wins),
  `iptv::Options::for_screen()` (max height 480, hide geo-blocked, keep not-24/7), windowed list for thousands of
  entries, "Chargement…" / network / curl / no-channels / stale-cache notices, Enter shows name and quality.
  `--demo loading|error` added; `screenshot/{loading,error}_{fr,ja}.png` rendered. Verified by tests with a fake
  `Fetch` only: real `curl`, real iptv-org servers, 5000-row phone feel and the device are NOT checked.
- Retro: Enter on a channel opens its programme list (what is on now, then what follows in the next 24 h, as `+23m`); Enter on a row
  plays it (the one on now from the clock's offset, the others from their start; the Archive address is looked up on the Retro worker).
  If a programme ends before any picture, it is started again from 0 (the Archive's length can be wrong). `I` opens the now/next panel.
  Audio goes to `plughw:CARD=ES8389Audio,DEV=0` (`ZEROTIVI_AUDIO` changes it): ALSA's `default` does not open.
- HLS streams: the master playlist is read first and the variant at most 360 lines tall is played (`hls.rs`, `variant.rs`): the 1080p
  variant decoded at 0.36x real time on the CM0, the 360p one at 1.07x (measured on the device).
