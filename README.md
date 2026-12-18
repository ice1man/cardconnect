# cardconnect

KDE Connect for the M5Stack **CardputerZero** (Pi CM0, 320×170 LCD, 46-key keyboard).
One small static Rust binary (~3 MB) that speaks the KDE Connect LAN protocol (v8) directly,
with no Qt, KDE Frameworks or D-Bus. It runs as a service and:

- draws **notification toasts** straight onto the framebuffer, over whatever is on screen;
- opens a **full-screen app** with a hotkey (default `ctrl+alt+k`) or `cardconnect open`.

Features: notifications (read, dismiss, reply, actions), SMS (conversations, threads, send),
media control (play/pause, next/prev, volume), remote keyboard, clipboard, file and text
sharing (both directions), battery (the phone's, and ours reported to paired devices), ping,
find-my-phone (both directions).

When a phone or desktop uses "Ring"/"Find my device", the CardputerZero plays a loud generated
alarm at full volume (through PipeWire, PulseAudio or ALSA, whichever is there). Its screen
flashes "HERE I AM!" until a key is pressed or `ring_seconds` pass, then the volume is put back.

Other apps on the device can post notifications through cardconnect. They show as a toast here
and on paired phones and desktops: see [docs/notify-api.md](docs/notify-api.md).

## Build

```sh
cargo build --release                  # host build
cargo build --features sim             # host build with the desktop simulator window
scripts/build-pi.sh aarch64            # static binary for the device (use armv7 for a 32-bit OS)
```

`build-pi.sh` needs the Rust musl target (added automatically) and an upstream LLVM
(`clang`, `llvm-ar`; set `LLVM_BIN` if it isn't in `/usr/lib/llvm-*/bin`). No ARM sysroot or Docker.

## Install on the device

### As a .deb (APPLaunch app)

```sh
scripts/build-deb.sh                   # -> dist/cardconnect_<version>-1_arm64.deb
scp dist/cardconnect_*_arm64.deb pi@cardputer:/tmp/
ssh pi@cardputer sudo dpkg -i /tmp/cardconnect_*_arm64.deb
```

The package uses the layout of M5Stack's CardputerZero-AppBuilder, so "KDE Connect" shows up in
the launcher; selecting it opens the app, and closing the app returns to the launcher. It also
installs `/usr/bin/cardconnect` and `cardconnect.service`, enabled and started on install. The
service runs as the device's first user (uid 1000, else `pi`) with the `video` and `input`
groups; change that in `/etc/systemd/system/cardconnect.service.d/user.conf`. Its control socket
is `/run/cardconnect/ctl.sock` and the notification API's is `/run/cardconnect/notify.sock`
(`/etc/profile.d/cardconnect.sh` points the CLI at both).
`PKG_MAINTAINER` and `PKG_REVISION` override the control-file fields.

If you used `deploy.sh` before, remove `/etc/systemd/system/cardconnect.service` and
`/usr/local/bin/cardconnect` first, or they shadow the packaged ones.

### Without packaging

```sh
ssh pi@cardputer uname -m              # aarch64 -> aarch64, armv7l -> armv7
scripts/deploy.sh pi@cardputer aarch64
```

This installs `/usr/local/bin/cardconnect` and a systemd unit that runs as that user with the
`video` (framebuffer) and `input` (keyboard) groups.

Then open KDE Connect on the phone. The CardputerZero appears as "CardputerZero"; pair from the
phone, check that the 8-character key matches, and press `y`. Or open the app → Devices → Enter.

## Using it

| Where | Keys |
|---|---|
| Anywhere | `ctrl+alt+k` open/close app; `Esc` dismisses a toast |
| Find my device | any key stops the alarm |
| Lists | `Fn+;` / `Fn+.` (or arrows) move, `Enter` open, `Esc` back |
| Home | letter shortcuts: `n`otifications `m`essages `p` media `k`eyboard `c`lipboard `f` send file `t`ransfers p`i`ng `r`ing `d`evices |
| Notification | `r` reply, `d` dismiss, `1`–`9` actions |
| Messages | `n` new message, type + `Enter` to send in a thread |
| Media | `Enter` play/pause, `←`/`→` prev/next, `+`/`-` volume, `Tab` switch player |
| Remote keyboard | every key goes to the phone; `Esc` leaves, `Alt+Esc` sends Esc |

Command line (talks to the running daemon):

```sh
cardconnect status | ping [msg] | ring | send FILE | share TEXT|URL | clip TEXT
cardconnect pair|accept|unpair [DEVICE_ID] | connect IP | toast TITLE [BODY]
cardconnect open      # for app launchers: opens the app and returns when it closes
cardconnect close     # close the app (returns the screen to whatever was there)
cardconnect alarm [stop]   # ring this device, as when a phone uses "find my device"
cardconnect notify [--app NAME] [--id ID] [--urgent] [--local|--remote] TITLE [BODY]
cardconnect notify --cancel ID [--app NAME]
```

The notification API for other programs (socket protocol, Python and C examples) is in
[docs/notify-api.md](docs/notify-api.md).

## Configuration

`~/.config/cardconnect/config.toml` (created on first run):

```toml
device_name = "CardputerZero"
device_type = "laptop"
downloads_dir = "~/Downloads"
framebuffer = "/dev/fb0"
rotate = 0              # 0/90/180/270 if the panel's native orientation is portrait
keyboard = ""           # evdev path; empty = auto-detect
hotkey = "ctrl+alt+k"
toast_seconds = 4
overlay_toasts = true
ring_command = ""       # replaces the built-in alarm sound, e.g. "mpv ~/alarm.mp3"
ring_seconds = 60       # how long "find my device" rings unless a key is pressed
battery = true          # report our battery to paired devices (checked every 30 s)
battery_path = ""       # power_supply dir, e.g. /sys/class/power_supply/bq27220-0; empty = auto
```

Paired devices' certificates live in `trusted/`. Logs: `CARDCONNECT_LOG=debug`.

## Testing

- `cargo test`: packets, identity, pairing key, file-name sanitizing, a real two-sided TLS
  handshake with payload transfer on loopback, and a render of every screen
  (`CARDCONNECT_RENDER_DIR=/some/dir cargo test render_all` writes them as PPM images).
- Against a desktop KDE Connect on the same machine: run with a throwaway config
  (`CARDCONNECT_DIR=/tmp/cc CARDCONNECT_SOCKET=/tmp/cc.sock cardconnect headless`). UDP 1716 is
  taken by kdeconnectd, so cardconnect only broadcasts and kdeconnectd connects to it. Then pair
  with `kdeconnect-cli --pair -d <id>` and accept with `cardconnect accept`.

## Not yet verified on real hardware

The protocol is tested against KDE Connect 25.04. The device-specific parts are written from
specs and need a check on a real CardputerZero:

- **Keyboard keycodes.** The Fn layer assumes the original Cardputer layout (Fn + `;` `.` `,` `/`
  = arrows, Fn + `` ` `` = Esc) and that the driver reports `KEY_FN`. If the driver already sends
  arrow keys, those work as they are.
- **Framebuffer format and orientation.** 16 and 32 bpp are handled; set `rotate` if the UI
  comes out sideways.
- **What owns the screen.** Toasts and the app assume a plain framebuffer console. If the stock
  image runs its own launcher drawing to the framebuffer or DRM, it may draw over toasts.
  Launching through `cardconnect open` avoids that for the app; toasts may need a DRM backend.
