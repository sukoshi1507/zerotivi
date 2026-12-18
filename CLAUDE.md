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
- Not written yet: `zerotivi-ui` (canvas, font, widgets, four languages, `--demo ... --png`), `zerotivi-app` (fb, input,
  `gh0st.rs`, settings, main loop, media), `packaging/build-deb.sh`, `packaging/icon.png`. When they come, copy the common
  layer from the most recent sibling (`../ZeroJanKenPon` or `../ZeroAIComposer`); do not copy `gh0st.rs` from `zerocart`.
- `docs/SPEC.md` is in French; it is the reverse-engineering notes and the design, not a promise.

## Commands

```sh
mise x rust@stable -- cargo test --release            # or plain: cargo test
cargo fmt --all && cargo clippy --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked
packaging/check-version.sh                            # Cargo.toml, app-builder.json and CHANGELOG.md agree
cargo build --release --target aarch64-unknown-linux-gnu -p zerotivi-ext -p zerotivi-proto --examples
```

## Rules

- **Never commit the device's network address**, a password or personal data. Ask the user for the address.
- Check a display change **on the device with the user looking**, and write down what they saw; a green test on the PC
  proves nothing about the panel. `ext_diag STEP` shows one step and holds it, `zerotivi-ext --probe` shows the bands.
- Only stop what you started on the device, by its process id or exact name, and check afterwards that the EXT 5 V is 0
  (`/sys/class/leds/ext_5v_out/brightness`) and that nothing of ours still runs.
- The service never claims a screen is plugged in: the panel has no MISO line.
- Do not copy code, assets, logos, fonts or channel lists from TeeVee (All Rights Reserved). Reuse of ScreenExpansionKit
  (MIT) keeps its credit in `THIRD_PARTY.md`.
- Network from the app: an external `curl` with a size and time limit (a static glibc binary resolves names badly on a
  device with another glibc, and an unbounded answer was a finding in `zerotier`), not a home-made HTTP client.
- Publishing (`czdev publish`, tags, releases) only on the user's explicit decision.

## State

- 2026-12-18: `zerotivi-ext` checked on a CardputerZero by the owner, looking at the external screen: test bands, grey, white,
  red, a static bar, a bar moving slowly and at full speed, and a picture sent in 30 strips of 8 rows all as expected; the
  full-screen path ran at 35.3 frames a second with the built-in screen idle.
- Not explained: on one run of `ext_demo` the owner saw white, the bands, then white (no moving bar). Two runs later the same
  tool showed the bar. Not reproduced. If it comes back, run it several times in a row before touching the code.
- Not tested: the "busy" answer when ScreenExpansionKit's mirror runs, anything under a real video, the `.deb`, the unit file.
- Git repository initialised on `main` (2026-12-18), nothing committed yet. No remote: the GitHub repository is the owner's call.
