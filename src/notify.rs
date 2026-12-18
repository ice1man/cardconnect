//! Notification API for other apps on the device (see docs/notify-api.md).
//!
//! A Unix socket any local user may write to (mode 0666). Each line is one JSON
//! request, answered by one JSON line; a connection can send many:
//!   {"op":"post","app":"Timer","title":"Tea","body":"Ready","id":"tea"} -> {"ok":true,"id":"tea"}
//!   {"op":"cancel","app":"Timer","id":"tea"}                           -> {"ok":true}
//! It can only post and withdraw notifications; everything else is on the
//! owner-only control socket.

use crate::core::Core;
use crate::plugins::notification::{self, PostRequest};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tracing::{debug, warn};

/// Longest request line.
const MAX_LINE: usize = 64 * 1024;
/// Posts per second per connection.
const RATE: u32 = 20;

pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("CARDCONNECT_NOTIFY_SOCKET") {
        return p.into();
    }
    let ctl = crate::ctl::socket_path();
    ctl.with_file_name("notify.sock")
}

pub async fn serve(core: Arc<Core>) -> Result<()> {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666))?;
    debug!("notify socket at {}", path.display());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let core = core.clone();
            tokio::spawn(async move {
                if let Err(e) = client(core, stream).await {
                    debug!("notify client: {e:#}");
                }
            });
        }
    });
    Ok(())
}

async fn client(core: Arc<Core>, stream: tokio::net::UnixStream) -> Result<()> {
    let (rd, mut wr) = stream.into_split();
    let mut rd = BufReader::new(rd);
    let mut window = (Instant::now(), 0u32);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = (&mut rd).take(MAX_LINE as u64 + 1).read_until(b'\n', &mut buf).await?;
        if n == 0 {
            return Ok(());
        }
        if n > MAX_LINE {
            reply(&mut wr, &json!({ "ok": false, "error": "line too long" })).await?;
            return Ok(());
        }
        if buf.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        if window.0.elapsed() >= Duration::from_secs(1) {
            window = (Instant::now(), 0);
        }
        window.1 += 1;
        let out = if window.1 > RATE {
            json!({ "ok": false, "error": "too many requests" })
        } else {
            handle(&core, &buf)
        };
        reply(&mut wr, &out).await?;
    }
}

async fn reply(wr: &mut tokio::net::unix::OwnedWriteHalf, v: &Value) -> Result<()> {
    let mut out = serde_json::to_vec(v)?;
    out.push(b'\n');
    wr.write_all(&out).await?;
    Ok(())
}

pub fn handle(core: &Arc<Core>, line: &[u8]) -> Value {
    let v: Value = match serde_json::from_slice(line) {
        Ok(v) => v,
        Err(e) => return json!({ "ok": false, "error": format!("bad JSON: {e}") }),
    };
    match v.get("op").and_then(|o| o.as_str()).unwrap_or("post") {
        "post" => match serde_json::from_value::<PostRequest>(v) {
            Ok(r) => match notification::post(core, r) {
                Ok(id) => json!({ "ok": true, "id": id }),
                Err(e) => json!({ "ok": false, "error": e }),
            },
            Err(e) => json!({ "ok": false, "error": format!("bad request: {e}") }),
        },
        "cancel" => {
            let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
            if notification::cancel(core, &s("app"), &s("id")) {
                json!({ "ok": true })
            } else {
                json!({ "ok": false, "error": "no such notification" })
            }
        }
        other => {
            warn!("notify: unknown op {other:?}");
            json!({ "ok": false, "error": "unknown op (post, cancel)" })
        }
    }
}

/// Send one request (for the CLI) and return the reply.
pub fn request(req: &Value) -> Result<Value> {
    use std::io::{BufRead, Write};
    let path = socket_path();
    let mut s = std::os::unix::net::UnixStream::connect(&path)
        .with_context(|| format!("cannot reach the daemon at {} (is it running?)", path.display()))?;
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    s.write_all(&line)?;
    let mut reply = String::new();
    std::io::BufReader::new(s).read_line(&mut reply)?;
    Ok(serde_json::from_str(&reply)?)
}
