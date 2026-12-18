//! Our identity packet and parsing of peers' identity packets.

use crate::config::valid_device_id;
use crate::proto::packet::Packet;
use serde_json::json;

pub const PROTOCOL_VERSION: i64 = 8;
pub const IDENTITY: &str = "kdeconnect.identity";

/// Packet types we accept from the phone.
pub const INCOMING: &[&str] = &[
    "kdeconnect.ping",
    "kdeconnect.battery",
    "kdeconnect.notification",
    "kdeconnect.clipboard",
    "kdeconnect.clipboard.connect",
    "kdeconnect.share.request",
    "kdeconnect.mpris",
    "kdeconnect.sms.messages",
    "kdeconnect.findmyphone.request",
    "kdeconnect.notification.request",
];

/// Packet types we send to the phone.
pub const OUTGOING: &[&str] = &[
    "kdeconnect.ping",
    "kdeconnect.battery.request",
    "kdeconnect.notification",
    "kdeconnect.notification.request",
    "kdeconnect.notification.reply",
    "kdeconnect.notification.action",
    "kdeconnect.clipboard",
    "kdeconnect.clipboard.connect",
    "kdeconnect.share.request",
    "kdeconnect.mpris.request",
    "kdeconnect.mousepad.request",
    "kdeconnect.sms.request",
    "kdeconnect.sms.request_conversations",
    "kdeconnect.sms.request_conversation",
    "kdeconnect.findmyphone.request",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    pub device_id: String,
    pub device_name: String,
    pub device_type: String,
    pub protocol_version: i64,
    pub tcp_port: Option<u16>,
    pub incoming: Vec<String>,
    pub outgoing: Vec<String>,
}

impl Identity {
    /// `battery`: we have a battery to report (adds the battery capabilities).
    pub fn ours(id: &str, name: &str, dtype: &str, tcp_port: u16, battery: bool) -> Self {
        let mut incoming: Vec<String> = INCOMING.iter().map(|s| s.to_string()).collect();
        let mut outgoing: Vec<String> = OUTGOING.iter().map(|s| s.to_string()).collect();
        if battery {
            incoming.push("kdeconnect.battery.request".into());
            outgoing.push("kdeconnect.battery".into());
        }
        Identity {
            device_id: id.into(),
            device_name: name.into(),
            device_type: dtype.into(),
            protocol_version: PROTOCOL_VERSION,
            tcp_port: Some(tcp_port),
            incoming,
            outgoing,
        }
    }

    pub fn to_packet(&self) -> Packet {
        let mut body = json!({
            "deviceId": self.device_id,
            "deviceName": self.device_name,
            "deviceType": self.device_type,
            "protocolVersion": self.protocol_version,
            "incomingCapabilities": self.incoming,
            "outgoingCapabilities": self.outgoing,
        });
        if let Some(p) = self.tcp_port {
            body["tcpPort"] = json!(p);
        }
        Packet::new(IDENTITY, body)
    }

    pub fn from_packet(p: &Packet) -> anyhow::Result<Self> {
        anyhow::ensure!(p.kind == IDENTITY, "expected identity packet, got {}", p.kind);
        let device_id = p.string("deviceId");
        anyhow::ensure!(valid_device_id(&device_id), "invalid deviceId {device_id:?}");
        let list = |k: &str| -> Vec<String> {
            p.body
                .get(k)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                .unwrap_or_default()
        };
        let name: String = p.string("deviceName").chars().filter(|c| !c.is_control()).take(64).collect();
        Ok(Identity {
            device_name: if name.is_empty() { "Unnamed".into() } else { name },
            device_id,
            device_type: p.str("deviceType").unwrap_or("phone").to_string(),
            protocol_version: p.i64("protocolVersion").unwrap_or(7),
            tcp_port: p.i64("tcpPort").and_then(|n| u16::try_from(n).ok()),
            incoming: list("incomingCapabilities"),
            outgoing: list("outgoingCapabilities"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_roundtrip() {
        let id = Identity::ours(&"a".repeat(32), "Card", "laptop", 1716, false);
        let back = Identity::from_packet(&Packet::parse(&id.to_line_trimmed()).unwrap()).unwrap();
        assert_eq!(id, back);
    }

    #[test]
    fn rejects_bad_id() {
        let p = Packet::new(IDENTITY, json!({"deviceId": "../x"}));
        assert!(Identity::from_packet(&p).is_err());
    }

    impl Identity {
        fn to_line_trimmed(&self) -> Vec<u8> {
            let mut l = self.to_packet().to_line();
            l.pop();
            l
        }
    }
}
