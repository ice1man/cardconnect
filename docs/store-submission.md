# Submitting to the CardputerZero App Store

The store listing lives in [`app-builder.json`](../app-builder.json). Its `store` section holds
the title, summary, categories, screenshots in `store/screenshots/` (320×170), the icon
(`packaging/icon.png`), the license, the share code `KDEC` and the permissions.

There are two builds of the same version:

| Build | Command | Output | Difference |
|---|---|---|---|
| ICLX apt repo | `scripts/build-deb.sh` | `dist/` | `Depends: iclx-archive-keyring` |
| App Store | `STORE=1 scripts/build-deb.sh` | `dist/store/` | no ICLX dependency |

## First submission

1. Get M5Stack's tool (Python 3, git and dpkg-deb are enough):
   ```sh
   git clone https://github.com/m5stack/CardputerZero-AppBuilder ~/k/CardputerZero-AppBuilder
   ~/k/CardputerZero-AppBuilder/czdev login        # GitHub device login in the browser
   ```
2. Build the store package:
   ```sh
   PKG_MAINTAINER='Ice Cube Labs <ice@icecubelabs.xyz>' STORE=1 scripts/build-deb.sh
   ```
3. Publish from this repo's root, so czdev finds `app-builder.json`:
   ```sh
   ~/k/CardputerZero-AppBuilder/czdev publish --deb dist/store/cardconnect_0.1.6-1_arm64.deb
   ```
   czdev first checks the listing against the store's policy, then:
   - forks `CardputerZero/packages` to your account;
   - uploads the .deb to a `czdev-buffer` release on the fork;
   - opens a PR with the listing.

   Keep that release in place until the version appears in the store.
4. **First release only:** post a short video of cardConnect running on a real CardputerZero in
   the PR's comments. A maintainer merges it after watching. For example: pair with a phone, a
   notification pops up, open the app from the launcher, ring it with "Find my device".

## Updates

Bump `version` in `Cargo.toml` and `app-builder.json` (the store rejects a version that isn't
newer), rebuild with `STORE=1`, and run `czdev publish` again. Updates merge automatically once
validation passes. To change only the listing, edit `app-builder.json` and run `czdev publish`
with no `--deb` (store listing only).

## What the store checks in the .deb

- It has a `usr/share/APPLaunch/applications/*.desktop` entry.
- Files go only in allowed places: `usr/bin/cardconnect`, `usr/share/APPLaunch/`,
  `usr/share/doc/`, and `usr/lib/systemd/system/cardconnect.service`.
- No systemd service runs as root. The unit has `User=pi`, and postinst overrides it with a
  drop-in when the device's first user has another name.
- Maintainer scripts contain no `rm` of system directories, `curl | sh` and the like.
