#!/bin/sh
# Copy the binary and systemd unit to the CardputerZero and (re)start the service.
# Usage: scripts/deploy.sh user@host [aarch64|armv7]
set -eu
host=${1:?usage: deploy.sh user@host [aarch64|armv7]}
arch=${2:-aarch64}
case $arch in
  aarch64) target=aarch64-unknown-linux-musl ;;
  armv7)   target=armv7-unknown-linux-musleabihf ;;
esac
cd "$(dirname "$0")/.."
bin=target/$target/release/cardconnect
[ -f "$bin" ] || scripts/build-pi.sh "$arch"
user=${host%@*}
[ "$user" = "$host" ] && user=$(ssh "$host" id -un)
sed "s/@USER@/$user/" scripts/cardconnect.service > /tmp/cardconnect.service.$$
scp "$bin" "$host:/tmp/cardconnect"
scp /tmp/cardconnect.service.$$ "$host:/tmp/cardconnect.service"
rm -f /tmp/cardconnect.service.$$
ssh -t "$host" 'sudo install -m 755 /tmp/cardconnect /usr/local/bin/cardconnect &&
  sudo install -m 644 /tmp/cardconnect.service /etc/systemd/system/cardconnect.service &&
  sudo systemctl daemon-reload && sudo systemctl enable --now cardconnect && sudo systemctl restart cardconnect &&
  sleep 1 && systemctl --no-pager status cardconnect | head -12'
