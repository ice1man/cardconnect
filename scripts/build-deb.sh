#!/bin/sh
# Build an APPLaunch-compatible .deb for the CardputerZero.
# Usage: scripts/build-deb.sh [aarch64|armv7]   (default aarch64 -> arm64 .deb)
#
# Layout follows M5Stack's CardputerZero-AppBuilder (scripts/pack-deb.sh):
#   /usr/share/APPLaunch/applications/cardconnect.desktop   launcher entry
#   /usr/share/APPLaunch/bin/cardconnect                     opens the app
#   /usr/share/APPLaunch/share/images/cardconnect.png        icon
# plus the daemon itself:
#   /usr/bin/cardconnect, /usr/lib/systemd/system/cardconnect.service
#
# Env: PKG_REVISION (default 1), PKG_MAINTAINER (default from git config),
#      ICLX=0 to drop the iclx-archive-keyring dependency (for a plain `dpkg -i` without the ICLX repo),
#      STORE=1 for the CardputerZero App Store build (implies ICLX=0; output in dist/store/).
set -eu
umask 022
arch=${1:-aarch64}
case $arch in
  aarch64) target=aarch64-unknown-linux-musl; debarch=arm64 ;;
  armv7)   target=armv7-unknown-linux-musleabihf; debarch=armhf ;;
  *) echo "unknown arch $arch" >&2; exit 1 ;;
esac
cd "$(dirname "$0")/.."

pkg=cardconnect
version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
rev=${PKG_REVISION:-1}
depends=
outdir=dist
if [ "${STORE:-0}" = 1 ]; then
    ICLX=0
    outdir=dist/store
fi
[ "${ICLX:-1}" = 0 ] || depends="Depends: iclx-archive-keyring
"
maint=${PKG_MAINTAINER:-"$(git config user.name 2>/dev/null || echo cardconnect) <$(git config user.email 2>/dev/null || echo noreply@localhost)>"}

scripts/build-pi.sh "$arch"
bin=target/$target/release/cardconnect

stage=$(mktemp -d)
chmod 755 "$stage"
trap 'rm -rf "$stage"' EXIT
launch=$stage/usr/share/APPLaunch

install -D -m 0755 "$bin"                        "$stage/usr/bin/cardconnect"
install -D -m 0755 packaging/app-launch.sh       "$launch/bin/cardconnect"
install -D -m 0644 packaging/icon.png            "$launch/share/images/cardconnect.png"
install -D -m 0644 packaging/cardconnect.service "$stage/usr/lib/systemd/system/cardconnect.service"
install -D -m 0644 README.md                     "$stage/usr/share/doc/cardconnect/README.md"
mkdir -p "$launch/applications"
cat > "$launch/applications/cardconnect.desktop" <<EOF
[Desktop Entry]
Name=cardConnect
Exec=/usr/share/APPLaunch/bin/cardconnect
Terminal=false
Sysplause=true
Icon=share/images/cardconnect.png
Type=Application
EOF

mkdir -p "$stage/DEBIAN"
for hook in postinst prerm postrm; do
    install -m 0755 "packaging/$hook" "$stage/DEBIAN/$hook"
done
size=$(du -sk --exclude=DEBIAN "$stage" | cut -f1)
cat > "$stage/DEBIAN/control" <<EOF
Package: $pkg
Version: $version-$rev
Architecture: $debarch
Maintainer: $maint
Section: utils
Priority: optional
Installed-Size: $size
${depends}Homepage: https://github.com/ice1man/cardconnect
Description: KDE Connect for the CardputerZero
 Pairs with the KDE Connect app on phones and desktops: notifications,
 SMS, clipboard, file sharing, media control, remote keyboard, battery,
 ping and find-my-phone. Runs as a background service that shows
 notifications on screen; open the full app from the launcher or with
 ctrl+alt+k.
EOF

mkdir -p "$outdir"
out=$outdir/${pkg}_${version}-${rev}_${debarch}.deb
dpkg-deb --root-owner-group -Zxz -b "$stage" "$out" >/dev/null
echo "built $out"
