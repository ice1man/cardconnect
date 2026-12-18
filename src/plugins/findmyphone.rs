use crate::core::Core;
use crate::proto::packet::Packet;
use std::sync::Arc;

/// Make the phone ring.
pub fn ring() -> Packet {
    Packet::empty("kdeconnect.findmyphone.request")
}

/// The phone wants to find us: show an urgent toast and run the optional ring command.
pub fn handle(core: &Arc<Core>, id: &str, _p: &Packet) {
    core.urgent("Find my device", format!("{} is looking for this device", core.device_name(id)));
    let cmd = core.store.config.ring_command.clone();
    if !cmd.is_empty() {
        tokio::spawn(async move {
            let _ = tokio::process::Command::new("sh").arg("-c").arg(cmd).status().await;
        });
    }
}
