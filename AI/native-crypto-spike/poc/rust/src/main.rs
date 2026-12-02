use std::sync::Arc;
use std::time::Instant;

use matrix_sdk_crypto::olm::ExportedRoomKey;
use matrix_sdk_crypto::OlmMachine;
use matrix_sdk_sqlite::SqliteCryptoStore;
use ruma::{device_id, user_id};
use serde_json::json;
use vodozemac::megolm::{GroupSession, InboundGroupSession, SessionConfig};
use vodozemac::{Curve25519SecretKey, Ed25519SecretKey};

fn make_keys(n: usize, rooms: usize) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(n);
    let senders: Vec<(String, String)> = (0..50)
        .map(|_| {
            let c = Curve25519SecretKey::new();
            let e = Ed25519SecretKey::new();
            (
                vodozemac::Curve25519PublicKey::from(&c).to_base64(),
                e.public_key().to_base64(),
            )
        })
        .collect();
    for i in 0..n {
        let outbound = GroupSession::new(SessionConfig::version_1());
        let mut inbound = InboundGroupSession::new(&outbound.session_key(), SessionConfig::version_1());
        let exported = inbound.export_at(0).unwrap();
        let (ck, ek) = &senders[i % senders.len()];
        let v = json!({
            "algorithm": "m.megolm.v1.aes-sha2",
            "room_id": format!("!room{}:example.org", i % rooms),
            "sender_key": ck,
            "session_id": outbound.session_id(),
            "session_key": exported.to_base64(),
            "sender_claimed_keys": {"ed25519": ek},
            "forwarding_curve25519_key_chain": [],
        });
        out.push(v);
    }
    out
}

async fn run(n: usize, passphrase: Option<&str>, batch: usize) {
    let dir = std::env::temp_dir().join(format!("keybench-{}-{}-{}", n, passphrase.is_some(), batch));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = SqliteCryptoStore::open(dir.join("c.sqlite3"), passphrase).await.unwrap();
    let machine = OlmMachine::with_store(user_id!("@a:example.org"), device_id!("DEV"), Arc::new(store), None)
        .await
        .unwrap();

    let t = Instant::now();
    let keys = make_keys(n, 300);
    let gen = t.elapsed();
    let batches: Vec<String> = keys.chunks(batch).map(|c| serde_json::to_string(c).unwrap()).collect();
    let json_mb = batches.iter().map(|b| b.len()).sum::<usize>() as f64 / 1e6;

    let t = Instant::now();
    let mut imported = 0;
    for b in &batches {
        let chunk: Vec<ExportedRoomKey> = serde_json::from_str(b).unwrap();
        let r = machine.store().import_exported_room_keys(chunk, |_, _| {}).await.unwrap();
        imported += r.imported_count;
    }
    let imp = t.elapsed();

    // re-import (all duplicates) to time the "already have it" path
    let t = Instant::now();
    for b in &batches {
        let chunk: Vec<ExportedRoomKey> = serde_json::from_str(b).unwrap();
        machine.store().import_exported_room_keys(chunk, |_, _| {}).await.unwrap();
    }
    let reimp = t.elapsed();

    let t = Instant::now();
    let exported = machine.store().export_room_keys(|_| true).await.unwrap();
    let exp = t.elapsed();

    let p = dir.join("c.sqlite3");
    let md = std::fs::metadata(&p).unwrap();
    let inner: Vec<String> = if md.is_dir() { std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() } else { vec![] };
    let size: u64 = if md.is_dir() { std::fs::read_dir(&p).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum() } else { md.len() };
    println!("path passed to SqliteCryptoStore::open: is_file={} is_dir={} contents={:?}", md.is_file(), md.is_dir(), inner);
    println!(
        "n={n} passphrase={} batch={batch}: gen {:.1}s, export JSON {:.1} MB, import {:.2}s ({imported} new), re-import {:.2}s, export {:.2}s ({}), db {:.1} MB",
        passphrase.is_some(),
        gen.as_secs_f64(),
        json_mb,
        imp.as_secs_f64(),
        reimp.as_secs_f64(),
        exp.as_secs_f64(),
        exported.len(),
        size as f64 / 1e6
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::main]
async fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(50_000);
    run(n, None, 2000).await;
    run(n, Some("passphrase"), 2000).await;
    run(n, Some("passphrase"), n).await;
}
