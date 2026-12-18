# Notification API

Any program on the CardputerZero can post a notification through cardconnect. The notification:
- pops up as a toast on the CardputerZero's screen;
- is sent to every connected paired KDE Connect device (phone, desktop), showing under the
  posting app's name. Dismissing it there removes it everywhere.

## Socket

`/run/cardconnect/notify.sock` (the `.deb`'s service), mode `0666`: every local user and app
may post. It only accepts post and cancel. Pairing and all other control stay on the
owner-only `ctl.sock`. `$CARDCONNECT_NOTIFY_SOCKET` overrides the path; without the
package it is `notify.sock` next to the control socket.

Send one JSON object per line. Each line gets one JSON reply line. A connection can stay open
for many requests (at most 20 per second).

### Post

```json
{"op":"post","app":"Timer","id":"tea","title":"Tea ready","body":"Steeped 4 minutes"}
```
Reply: `{"ok":true,"id":"tea"}`

| field | | |
|---|---|---|
| `app` | recommended | your app's name, ≤ 32 chars (default `app`) |
| `title`, `body` | one required | ≤ 128 and ≤ 1024 chars |
| `id` | optional | letters, digits, `- _ .`, ≤ 64 chars. Posting again with the same `app` + `id` updates the notification. If you leave it out, a new id is generated and returned. |
| `urgent` | optional | the toast stays up three times longer |
| `toast` | optional, default `true` | `false`: don't show it on the CardputerZero |
| `forward` | optional, default `true` | `false`: don't send it to paired devices |

### Cancel

```json
{"op":"cancel","app":"Timer","id":"tea"}
```
Reply: `{"ok":true}`, or `{"ok":false,"error":"no such notification"}`.

Errors always come back as `{"ok":false,"error":"..."}`.

The 50 most recent notifications are kept. A device that connects later gets the ones that are
still active.

## Examples

Shell:
```sh
cardconnect notify --app Timer --id tea "Tea ready" "Steeped 4 minutes"
cardconnect notify --app Timer --cancel tea
cardconnect notify --local "Only on this screen"
cardconnect notify --remote "Only on the phone"
# without the CLI:
echo '{"op":"post","app":"Backup","title":"Backup done"}' | socat - UNIX-CONNECT:/run/cardconnect/notify.sock
```

Python:
```python
import json, socket

def notify(title, body="", app="MyApp", **kw):
    with socket.socket(socket.AF_UNIX) as s:
        s.connect("/run/cardconnect/notify.sock")
        s.sendall((json.dumps({"op": "post", "app": app, "title": title, "body": body, **kw}) + "\n").encode())
        return json.loads(s.makefile().readline())

notify("Download finished", "song.mp3", app="Music")
```

C (no dependencies; escape `"` and `\` in your strings first):
```c
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

/* Returns 0 when the daemon accepted the notification. */
int cardconnect_notify(const char *app, const char *title, const char *body) {
    struct sockaddr_un a = { .sun_family = AF_UNIX };
    strncpy(a.sun_path, "/run/cardconnect/notify.sock", sizeof a.sun_path - 1);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    if (connect(fd, (struct sockaddr *)&a, sizeof a) < 0) { close(fd); return -1; }
    char req[2048], rep[256] = {0};
    int n = snprintf(req, sizeof req,
        "{\"op\":\"post\",\"app\":\"%s\",\"title\":\"%s\",\"body\":\"%s\"}\n", app, title, body);
    if (n < 0 || n >= (int)sizeof req || write(fd, req, n) != n) { close(fd); return -1; }
    ssize_t r = read(fd, rep, sizeof rep - 1);
    close(fd);
    return (r > 0 && strstr(rep, "\"ok\":true")) ? 0 : -1;
}
```
If cardconnect isn't installed or running, `connect` fails. Treat notifications as best-effort.
