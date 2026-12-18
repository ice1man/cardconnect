use crate::core::Core;
use crate::proto::packet::Packet;
use serde_json::json;
use std::sync::Arc;

pub fn packet(message: Option<String>) -> Packet {
    match message {
        Some(m) => Packet::new("kdeconnect.ping", json!({ "message": m })),
        None => Packet::empty("kdeconnect.ping"),
    }
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let msg = super::clean(p.str("message").unwrap_or("Ping!"), 200);
    core.toast(core.device_name(id), msg);
}
