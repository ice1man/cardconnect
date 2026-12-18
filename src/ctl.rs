//! Local control socket: lets the CLI (`cardconnect ping`, `cardconnect open`,
//! ...) and app launchers talk to the running daemon. One JSON request line,
//! one JSON reply line.

use crate::core::{Core, Request};
use crate::state::PairState;
use crate::ui::UiMsg;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::{debug, warn};

/// RuntimeDirectory of the packaged systemd service.
pub const RUN_DIR: &str = "/run/cardconnect";

pub fn socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("CARDCONNECT_SOCKET") {
        return p.into();
    }
    // The packaged service's runtime directory, when it exists.
    let run = std::path::Path::new(RUN_DIR);
    if run.is_dir() {
        return run.join("ctl.sock");
    }
    // Otherwise the private config dir: the same for a daemon and a login
    // shell of the same user, and not writable by other users.
    crate::config::Store::default_dir().join("ctl.sock")
}

pub fn status(core: &Core) -> Value {
    let st = core.state.lock().unwrap();
    let devices: Vec<Value> = st
        .devices
        .values()
        .map(|d| {
            json!({
                "id": d.id,
                "name": d.name,
                "type": d.dtype,
                "connected": d.connected,
                "pair": match d.pair {
                    PairState::Paired => "paired",
                    PairState::Unpaired => "unpaired",
                    PairState::Requested { .. } => "requested",
                    PairState::Incoming { .. } => "incoming",
                },
                "verification_key": d.verification_key,
                "battery": d.battery.map(|(c, ch)| json!({"charge": c, "charging": ch})),
                "notifications": d.notifications.len(),
                "active": st.active.as_deref() == Some(d.id.as_str()),
            })
        })
        .collect();
    json!({ "ok": true, "name": st.our_name, "devices": devices, "alarm": core.alarm.is_ringing() })
}

pub async fn serve(core: Arc<Core>, ui: Option<Sender<UiMsg>>) -> Result<()> {
    let path = socket_path();
    if UnixStream::connect(&path).await.is_ok() {
        anyhow::bail!("another cardconnect is already running ({})", path.display());
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    debug!("control socket at {}", path.display());
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let (core, ui) = (core.clone(), ui.clone());
            tokio::spawn(async move {
                if let Err(e) = client(core, ui, stream).await {
                    warn!("control client: {e:#}");
                }
            });
        }
    });
    Ok(())
}

async fn client(core: Arc<Core>, ui: Option<Sender<UiMsg>>, stream: UnixStream) -> Result<()> {
    let (rd, mut wr) = stream.into_split();
    let mut line = String::new();
    BufReader::new(rd.take(64 * 1024)).read_line(&mut line).await?;
    let v: Value = serde_json::from_str(&line).context("bad request")?;
    let reply = match v.get("cmd").and_then(|c| c.as_str()) {
        Some("status") => status(&core),
        Some("open") => match ui {
            Some(ui) => {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = ui.send(UiMsg::Open(Some(tx)));
                // Block until the user closes the app (for launchers that wait on us).
                let _ = tokio::task::spawn_blocking(move || rx.recv()).await;
                json!({ "ok": true })
            }
            None => json!({ "ok": false, "error": "daemon has no display" }),
        },
        Some("find_me") => {
            core.find_me("cardconnect".into());
            json!({ "ok": true })
        }
        Some("find_me_stop") => {
            core.alarm.stop();
            json!({ "ok": true })
        }
        Some("close") => match ui {
            Some(ui) => {
                let _ = ui.send(UiMsg::Close);
                json!({ "ok": true })
            }
            None => json!({ "ok": false, "error": "daemon has no display" }),
        },
        Some("toast") => match ui {
            Some(ui) => {
                let t = crate::ui::Toast {
                    title: v.get("title").and_then(|t| t.as_str()).unwrap_or("").into(),
                    body: v.get("body").and_then(|t| t.as_str()).unwrap_or("").into(),
                    urgent: false,
                };
                let _ = ui.send(UiMsg::Toast(t));
                json!({ "ok": true })
            }
            None => json!({ "ok": false, "error": "daemon has no display" }),
        },
        _ => match serde_json::from_value::<Request>(v) {
            Ok(req) => match core.command(req) {
                Ok(()) => json!({ "ok": true }),
                Err(e) => json!({ "ok": false, "error": e }),
            },
            Err(e) => json!({ "ok": false, "error": format!("bad command: {e}") }),
        },
    };
    let mut out = serde_json::to_vec(&reply)?;
    out.push(b'\n');
    wr.write_all(&out).await?;
    Ok(())
}

/// Send one request to the running daemon and return its reply.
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
