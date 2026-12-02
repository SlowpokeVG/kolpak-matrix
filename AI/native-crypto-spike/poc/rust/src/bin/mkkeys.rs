use serde_json::json;
use vodozemac::megolm::{GroupSession, InboundGroupSession, SessionConfig};
use vodozemac::{Curve25519SecretKey, Ed25519SecretKey};
fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(3);
    let c = Curve25519SecretKey::new();
    let e = Ed25519SecretKey::new();
    let keys: Vec<_> = (0..n).map(|i| {
        let outbound = GroupSession::new(SessionConfig::version_1());
        let mut inbound = InboundGroupSession::new(&outbound.session_key(), SessionConfig::version_1());
        json!({
            "algorithm": "m.megolm.v1.aes-sha2",
            "room_id": format!("!room{i}:example.org"),
            "sender_key": vodozemac::Curve25519PublicKey::from(&c).to_base64(),
            "session_id": outbound.session_id(),
            "session_key": inbound.export_at(0).unwrap().to_base64(),
            "sender_claimed_keys": {"ed25519": e.public_key().to_base64()},
            "forwarding_curve25519_key_chain": [],
        })
    }).collect();
    println!("{}", serde_json::to_string(&keys).unwrap());
}
