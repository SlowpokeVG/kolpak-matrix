// PoC: take the PickledAccount JSON read out of the wasm IndexedDB store and make it the
// account of a native SQLite store; check the native OlmMachine has the same identity keys.
use std::sync::Arc;

use matrix_sdk_crypto::olm::{Account, PickledAccount};
use matrix_sdk_crypto::store::types::PendingChanges;
use matrix_sdk_crypto::store::CryptoStore;
use matrix_sdk_crypto::OlmMachine;
use matrix_sdk_sqlite::SqliteCryptoStore;

#[tokio::main]
async fn main() {
    let path = std::env::args().nth(1).expect("account.json");
    let json = std::fs::read_to_string(path).unwrap();
    let pickle: PickledAccount = serde_json::from_str(&json).expect("PickledAccount from wasm JSON");
    let user = pickle.user_id.clone();
    let device = pickle.device_id.clone();
    let account = Account::from_pickle(pickle).unwrap();
    let before = account.identity_keys();

    let dir = std::env::temp_dir().join("adopt-poc");
    let _ = std::fs::remove_dir_all(&dir);
    let store = SqliteCryptoStore::open(&dir, None).await.unwrap();
    store.save_pending_changes(PendingChanges { account: Some(account) }).await.unwrap();
    drop(store);

    let store = SqliteCryptoStore::open(&dir, None).await.unwrap();
    let machine = OlmMachine::with_store(&user, &device, Arc::new(store), None).await.unwrap();
    let after = machine.identity_keys();
    println!("wasm-store account   ed25519={} curve25519={}", before.ed25519.to_base64(), before.curve25519.to_base64());
    println!("native OlmMachine     ed25519={} curve25519={}", after.ed25519.to_base64(), after.curve25519.to_base64());
    println!("same identity: {}", before.ed25519 == after.ed25519 && before.curve25519 == after.curve25519);
    let _ = std::fs::remove_dir_all(&dir);
}
