//! KDE Connect network packets: newline-delimited JSON objects.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

pub const MAX_PACKET_LEN: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Packet {
    #[serde(deserialize_with = "lenient_i64", default)]
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub body: Value,
    #[serde(
        rename = "payloadSize",
        skip_serializing_if = "Option::is_none",
        default,
        deserialize_with = "lenient_opt_i64"
    )]
    pub payload_size: Option<i64>,
    #[serde(rename = "payloadTransferInfo", skip_serializing_if = "Option::is_none", default)]
    pub payload_transfer_info: Option<Value>,
}

/// Some implementations send ids as strings; accept both.
fn lenient_i64<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(value_to_i64(&Value::deserialize(d)?).unwrap_or(0))
}

fn lenient_opt_i64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Ok(value_to_i64(&Value::deserialize(d)?))
}

fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl Packet {
    pub fn new(kind: impl Into<String>, body: Value) -> Self {
        Packet { id: now_ms(), kind: kind.into(), body, payload_size: None, payload_transfer_info: None }
    }

    pub fn empty(kind: impl Into<String>) -> Self {
        Self::new(kind, json!({}))
    }

    pub fn with_payload(mut self, size: i64, port: u16) -> Self {
        self.payload_size = Some(size);
        self.payload_transfer_info = Some(json!({ "port": port }));
        self
    }

    pub fn payload_port(&self) -> Option<u16> {
        self.payload_transfer_info.as_ref()?.get("port").and_then(value_to_i64).and_then(|p| u16::try_from(p).ok())
    }

    pub fn to_line(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec(self).expect("packet serializes");
        v.push(b'\n');
        v
    }

    pub fn parse(line: &[u8]) -> anyhow::Result<Self> {
        Ok(serde_json::from_slice(line)?)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.body.get(key)?.as_str()
    }

    pub fn string(&self, key: &str) -> String {
        self.str(key).unwrap_or_default().to_string()
    }

    pub fn bool(&self, key: &str) -> bool {
        match self.body.get(key) {
            Some(Value::Bool(b)) => *b,
            Some(Value::String(s)) => s == "true",
            Some(v) => value_to_i64(v).is_some_and(|n| n != 0),
            None => false,
        }
    }

    pub fn i64(&self, key: &str) -> Option<i64> {
        value_to_i64(self.body.get(key)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_android_identity() {
        let line = br#"{"id":1700000000000,"type":"kdeconnect.identity","body":{"deviceId":"a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4","deviceName":"Pixel","protocolVersion":8,"deviceType":"phone","incomingCapabilities":["kdeconnect.ping"],"outgoingCapabilities":["kdeconnect.ping"],"tcpPort":1716}}"#;
        let p = Packet::parse(line).unwrap();
        assert_eq!(p.kind, "kdeconnect.identity");
        assert_eq!(p.str("deviceName"), Some("Pixel"));
        assert_eq!(p.i64("tcpPort"), Some(1716));
    }

    #[test]
    fn accepts_string_id_and_payload() {
        let line = br#"{"id":"42","type":"kdeconnect.share.request","body":{"filename":"a.txt"},"payloadSize":"10","payloadTransferInfo":{"port":1739}}"#;
        let p = Packet::parse(line).unwrap();
        assert_eq!(p.id, 42);
        assert_eq!(p.payload_size, Some(10));
        assert_eq!(p.payload_port(), Some(1739));
    }

    #[test]
    fn roundtrip_line() {
        let p = Packet::new("kdeconnect.ping", json!({"message":"hi"})).with_payload(5, 1740);
        let line = p.to_line();
        assert_eq!(*line.last().unwrap(), b'\n');
        let q = Packet::parse(&line[..line.len() - 1]).unwrap();
        assert_eq!(p, q);
    }
}
