use crate::core::Core;
use crate::proto::packet::{now_ms, Packet};
use crate::proto::payload;
use crate::state::Transfer;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::warn;

pub fn text(t: &str) -> Packet {
    Packet::new("kdeconnect.share.request", json!({ "text": t }))
}

pub fn url(u: &str) -> Packet {
    Packet::new("kdeconnect.share.request", json!({ "url": u }))
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let from = core.device_name(id);
    if let Some(t) = p.str("text") {
        super::clipboard::set_local(core, t.to_string(), now_ms());
        core.toast(format!("Text from {from}"), super::clean(t, 120));
    } else if let Some(u) = p.str("url") {
        super::clipboard::set_local(core, u.to_string(), now_ms());
        core.toast(format!("Link from {from}"), super::clean(u, 120));
    } else if p.str("filename").is_some() && p.payload_port().is_some() {
        let (core, id, p) = (core.clone(), id.to_string(), p.clone());
        tokio::spawn(async move { receive_file(&core, &id, &p).await });
    }
}

/// Keep only a plain file name: no directories, no leading dots, no control chars.
pub fn sanitize_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().filter(|c| !c.is_control()).take(200).collect();
    let s = s.trim().trim_start_matches('.').to_string();
    if s.is_empty() { "received_file".into() } else { s }
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

fn update_transfer(core: &Core, idx: usize, f: impl FnOnce(&mut Transfer)) {
    if let Some(t) = core.state.lock().unwrap().transfers.get_mut(idx) {
        f(t);
    }
    core.changed();
}

fn new_transfer(core: &Core, name: &str, incoming: bool, total: u64) -> usize {
    let mut st = core.state.lock().unwrap();
    // Forget finished transfers beyond the last few.
    while st.transfers.len() >= 8 {
        match st.transfers.iter().position(|t| t.finished) {
            Some(i) => {
                st.transfers.remove(i);
            }
            None => break,
        }
    }
    st.transfers.push(Transfer { name: name.into(), incoming, done: 0, total, finished: false, error: None });
    st.transfers.len() - 1
}

async fn receive_file(core: &Arc<Core>, id: &str, p: &Packet) {
    let Some((ip, cert)) = core.link_peer(id) else { return };
    let name = sanitize_filename(p.str("filename").unwrap_or(""));
    let size = p.payload_size.unwrap_or(-1);
    let dir = core.store.downloads_dir();
    let idx = new_transfer(core, &name, true, size.max(0) as u64);
    let result: anyhow::Result<PathBuf> = async {
        tokio::fs::create_dir_all(&dir).await?;
        let dest = unique_path(&dir, &name);
        let part = dest.with_file_name(format!(".{}.part", dest.file_name().unwrap().to_string_lossy()));
        let mut f = tokio::fs::File::create(&part).await?;
        let mut last = 0u64;
        let r = payload::fetch(&core.tls, ip, p.payload_port().unwrap(), size, &cert, &mut f, |n| {
            if n - last > 64 * 1024 {
                last = n;
                update_transfer(core, idx, |t| t.done = n);
            }
        })
        .await;
        drop(f);
        if let Err(e) = r {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e);
        }
        tokio::fs::rename(&part, &dest).await?;
        Ok(dest)
    }
    .await;
    match result {
        Ok(dest) => {
            update_transfer(core, idx, |t| {
                t.done = t.total;
                t.finished = true;
            });
            core.toast("File received", dest.display().to_string());
        }
        Err(e) => {
            warn!("receiving {name}: {e:#}");
            update_transfer(core, idx, |t| {
                t.finished = true;
                t.error = Some(e.to_string());
            });
            core.toast("Transfer failed", name);
        }
    }
}

pub fn send_file(core: &Arc<Core>, id: &str, path: String) -> Result<(), String> {
    let path = crate::config::expand_tilde(&path);
    let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    let (ip, cert) = core.link_peer(id).ok_or("device not connected")?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let size = meta.len() as i64;
    let (core, id) = (core.clone(), id.to_string());
    tokio::spawn(async move {
        let idx = new_transfer(&core, &name, false, size as u64);
        let result: anyhow::Result<()> = async {
            let mut f = tokio::fs::File::open(&path).await?;
            let up = payload::Upload::bind().await?;
            let mut body = json!({ "filename": name, "open": false });
            if let Ok(m) = meta.modified() {
                if let Ok(d) = m.duration_since(std::time::UNIX_EPOCH) {
                    body["lastModified"] = json!(d.as_millis() as i64);
                }
            }
            let pkt = Packet::new("kdeconnect.share.request", body).with_payload(size, up.port);
            anyhow::ensure!(core.send(&id, pkt), "device not connected");
            let mut last = 0u64;
            up.serve(&core.tls, ip, &cert, &mut f, size, |n| {
                if n - last > 64 * 1024 {
                    last = n;
                    update_transfer(&core, idx, |t| t.done = n);
                }
            })
            .await?;
            Ok(())
        }
        .await;
        update_transfer(&core, idx, |t| {
            t.finished = true;
            match &result {
                Ok(()) => t.done = t.total,
                Err(e) => t.error = Some(e.to_string()),
            }
        });
        match result {
            Ok(()) => core.toast("File sent", name),
            Err(e) => {
                warn!("sending {name}: {e:#}");
                core.toast("Send failed", name);
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filenames_are_sanitized() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\..\\x.txt"), "x.txt");
        assert_eq!(sanitize_filename(".bashrc"), "bashrc");
        assert_eq!(sanitize_filename(""), "received_file");
        assert_eq!(sanitize_filename("a\u{0}b\nc.jpg"), "abc.jpg");
    }

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join(format!("cc-share-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "x").unwrap();
        assert_eq!(unique_path(&dir, "a.txt"), dir.join("a (1).txt"));
        assert_eq!(unique_path(&dir, "b"), dir.join("b"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
