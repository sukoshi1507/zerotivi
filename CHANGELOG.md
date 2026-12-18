# Changelog

## 0.1.0

Work in progress, not released: there is no app and no package yet.

- `zerotivi-ext`: service that owns the external 320x240 SPI screen of the flip-up display kit and shows the frames
  ZeroTivi sends on a unix socket. Checked on a CardputerZero: test bands, full-screen colours, a static bar, a moving bar
  at 35 full frames a second (idle built-in screen) and a picture sent in strips of 8 rows.
- `zerotivi-proto`: wire protocol and client of that service, with two bring-up tools (`ext_diag`, `ext_demo`).
- `zerotivi-core`: M3U lists, the Retro TV schedule (same programme on every device at the same minute), Internet Archive
  and iptv-org helpers, settings.
