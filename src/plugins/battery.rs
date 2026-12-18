use crate::core::Core;
use crate::proto::packet::Packet;
use serde_json::json;
use std::sync::Arc;

pub fn request() -> Packet {
    Packet::new("kdeconnect.battery.request", json!({ "request": true }))
}

pub fn handle(core: &Arc<Core>, id: &str, p: &Packet) {
    let charge = p.i64("currentCharge").unwrap_or(-1);
    let charging = p.bool("isCharging");
    core.with_device(id, |d| d.battery = (charge >= 0).then_some((charge.min(100), charging)));
    if p.i64("thresholdEvent") == Some(1) {
        core.toast(core.device_name(id), format!("Battery low: {charge}%"));
    }
}
