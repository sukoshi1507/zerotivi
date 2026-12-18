#!/bin/sh
# SPDX-License-Identifier: MIT
# Builds the Debian package (arm64, statically linked).  packaging/build-deb.sh [--revision rev1]
# Needs the aarch64 Rust target and aarch64-linux-gnu-gcc (see .cargo/config.toml).
# Output: dist/ZeroTivi_<version>_<revision>_arm64.deb
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CARGO=${CARGO:-cargo}
REVISION=rev1
while [ $# -gt 0 ]; do
    case "$1" in
        --revision) shift; REVISION=$1 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done
VERSION=$("$ROOT/packaging/check-version.sh")
NAME=ZeroTivi_${VERSION}_${REVISION}_arm64
STAGE="$ROOT/dist/deb/$NAME"
OUT="$ROOT/dist/$NAME.deb"

("$CARGO" build --release --locked --target aarch64-unknown-linux-gnu -p zerotivi-app -p zerotivi-ext)
TARGET="$ROOT/target/aarch64-unknown-linux-gnu/release"
for b in zerotivi zerotivi-ext; do
    [ -x "$TARGET/$b" ] || { echo "missing $TARGET/$b" >&2; exit 1; }
done

rm -rf "$STAGE"
install -d -m 755 "$STAGE/DEBIAN" "$STAGE/usr/bin" "$STAGE/usr/share/APPLaunch/applications" "$STAGE/usr/share/APPLaunch/share/images" \
    "$STAGE/usr/share/doc/zerotivi"
install -m 755 "$TARGET/zerotivi" "$STAGE/usr/bin/zerotivi"
install -m 755 "$TARGET/zerotivi-ext" "$STAGE/usr/bin/zerotivi-ext"
# No unit in the package: the store only takes system services. The app writes the user unit itself the first time the
# user switches to the external screen (see zerotivi-app/src/ext.rs), and the service leaves by itself when idle.
install -m 644 "$ROOT/packaging/icon.png" "$STAGE/usr/share/APPLaunch/share/images/zerotivi.png"
cat > "$STAGE/usr/share/APPLaunch/applications/zerotivi.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=ZeroTivi
Comment=Internet TV and radio
Exec=/usr/bin/zerotivi
Icon=share/images/zerotivi.png
Terminal=false
Categories=AudioVideo;Video;
StartupNotify=false
X-Gh0st-Permissions=network
DESKTOP
chmod 644 "$STAGE/usr/share/APPLaunch/applications/zerotivi.desktop"
install -m 644 "$ROOT/README.md" "$STAGE/usr/share/doc/zerotivi/README.md"
install -m 644 "$ROOT/THIRD_PARTY.md" "$STAGE/usr/share/doc/zerotivi/THIRD_PARTY.md"
install -m 644 "$ROOT/LICENSE" "$STAGE/usr/share/doc/zerotivi/copyright"

SIZE=$(du -sk --exclude=DEBIAN "$STAGE" | cut -f1)
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: zerotivi
Version: ${VERSION}-${REVISION}
Architecture: arm64
Maintainer: sukoshi1507 <17269210+sukoshi1507@users.noreply.github.com>
Installed-Size: ${SIZE}
Section: video
Priority: optional
Depends: fonts-noto-cjk
Description: Internet TV and radio for the CardputerZero
 Internet TV and radio, on the built-in screen or on the external screen of the
 flip-up display kit (E key). Statically linked Rust build. Work in progress.
CONTROL
mkdir -p "$ROOT/dist"
dpkg-deb --root-owner-group --build "$STAGE" "$OUT"
echo "== done: $OUT"
