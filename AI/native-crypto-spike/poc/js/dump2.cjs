require('fake-indexeddb/auto');
const fs = require('fs');
const W = require('@matrix-org/matrix-sdk-crypto-wasm');

const idbAll = (db, store) => new Promise((resolve, reject) => {
  const tx = db.transaction(store, 'readonly');
  const os = tx.objectStore(store);
  const k = os.getAllKeys(); const v = os.getAll();
  tx.oncomplete = () => resolve(k.result.map((key, i) => [key, v.result[i]]));
  tx.onerror = () => reject(tx.error);
});
const b64json = (v) => JSON.parse(Buffer.from(v, 'base64').toString('utf8'));
const openDb = (name) => new Promise((res, rej) => { const r = indexedDB.open(name); r.onsuccess = () => res(r.result); r.onerror = () => rej(r.error); });

(async () => {
  await W.initAsync();
  const AU = new W.UserId('@alice:example.org'), AD = new W.DeviceId('ALICEDEV');
  const BU = new W.UserId('@bob:example.org'), BD = new W.DeviceId('BOBDEV');
  const alice = await W.OlmMachine.initialize(AU, AD, 'alice', undefined);
  const bob = await W.OlmMachine.initialize(BU, BD, 'sync@bob:example.org', undefined);

  // Alice's keys upload request carries her device keys and one-time keys.
  const up = (await alice.outgoingRequests()).find((r) => r.type === W.RequestType.KeysUpload);
  const upBody = JSON.parse(up.body);
  await alice.markRequestAsSent(up.id, up.type, JSON.stringify({ one_time_key_counts: { signed_curve25519: 50 } }));
  // Bob learns Alice's device and claims an OTK -> Olm session in Bob's store.
  await bob.updateTrackedUsers([new W.UserId('@alice:example.org')]);
  for (const r of await bob.outgoingRequests()) {
    if (r.type === W.RequestType.KeysQuery) await bob.markRequestAsSent(r.id, r.type, JSON.stringify({ device_keys: { '@alice:example.org': { ALICEDEV: upBody.device_keys } } }));
  }
  const claim = await bob.getMissingSessions([new W.UserId('@alice:example.org')]);
  const [otkId, otk] = Object.entries(upBody.one_time_keys)[0];
  await bob.markRequestAsSent(claim.id, claim.type, JSON.stringify({ one_time_keys: { '@alice:example.org': { ALICEDEV: { [otkId]: otk } } }, failures: {} }));

  // Room keys (an export), cross-signing (local bootstrap) and a backup key.
  const keys = fs.readFileSync('keys.json', 'utf8');
  const imp = await bob.importExportedRoomKeys(keys, () => {});
  await bob.bootstrapCrossSigning(true);
  const bk = W.BackupDecryptionKey.createRandomKey();
  await bob.saveBackupDecryptionKey(bk, '7');
  const status = await bob.crossSigningStatus();
  const expected = {
    ed25519: bob.identityKeys.ed25519.toBase64(), curve25519: bob.identityKeys.curve25519.toBase64(),
    importedRoomKeys: imp.importedCount, crossSigning: [status.hasMaster, status.hasSelfSigning, status.hasUserSigning],
    backupPublicKey: bk.megolmV1PublicKey.publicKeyBase64, aliceCurve: alice.identityKeys.curve25519.toBase64(),
  };
  bob.close(); alice.close();

  const db = await openDb('sync@bob:example.org::matrix-sdk-crypto');
  const dump = { expected };
  for (const [k, v] of await idbAll(db, 'core')) if (k === 'account' || k === 'private_identity') dump[k] = b64json(v);
  dump.backup_keys = Object.fromEntries((await idbAll(db, 'backup_keys')).map(([k, v]) => [k, typeof v === 'string' ? (() => { try { return b64json(v); } catch { return v; } })() : v]));
  dump.sessions = (await idbAll(db, 'session')).map(([k, v]) => ({ key: k, pickle: b64json(v) }));
  dump.inbound = (await idbAll(db, 'inbound_group_sessions3')).map(([k, v]) => ({ key: k, fields: Object.keys(v), pickle: b64json(v.pickled_session) }));
  dump.tracked_users = (await idbAll(db, 'tracked_users')).map(([k, v]) => ({ key: k, kind: typeof v }));
  dump.identities = (await idbAll(db, 'identities')).map(([k]) => k);
  dump.devices = (await idbAll(db, 'devices')).map(([k, v]) => ({ key: k, data: b64json(v) }));
  fs.writeFileSync('dump2.json', JSON.stringify(dump));
  console.log(JSON.stringify({ expected, sessions: dump.sessions.length, inbound: dump.inbound.length, inboundFields: dump.inbound[0]?.fields, inboundPickleKeys: Object.keys(dump.inbound[0]?.pickle || {}), backupKeyKinds: Object.fromEntries(Object.entries(dump.backup_keys).map(([k, v]) => [k, typeof v])), privateIdentityKeys: Object.keys(dump.private_identity || {}), tracked: dump.tracked_users, identities: dump.identities }, null, 1));
})().catch((e) => { console.error(e); process.exit(1); });
