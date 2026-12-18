use super::clean;
use crate::core::Core;
use crate::proto::packet::Packet;
use crate::state::Notification;
use serde_json::json;
use std::sync::Arc;

const MAX_KEPT: usize = 100;

pub fn request_all() -> Packet {
    Packet::new("kdeconnect.notification.request", json!({ "request": true }))
}

pub fn dismiss(id: &str) -> Packet {
    Packet::new("kdeconnect.notification.request", json!({ "cancel": id }))
}

pub fn reply(reply_id: &str, message: &str) -> Packet {
    Packet::new("kdeconnect.notification.reply", json!({ "requestReplyId": reply_id, "message": message }))
}

pub fn action(key: &str, action: &str) -> Packet {
    Packet::new("kdeconnect.notification.action", json!({ "key": key, "action": action }))
}

pub fn handle(core: &Arc<Core>, dev: &str, p: &Packet) {
    let id = p.string("id");
    if id.is_empty() {
        return;
    }
    if p.bool("isCancel") {
        core.with_device(dev, |d| d.notifications.retain(|n| n.id != id));
        return;
    }
    let n = Notification {
        id: id.clone(),
        app: clean(p.str("appName").unwrap_or(""), 40),
        title: clean(p.str("title").unwrap_or(""), 200),
        text: clean(p.str("text").or(p.str("ticker")).unwrap_or(""), 2000),
        time: p.i64("time").unwrap_or_else(crate::proto::packet::now_ms),
        dismissable: p.body.get("isClearable").is_none() || p.bool("isClearable"),
        reply_id: p.str("requestReplyId").filter(|s| !s.is_empty()).map(String::from),
        actions: p
            .body
            .get("actions")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|s| s.as_str().map(|s| clean(s, 40))).collect())
            .unwrap_or_default(),
    };
    let silent = p.bool("silent");
    let (title, body) = (
        if n.title.is_empty() { n.app.clone() } else { format!("{}: {}", n.app, n.title) },
        n.text.clone(),
    );
    // Updates to an existing notification (progress bars etc.) only toast when the text changed.
    let fresh = core.with_device(dev, |d| {
        let old = d.notifications.iter().position(|x| x.id == n.id).map(|i| d.notifications.remove(i));
        let fresh = old.is_none_or(|o| o.title != n.title || o.text != n.text);
        d.notifications.insert(0, n);
        d.notifications.truncate(MAX_KEPT);
        fresh
    });
    if !silent && fresh == Some(true) {
        core.toast(title, body);
    }
}
