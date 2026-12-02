// PoC: create a wasm OlmMachine on an unencrypted IndexedDB store (as Kolpak does), then read
// the store back with the plain IndexedDB API and decode the values.
require('fake-indexeddb/auto');
const fs = require('fs');
const W = require('@matrix-org/matrix-sdk-crypto-wasm');

const idbAll = (db, store) => new Promise((resolve, reject) => {
  const tx = db.transaction(store, 'readonly');
  const os = tx.objectStore(store);
  const keysReq = os.getAllKeys();
  const valsReq = os.getAll();
  tx.oncomplete = () => resolve(keysReq.result.map((k, i) => [k, valsReq.result[i]]));
  tx.onerror = () => reject(tx.error);
});

const decode = (v) => {
  if (typeof v === 'string') {
    try { return JSON.parse(Buffer.from(v, 'base64').toString('utf8')); } catch { return v; }
  }
  return v;
};

(async () => {
  await W.initAsync();
  const user = new W.UserId('@alice:example.org');
  const device = new W.DeviceId('KOLPAKDEV');
  const prefix = 'sync@alice:example.org';
  const m = await W.OlmMachine.initialize(user, device, prefix, undefined);
  const ik = m.identityKeys;
  const wasmKeys = { ed25519: ik.ed25519.toBase64(), curve25519: ik.curve25519.toBase64() };
  // generate one-time keys and mark the upload as done so the account has real state
  const reqs = await m.outgoingRequests();
  // import one room key so inbound_group_sessions3 has data
  const sender = new W.PkDecryption ? null : null;
  m.close();

  const db = await new Promise((res, rej) => {
    const r = indexedDB.open(`${prefix}::matrix-sdk-crypto`);
    r.onsuccess = () => res(r.result);
    r.onerror = () => rej(r.error);
  });
  const names = Array.from(db.objectStoreNames);
  const core = await idbAll(db, 'core');
  const out = { dbVersion: db.version, objectStores: names, wasmKeys, outgoingRequestTypes: reqs.map((r) => r.type) };
  for (const [k, v] of core) {
    const d = decode(v);
    out[`core:${k}`] = k === 'account' ? { valueKind: typeof v, decodedTopLevelKeys: Object.keys(d), user_id: d.user_id, device_id: d.device_id, shared: d.shared, pickleKeys: Object.keys(d.pickle || {}) } : typeof d;
    if (k === 'account') fs.writeFileSync('account.json', JSON.stringify(d));
  }
  const devices = await idbAll(db, 'devices');
  out.devices = devices.map(([k, v]) => ({ key: k, valueKind: typeof v, decodedKeys: Object.keys(decode(v)) }));
  console.log(JSON.stringify(out, null, 2));
})().catch((e) => { console.error(e); process.exit(1); });
