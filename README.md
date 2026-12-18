# cardconnect

**KDE Connect for the M5Stack CardputerZero.** It pairs with the KDE Connect apps on Android,
iOS, Linux, Windows and macOS on the same Wi-Fi network, and puts your phone's notifications,
messages and music controls on the CardputerZero's 320×170 screen and keyboard.

<img src="screenshots/home.png" alt="Home" width="320"> <img src="screenshots/notifications.png" alt="Notifications" width="320">
<img src="screenshots/messages.png" alt="SMS conversation" width="320"> <img src="screenshots/media.png" alt="Media control" width="320">

The official KDE Connect needs Qt, KDE Frameworks and D-Bus, too heavy for a 512 MB device
without a touchscreen. cardconnect is one small static Rust binary (~3 MB, a few MB of RAM)
that speaks the KDE Connect LAN protocol (v8) itself. It runs as a background service and:

- draws **notification toasts** straight onto the framebuffer, over whatever is on screen;
- opens a **full-screen app** from the CardputerZero launcher (**cardConnect**), with
  `ctrl+alt+k`, or with `cardconnect open`.

cardConnect is an independent implementation of the KDE Connect protocol. It is not made or
endorsed by KDE.

## Install

> [!IMPORTANT]
> cardconnect is distributed through the **ICLX apt repository** at https://apt.icecubelabs.xyz/,
> and **you need that repository set up on the CardputerZero to install it.** The package depends
> on `iclx-archive-keyring`, which only that repository provides.

On the CardputerZero (Debian 13 trixie), set up the repository once:

```sh
sudo curl -fsSLo /usr/share/keyrings/iclx-archive-keyring.gpg https://apt.icecubelabs.xyz/iclx-archive-keyring.gpg
gpg --show-keys /usr/share/keyrings/iclx-archive-keyring.gpg   # must show F46D BCC4 C6F9 98CC AD48  55B8 07F1 F103 2119 CCCD
printf 'Types: deb\nURIs: https://apt.icecubelabs.xyz/\nSuites: trixie\nComponents: main\nSigned-By: /usr/share/keyrings/iclx-archive-keyring.gpg\nArchitectures: amd64 arm64 riscv64\n' \
  | sudo tee /etc/apt/sources.list.d/iclx.sources
sudo apt update
sudo apt install iclx-archive-keyring
```

The full instructions are on https://apt.icecubelabs.xyz/. Then install cardconnect:

```sh
sudo apt install --no-install-recommends cardconnect
```

The service starts right away and at every boot. **cardConnect** appears in the launcher.
Updates come with `sudo apt upgrade`.

To pair, open KDE Connect on your phone or computer. The CardputerZero shows up as
"CardputerZero". Request pairing there, check that the 8-character key matches the one on the
CardputerZero's screen, and press `y`. You can also start pairing from the app: Devices → Enter.

## Features

- **Notifications** from the phone: pop up on screen; read, dismiss, reply, and use their actions.
- **SMS**: conversation list, threads, and sending messages.
- **Media control**: play/pause, next/previous, volume, switching players.
- **Remote keyboard**: type on the phone or computer from the CardputerZero's keyboard.
- **Clipboard** sync, and **sharing** files, text and links both ways.
- **Battery**: the phone's battery in the status bar, and the CardputerZero's battery reported
  to your phone and computer.
- **Ping**, and **find my device** both ways. When a phone or computer rings the CardputerZero, it
  plays a loud alarm at full volume and flashes "HERE I AM!" until you press a key; the volume
  is put back afterwards.
- **Notification API**: other apps on the CardputerZero can post notifications that pop up on
  its screen and on your paired phone and computer. See [docs/notify-api.md](docs/notify-api.md).

<img src="screenshots/find-my-device.png" alt="Find my device" width="320">

## Build

```sh
cargo build --release                  # host build
cargo build --features sim             # host build with the desktop simulator window
scripts/build-pi.sh aarch64            # static binary for the device (use armv7 for a 32-bit OS)
```

`build-pi.sh` needs the Rust musl target (added automatically) and an upstream LLVM
(`clang`, `llvm-ar`; set `LLVM_BIN` if it isn't in `/usr/lib/llvm-*/bin`). No ARM sysroot or Docker.

## Building and installing from source

### Your own .deb (APPLaunch app)

```sh
scripts/build-deb.sh                   # -> dist/cardconnect_<version>-1_arm64.deb
                                       # ICLX=0 to drop the iclx-archive-keyring dependency
scp dist/cardconnect_*_arm64.deb pi@cardputer:/tmp/
ssh pi@cardputer sudo dpkg -i /tmp/cardconnect_*_arm64.deb
```

The package uses the layout of M5Stack's CardputerZero-AppBuilder, so "cardConnect" shows up in
the launcher; selecting it opens the app, and closing the app returns to the launcher. It also
installs `/usr/bin/cardconnect` and `cardconnect.service`, enabled and started on install. The
service runs as `pi` (the stock image's user) with the `video` and `input` groups. If the
device's first account (uid 1000) is someone else, the install runs it as that account instead,
through `/etc/systemd/system/cardconnect.service.d/user.conf`. Its control socket is
`/run/cardconnect/ctl.sock` and the notification API's is `/run/cardconnect/notify.sock`; the
CLI finds them there on its own.
`PKG_MAINTAINER` and `PKG_REVISION` override the control-file fields. `STORE=1` builds the
CardputerZero App Store variant into `dist/store/` (see [docs/store-submission.md](docs/store-submission.md)).

If you used `deploy.sh` before, remove `/etc/systemd/system/cardconnect.service` and
`/usr/local/bin/cardconnect` first, or they shadow the packaged ones.

### Without packaging

```sh
ssh pi@cardputer uname -m              # aarch64 -> aarch64, armv7l -> armv7
scripts/deploy.sh pi@cardputer aarch64
```

This installs `/usr/local/bin/cardconnect` and a systemd unit that runs as that user with the
`video` (framebuffer) and `input` (keyboard) groups.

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

## Hardware notes

Tested on a CardputerZero with the stock Debian 13 image and its APPLaunch launcher:

- The LCD is `/dev/fb0` (`panel-mipi-dbid`, 320×170, 16 bpp). Toasts are drawn over the
  launcher and repainted every second, because the launcher keeps redrawing its clock.
- The keyboard is `tca8418c`. While the app or the find-my-device alert is open, cardconnect
  takes the keyboard for itself (`EVIOCGRAB`), so keys don't also reach the launcher.
- Battery: `bq27220` fuel gauge. Sound: the ES8389 codec through PipeWire.
- The Fn-layer arrows (Fn + `;` `.` `,` `/`, Fn + `` ` `` = Esc) follow the original Cardputer
  layout. If the driver already sends arrow keys, those work as they are.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
