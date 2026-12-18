use crate::core::Core;
use crate::proto::packet::Packet;
use std::sync::Arc;

/// Make the phone ring.
pub fn ring() -> Packet {
    Packet::empty("kdeconnect.findmyphone.request")
}

/// The phone wants to find us: alarm sound + flashing screen until a key is
/// pressed (see `crate::alarm`).
pub fn handle(core: &Arc<Core>, id: &str, _p: &Packet) {
    core.find_me(core.device_name(id));
}
