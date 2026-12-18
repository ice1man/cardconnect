use crate::core::Core;
use crate::proto::packet::{now_ms, Packet};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const MAX_LEN: usize = 256 * 1024;

pub fn set_local(core: &Core, text: String, ts: i64) {
    core.clipboard_ts.store(ts.max(0) as u64, Ordering::Relaxed);
    core.state.lock().unwrap().clipboard = text;
    core.changed();
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let content: String = p.string("content").chars().take(MAX_LEN).collect();
    if p.kind == "kdeconnect.clipboard.connect" {
        // Only take the phone's clipboard on connect if it is newer than ours.
        let ts = p.i64("timestamp").unwrap_or(0);
        if ts == 0 || ts as u64 <= core.clipboard_ts.load(Ordering::Relaxed) {
            return;
        }
        set_local(core, content, ts);
    } else {
        set_local(core, content.clone(), now_ms());
        let preview: String = super::clean(&content, 60);
        core.toast(format!("Clipboard from {}", core.device_name(id)), preview);
    }
}

pub fn on_connected(core: &Arc<Core>, id: &str) {
    let text = core.state.lock().unwrap().clipboard.clone();
    let ts = core.clipboard_ts.load(Ordering::Relaxed);
    if !text.is_empty() && ts > 0 {
        core.send(id, Packet::new("kdeconnect.clipboard.connect", json!({ "content": text, "timestamp": ts })));
    }
}

/// Send `text` (or our current clipboard) to the phone's clipboard.
pub fn send(core: &Arc<Core>, id: &str, text: Option<String>) -> bool {
    let text = match text {
        Some(t) => {
            set_local(core, t.clone(), now_ms());
            t
        }
        None => core.state.lock().unwrap().clipboard.clone(),
    };
    core.send(id, Packet::new("kdeconnect.clipboard", json!({ "content": text })))
}
