//! Pairing packets and the short verification key both sides display.

use super::packet::Packet;
use super::tls::cert_public_key;
use serde_json::json;
use sha2::{Digest, Sha256};

pub const PAIR: &str = "kdeconnect.pair";

pub fn now_secs() -> i64 {
    super::packet::now_ms() / 1000
}

pub fn request(timestamp: i64) -> Packet {
    Packet::new(PAIR, json!({ "pair": true, "timestamp": timestamp }))
}

pub fn accept() -> Packet {
    Packet::new(PAIR, json!({ "pair": true }))
}

pub fn reject() -> Packet {
    Packet::new(PAIR, json!({ "pair": false }))
}

/// 8 upper-case hex chars of SHA-256(max(pkA,pkB) || min(pkA,pkB) [|| timestamp]),
/// matching KDE Connect's Device::verificationKey().
pub fn verification_key(our_cert: &[u8], their_cert: &[u8], protocol: i64, timestamp: i64) -> String {
    let (Some(mut a), Some(mut b)) = (cert_public_key(our_cert), cert_public_key(their_cert)) else {
        return "????????".into();
    };
    if a < b {
        std::mem::swap(&mut a, &mut b);
    }
    let mut h = Sha256::new();
    h.update(&a);
    h.update(&b);
    if protocol >= 8 {
        h.update(timestamp.to_string().as_bytes());
    }
    hex::encode(h.finalize())[..8].to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::CertificateDer;

    fn cert(id: &str) -> Vec<u8> {
        let (pem, _) = crate::config::generate_cert(id).unwrap();
        CertificateDer::from_pem_slice(pem.as_bytes()).unwrap().to_vec()
    }

    #[test]
    fn key_is_symmetric_and_timestamped() {
        let (a, b) = (cert(&"a".repeat(32)), cert(&"b".repeat(32)));
        let k1 = verification_key(&a, &b, 8, 1000);
        assert_eq!(k1, verification_key(&b, &a, 8, 1000));
        assert_eq!(k1.len(), 8);
        assert_ne!(k1, verification_key(&a, &b, 8, 1001));
        assert_eq!(verification_key(&a, &b, 7, 1), verification_key(&a, &b, 7, 2));
    }
}
