#!/bin/sh
# APPLaunch entry: show the cardconnect app, return to the launcher when it closes.
# The daemon (cardconnect.service) owns the connection; this only asks it to open.
export CARDCONNECT_SOCKET="${CARDCONNECT_SOCKET:-/run/cardconnect/ctl.sock}"
if ! /usr/bin/cardconnect status >/dev/null 2>&1; then
    if [ "$(id -u)" = 0 ]; then
        systemctl start cardconnect.service 2>/dev/null || true
    fi
    i=0
    while [ $i -lt 20 ] && ! /usr/bin/cardconnect status >/dev/null 2>&1; do
        sleep 0.25; i=$((i + 1))
    done
fi
exec /usr/bin/cardconnect open
