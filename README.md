# ZeroTivi

Internet TV and radio for the **M5Stack CardputerZero**, with a switch between the built-in screen and the external
320x240 screen of the flip-up display kit (the one plugged on the **EXT** header).

**Status: work in progress.** The external screen service and the core logic exist and are tested, and the app draws its
home screen (tabs and a sample list, in four languages); there is no playback yet and no package. The plan is in [docs/SPEC.md](docs/SPEC.md).

## What exists

- **`zerotivi-ext`**: a service that drives the external screen (SPI + GPIO + the EXT 5 V rail) and shows the frames it
  receives on a unix socket. It runs outside the Gh0st OS sandbox, which cannot open the SPI and GPIO devices. When the
  last client leaves, the panel goes to sleep, the lines are released and the 5 V is cut.
- **`zerotivi-proto`**: its protocol and client, plus `ext_diag` (one labelled test per step) and `ext_demo`.
- **`zerotivi-core`**: M3U lists, the Retro TV schedule, Internet Archive and iptv-org helpers, settings. No I/O.

## What to know

- The panel has **no MISO line**: the software cannot tell whether a screen is plugged in. The app will therefore start on
  the built-in screen, ask the user to confirm the picture on the external one, and never switch the built-in one off.
- The external screen and the built-in one share the `spi0` bus. Measured with the built-in screen idle: 35 full
  320x240 frames a second. Under a video the built-in screen takes bus time too (the display kit's notes say 10 to 20
  updates a second), not measured here yet.
- If ScreenExpansionKit's mirror is running, `zerotivi-ext` answers "busy" and touches nothing.

## Build

```sh
cargo test                                              # 112 tests
packaging/build-deb.sh                                  # dist/ZeroTivi_0.1.0_rev1_arm64.deb
cargo run -p zerotivi-app -- --demo home --png out.png --lang fr   # the home screen, no device
cargo build --release --target aarch64-unknown-linux-gnu -p zerotivi-ext   # needs aarch64-linux-gnu-gcc
zerotivi-ext --probe                                    # on the device: six colour bands for 5 s, no socket
```

Crates: `zerotivi-core`, `zerotivi-proto`, `zerotivi-ext`, `zerotivi-ui` (canvas, font, widgets, four languages),
`zerotivi-app` (the `zerotivi` binary). The external screen switch (`E`) works on a CardputerZero, with the Isolation of the app on.

Not affiliated with M5Stack, with the seller of the kit, or with any broadcaster.

License: MIT
