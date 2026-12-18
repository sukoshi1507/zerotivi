# Changelog

## 0.1.0

Work in progress, not released: the app only shows its home screen and there is no package yet.

- `zerotivi-ext`: service that owns the external 320x240 SPI screen of the flip-up display kit and shows the frames
  ZeroTivi sends on a unix socket. Checked on a CardputerZero: test bands, full-screen colours, a static bar, a moving bar
  at 35 full frames a second (idle built-in screen) and a picture sent in strips of 8 rows.
- `zerotivi-proto`: wire protocol and client of that service, with two bring-up tools (`ext_diag`, `ext_demo`).
- `zerotivi-ui` and `zerotivi-app`: the common layer of the family (canvas, font, widgets, `gh0st.rs`, framebuffer, keys) and a
  home screen with the tabs TV / Retro / Radio / Browse / Favs and a sample list, in French, English, Japanese and Chinese.
  `zerotivi --demo home --png out.png` renders it without a device. Not tried on a device.
- `zerotivi-core`: M3U lists, the Retro TV schedule (same programme on every device at the same minute), Internet Archive
  and iptv-org helpers, settings.
