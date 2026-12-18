# Let `cardconnect ...` in a login shell reach the packaged service's control socket.
export CARDCONNECT_SOCKET=/run/cardconnect/ctl.sock
export CARDCONNECT_NOTIFY_SOCKET=/run/cardconnect/notify.sock
