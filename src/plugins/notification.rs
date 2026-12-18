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

// ------------------------------------------------- notifications we send
//
// Local apps post these through the notify socket (`crate::notify`); they are
// shown as a toast here and forwarded to paired devices as
// kdeconnect.notification packets. A peer dismissing one cancels it everywhere.

const MAX_POSTED: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct Posted {
    pub app: String,
    pub id: String,
    pub title: String,
    pub body: String,
    pub time: i64,
    pub forward: bool,
}

impl Posted {
    /// The id peers know it by.
    pub fn peer_id(&self) -> String {
        format!("cardconnect-{}-{}", self.app, self.id)
    }

    pub fn packet(&self) -> Packet {
        let ticker = if self.title.is_empty() { self.body.clone() } else { format!("{}: {}", self.title, self.body) };
        Packet::new(
            "kdeconnect.notification",
            json!({
                "id": self.peer_id(),
                "appName": self.app,
                "title": self.title,
                "text": self.body,
                "ticker": ticker,
                "isClearable": true,
                "time": self.time.to_string(),
                "silent": false,
            }),
        )
    }

    pub fn cancel_packet(&self) -> Packet {
        Packet::new("kdeconnect.notification", json!({ "id": self.peer_id(), "isCancel": true }))
    }
}

/// What a local app asks for (one line on the notify socket, minus "op").
#[derive(Debug, Clone, serde::Deserialize, Default)]
#[serde(default)]
pub struct PostRequest {
    pub app: String,
    pub id: Option<String>,
    pub title: String,
    pub body: String,
    pub urgent: bool,
    /// Show it on our screen (default true).
    pub toast: Option<bool>,
    /// Send it to paired devices (default true).
    pub forward: Option<bool>,
}

fn clean_id(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(64).collect()
}

fn clean_app(s: &str) -> String {
    let a = clean(s, 32);
    if a.is_empty() { "app".into() } else { a }
}

/// Post (or update, same app + id) a notification. Returns its id.
pub fn post(core: &Arc<Core>, r: PostRequest) -> Result<String, String> {
    let title = clean(&r.title, 128);
    let body = clean(&r.body, 1024);
    if title.is_empty() && body.is_empty() {
        return Err("title or body required".into());
    }
    let app = clean_app(&r.app);
    let id = match r.id.as_deref().map(clean_id) {
        Some(id) if !id.is_empty() => id,
        Some(_) => return Err("bad id (use letters, digits, - _ .)".into()),
        None => uuid::Uuid::new_v4().simple().to_string()[..12].to_string(),
    };
    let n = Posted {
        app,
        id: id.clone(),
        title,
        body,
        time: crate::proto::packet::now_ms(),
        forward: r.forward.unwrap_or(true),
    };
    if r.toast.unwrap_or(true) {
        let head = if n.title.is_empty() { n.app.clone() } else { format!("{}: {}", n.app, n.title) };
        if r.urgent { core.urgent(head, n.body.clone()) } else { core.toast(head, n.body.clone()) }
    }
    if n.forward {
        core.broadcast(&n.packet());
    }
    let dropped = {
        let mut posted = core.posted.lock().unwrap();
        posted.retain(|p| !(p.app == n.app && p.id == n.id));
        posted.insert(0, n);
        let keep = posted.len().min(MAX_POSTED);
        posted.split_off(keep)
    };
    for old in dropped.iter().filter(|p| p.forward) {
        core.broadcast(&old.cancel_packet());
    }
    Ok(id)
}

/// Withdraw a posted notification. False if there was none.
pub fn cancel(core: &Arc<Core>, app: &str, id: &str) -> bool {
    let (app, id) = (clean_app(app), clean_id(id));
    let gone = {
        let mut posted = core.posted.lock().unwrap();
        let i = posted.iter().position(|p| p.app == app && p.id == id);
        i.map(|i| posted.remove(i))
    };
    match gone {
        Some(p) => {
            if p.forward {
                core.broadcast(&p.cancel_packet());
            }
            true
        }
        None => false,
    }
}

/// Send everything we have posted to one device (it just connected or asked).
pub fn send_posted(core: &Arc<Core>, dev: &str) {
    let posted: Vec<Posted> = core.posted.lock().unwrap().iter().filter(|p| p.forward).cloned().collect();
    for p in posted.iter().rev() {
        core.send(dev, p.packet());
    }
}

/// kdeconnect.notification.request from a peer, about *our* notifications.
pub fn handle_request(core: &Arc<Core>, dev: &str, p: &Packet) {
    if p.bool("request") {
        send_posted(core, dev);
    }
    if let Some(c) = p.str("cancel") {
        let gone = {
            let mut posted = core.posted.lock().unwrap();
            let i = posted.iter().position(|n| n.peer_id() == c);
            i.map(|i| posted.remove(i))
        };
        // Dismissed on one device: take it off the others too.
        if let Some(n) = gone {
            core.broadcast(&n.cancel_packet());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posted_packets() {
        let n = Posted {
            app: "Timer".into(),
            id: "tea".into(),
            title: "Tea".into(),
            body: "Steeped".into(),
            time: 5,
            forward: true,
        };
        let p = n.packet();
        assert_eq!(p.kind, "kdeconnect.notification");
        assert_eq!(p.str("id"), Some("cardconnect-Timer-tea"));
        assert_eq!(p.str("appName"), Some("Timer"));
        assert_eq!(p.str("ticker"), Some("Tea: Steeped"));
        assert!(p.bool("isClearable"));
        let c = n.cancel_packet();
        assert!(c.bool("isCancel"));
        assert_eq!(c.str("id"), Some("cardconnect-Timer-tea"));
    }

    #[test]
    fn ids_and_apps_are_cleaned() {
        assert_eq!(clean_id("a b/../c"), "ab..c");
        assert_eq!(clean_id(&"x".repeat(100)).len(), 64);
        assert_eq!(clean_app(""), "app");
        let r: PostRequest = serde_json::from_str(r#"{"app":"T","title":"x","forward":false}"#).unwrap();
        assert_eq!(r.forward, Some(false));
        assert_eq!(r.toast, None);
    }
}
