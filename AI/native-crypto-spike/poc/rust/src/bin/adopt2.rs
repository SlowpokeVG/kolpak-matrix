// PoC: rebuild a native SQLite store from the pieces read out of a wasm IndexedDB store:
// account, Olm session, Megolm sessions, private cross-signing identity, backup key, tracked users.
use std::sync::Arc;

use matrix_sdk_crypto::olm::{
    Account, InboundGroupSession, PickledAccount, PickledCrossSigningIdentity,
    PickledInboundGroupSession, PickledSession, PrivateCrossSigningIdentity, Session,
};
use matrix_sdk_crypto::store::types::{BackupDecryptionKey, Changes, PendingChanges};
use matrix_sdk_crypto::store::CryptoStore;
use matrix_sdk_crypto::{DeviceData, OlmMachine};
use matrix_sdk_crypto::store::types::DeviceChanges;
use matrix_sdk_sqlite::SqliteCryptoStore;
use ruma::{OwnedUserId, RoomId};
use serde_json::Value;

#[tokio::main]
async fn main() {
    let d: Value = serde_json::from_str(&std::fs::read_to_string(std::env::args().nth(1).unwrap()).unwrap()).unwrap();
    let exp = &d["expected"];

    let pickle: PickledAccount = serde_json::from_value(d["account"].clone()).unwrap();
    let (user, device) = (pickle.user_id.clone(), pickle.device_id.clone());
    let account = Account::from_pickle(pickle).unwrap();
    let our_keys = account.device_keys();

    let sessions: Vec<Session> = d["sessions"].as_array().unwrap().iter()
        .map(|s| Session::from_pickle(our_keys.clone(), serde_json::from_value::<PickledSession>(s["pickle"].clone()).unwrap()).unwrap())
        .collect();
    let inbound: Vec<InboundGroupSession> = d["inbound"].as_array().unwrap().iter()
        .map(|s| InboundGroupSession::from_pickle(serde_json::from_value::<PickledInboundGroupSession>(s["pickle"].clone()).unwrap()).unwrap())
        .collect();
    let identity = PrivateCrossSigningIdentity::from_pickle(
        serde_json::from_value::<PickledCrossSigningIdentity>(d["private_identity"].clone()).unwrap()).unwrap();
    let backup_key: BackupDecryptionKey = serde_json::from_value(d["backup_keys"]["recovery_key_v1"].clone()).unwrap();
    let backup_version = d["backup_keys"]["backup_version_v1"].as_str().unwrap().to_owned();
    let tracked: Vec<OwnedUserId> = d["tracked_users"].as_array().unwrap().iter().map(|t| t["key"].as_str().unwrap().try_into().unwrap()).collect();
    let devices: Vec<DeviceData> = d["devices"].as_array().unwrap().iter().map(|x| serde_json::from_value(x["data"].clone()).unwrap()).collect();
    let probe: Vec<(String, String)> = inbound.iter().map(|s| (s.room_id().to_string(), s.session_id().to_owned())).collect();

    let dir = std::env::temp_dir().join("adopt2-poc");
    let _ = std::fs::remove_dir_all(&dir);
    let store = SqliteCryptoStore::open(&dir, None).await.unwrap();
    store.save_pending_changes(PendingChanges { account: Some(account) }).await.unwrap();
    store.save_changes(Changes {
        sessions,
        inbound_group_sessions: inbound,
        private_identity: Some(identity),
        backup_decryption_key: Some(backup_key),
        backup_version: Some(backup_version),
        devices: DeviceChanges { new: devices, ..Default::default() },
        ..Default::default()
    }).await.unwrap();
    let t: Vec<(&ruma::UserId, bool)> = tracked.iter().map(|u| (u.as_ref(), true)).collect();
    store.save_tracked_users(&t).await.unwrap();
    drop(store);

    let store = Arc::new(SqliteCryptoStore::open(&dir, None).await.unwrap());
    let machine = OlmMachine::with_store(&user, &device, store.clone(), None).await.unwrap();
    let k = machine.identity_keys();
    let cs = machine.cross_signing_status().await;
    let bk = machine.store().load_backup_keys().await.unwrap();
    let olm = store.get_sessions(exp["aliceCurve"].as_str().unwrap()).await.unwrap().map(|v| v.len()).unwrap_or(0);
    let mut megolm = 0;
    for (room, sid) in &probe {
        let room: &RoomId = room.as_str().try_into().unwrap();
        if store.get_inbound_group_session(room, sid).await.unwrap().is_some() { megolm += 1; }
    }
    let tracked_now = machine.tracked_users().await.unwrap().len();
    println!("identity keys equal: {}", k.ed25519.to_base64() == exp["ed25519"].as_str().unwrap() && k.curve25519.to_base64() == exp["curve25519"].as_str().unwrap());
    println!("cross-signing private keys present: master={} self={} user={}", cs.has_master, cs.has_self_signing, cs.has_user_signing);
    println!("backup key public part equal: {} (version {:?})", bk.decryption_key.as_ref().map(|k| k.megolm_v1_public_key().to_base64()).as_deref() == exp["backupPublicKey"].as_str(), bk.backup_version);
    println!("olm sessions with alice: {olm}; megolm sessions found: {megolm}/{}; tracked users: {tracked_now}", probe.len());
    let _ = std::fs::remove_dir_all(&dir);
}
