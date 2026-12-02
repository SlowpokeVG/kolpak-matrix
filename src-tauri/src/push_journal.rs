//! Kolpak: a journal of what happened to each encrypted push, for the notification settings
//! (src/kolpak/notifications/PushJournalTile.tsx) and for the owner to paste into a bug report.
//!
//! `push_keys::decrypt_push` adds one attempt per call: the push itself (attempt 0) and each
//! native retry the plugin's `UnifiedPushNotifier` makes later (1, 2, …), with the steps it
//! took (the copy of the app's keys, the notification device, any later step), how each went
//! and how long it took. The plugin adds notes: that it waits for the network, or why it
//! stopped retrying (the notification went away, all retries used). Nothing secret and no
//! message text: the end of the event id, step names, timings and errors.
//!
//! The last `MAX_ENTRIES` pushes sit in `push-journal.json` next to `status.json` in the
//! account's folder of the key copy, written whole to a temporary file and renamed into place.

use std::fmt;
use std::future::Future;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(crate) const JOURNAL_FILE: &str = "push-journal.json";
/// Pushes kept.
pub(crate) const MAX_ENTRIES: usize = 50;
/// Attempts kept per push (the plugin retries at most five times, the network may add one).
const MAX_ATTEMPTS: usize = 12;
const MAX_NOTES: usize = 8;
/// An error longer than this is cut (they are causes chained with ": ").
const MAX_ERROR_CHARS: usize = 400;
/// Enough of the event id to tell pushes apart.
const EVENT_SUFFIX_CHARS: usize = 8;

/// Steps of an attempt. Another step is another name: `log.run("backup", step).await`.
pub(crate) const STEP_COPY: &str = "copy";
pub(crate) const STEP_DEVICE: &str = "device";
pub(crate) const STEP_BACKUP: &str = "backup";

/// Some step decrypted the event.
pub(crate) const OUTCOME_DECRYPTED: &str = "decrypted";
/// Not decrypted so far; the plugin may still retry.
pub(crate) const OUTCOME_FAILED: &str = "failed";
/// The plugin stopped retrying (its note says why).
pub(crate) const OUTCOME_ABANDONED: &str = "abandoned";

/// Why a step failed, as far as trying again goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureKind {
    /// No answer from the homeserver (offline, DNS, connect, TLS, a dropped connection, a
    /// timeout) or "later" (429, 5xx): worth trying again once the phone is online.
    Network,
    /// Everything answered, but there is no key for the event (yet).
    MissingKey,
    /// Anything else: no notification device, a refused token, a broken event.
    Other,
}

impl FailureKind {
    /// As the journal and the plugin (`PushPayloadDecryptor.parseReply`) spell it.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            FailureKind::Network => "network",
            FailureKind::MissingKey => "missing_key",
            FailureKind::Other => "other",
        }
    }

    /// Which kind says the most about what to do next: a network failure (try again when
    /// online), then a missing key (try again later), then anything else.
    fn weight(self) -> u8 {
        match self {
            FailureKind::Network => 2,
            FailureKind::MissingKey => 1,
            FailureKind::Other => 0,
        }
    }

    /// The kind of an attempt whose steps failed with these kinds.
    pub(crate) fn of_all(kinds: impl IntoIterator<Item = FailureKind>) -> FailureKind {
        kinds
            .into_iter()
            .max_by_key(|kind| kind.weight())
            .unwrap_or(FailureKind::Other)
    }
}

/// A failed step: what kind of failure and the message (causes included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) kind: FailureKind,
    pub(crate) message: String,
}

impl Failure {
    pub(crate) fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn network(message: impl Into<String>) -> Self {
        Self::new(FailureKind::Network, message)
    }

    pub(crate) fn missing_key(message: impl Into<String>) -> Self {
        Self::new(FailureKind::MissingKey, message)
    }

    pub(crate) fn other(message: impl Into<String>) -> Self {
        Self::new(FailureKind::Other, message)
    }

    /// The same failure, saying where it happened ("sync: …").
    pub(crate) fn context(self, place: &str) -> Self {
        Self {
            kind: self.kind,
            message: format!("{place}: {}", self.message),
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::other(message)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// The journal of an account, oldest push first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushJournal {
    #[serde(default)]
    pub entries: Vec<PushJournalEntry>,
}

/// One encrypted push and everything done to decrypt it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushJournalEntry {
    /// When it arrived (its first attempt), Unix ms.
    pub at: u64,
    /// The end of the event id.
    pub event: String,
    /// "decrypted", "failed" (the plugin may still retry) or "abandoned".
    pub outcome: String,
    /// The step that decrypted it.
    #[serde(default)]
    pub via: Option<String>,
    #[serde(default)]
    pub attempts: Vec<PushJournalAttempt>,
    #[serde(default)]
    pub notes: Vec<PushJournalNote>,
}

/// One go at decrypting a push: the push itself, or a retry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushJournalAttempt {
    /// 0 for the push itself, then 1, 2, … for the retries.
    pub n: u32,
    /// Unix ms.
    pub at: u64,
    pub ms: u64,
    pub ok: bool,
    /// The step that decrypted it.
    #[serde(default)]
    pub via: Option<String>,
    /// Why not: "network", "missing_key" or "other".
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub steps: Vec<PushJournalStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushJournalStep {
    /// "copy", "device", …
    pub name: String,
    pub ok: bool,
    pub ms: u64,
    #[serde(default)]
    pub error: Option<String>,
    /// "network", "missing_key" or "other", when it failed.
    #[serde(default)]
    pub kind: Option<String>,
    /// What else the step did (the device: syncs, keys received, requests sent again).
    #[serde(default)]
    pub detail: Option<String>,
}

/// A word from the plugin: waiting for the network, or why it stopped retrying.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushJournalNote {
    pub at: u64,
    pub text: String,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The end of an event id: `$aBcD…xYz12345` → `xYz12345`.
pub(crate) fn event_suffix(event_id: &str) -> String {
    let chars: Vec<char> = event_id.chars().collect();
    chars[chars.len().saturating_sub(EVENT_SUFFIX_CHARS)..]
        .iter()
        .collect()
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_ERROR_CHARS {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(MAX_ERROR_CHARS - 1).collect();
    clipped.push('…');
    clipped
}

/// The steps of one attempt, as they run.
pub(crate) struct AttemptLog {
    n: u32,
    at: u64,
    started: Instant,
    steps: Vec<PushJournalStep>,
}

impl AttemptLog {
    pub(crate) fn new(n: u32) -> Self {
        Self {
            n,
            at: now_ms(),
            started: Instant::now(),
            steps: Vec::new(),
        }
    }

    /// Run a step, timing it and noting how it went.
    pub(crate) async fn run<T>(
        &mut self,
        name: &str,
        step: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let started = Instant::now();
        let result = step.await;
        self.record(name, started, &result, None);
        result
    }

    /// Note a step the caller ran and timed, with what else it did (`detail`).
    pub(crate) fn record<T>(
        &mut self,
        name: &str,
        started: Instant,
        result: &Result<T, Failure>,
        detail: Option<String>,
    ) {
        let failure = result.as_ref().err();
        self.steps.push(PushJournalStep {
            name: name.to_owned(),
            ok: result.is_ok(),
            ms: elapsed_ms(started),
            error: failure.map(|failure| clip(&failure.message)),
            kind: failure.map(|failure| failure.kind.as_str().to_owned()),
            detail,
        });
    }

    /// The attempt: decrypted by `via`, or failed with `failure`.
    pub(crate) fn finish(
        self,
        via: Option<&str>,
        failure: Option<FailureKind>,
    ) -> PushJournalAttempt {
        PushJournalAttempt {
            n: self.n,
            at: self.at,
            ms: elapsed_ms(self.started),
            ok: via.is_some(),
            via: via.map(str::to_owned),
            kind: failure.map(|kind| kind.as_str().to_owned()),
            steps: self.steps,
        }
    }
}

impl PushJournal {
    /// The push itself (attempt 0) starts an entry; a retry joins the newest entry of its
    /// event, or starts one when that has dropped out of the ring.
    fn add_attempt(&mut self, event: String, attempt: PushJournalAttempt) {
        let joins = attempt.n > 0;
        let index = match self.newest(&event).filter(|_| joins) {
            Some(index) => index,
            None => {
                self.entries.push(PushJournalEntry {
                    at: attempt.at,
                    event,
                    outcome: OUTCOME_FAILED.to_owned(),
                    ..Default::default()
                });
                while self.entries.len() > MAX_ENTRIES {
                    self.entries.remove(0);
                }
                self.entries.len() - 1
            }
        };
        let entry = &mut self.entries[index];
        if attempt.ok {
            entry.outcome = OUTCOME_DECRYPTED.to_owned();
            entry.via = attempt.via.clone();
        }
        entry.attempts.push(attempt);
        if entry.attempts.len() > MAX_ATTEMPTS {
            // The push itself stays, the oldest retry goes.
            entry.attempts.remove(1);
        }
    }

    /// A note for the newest entry of the event; `closing` when the plugin stops retrying.
    /// False when the event is not in the journal (any more).
    fn add_note(&mut self, event: &str, note: PushJournalNote, closing: bool) -> bool {
        let Some(index) = self.newest(event) else {
            return false;
        };
        let entry = &mut self.entries[index];
        entry.notes.push(note);
        if entry.notes.len() > MAX_NOTES {
            entry.notes.remove(0);
        }
        if closing && entry.outcome != OUTCOME_DECRYPTED {
            entry.outcome = OUTCOME_ABANDONED.to_owned();
        }
        true
    }

    fn newest(&self, event: &str) -> Option<usize> {
        self.entries.iter().rposition(|entry| entry.event == event)
    }
}

/// One writer at a time (the push service's thread, the retry thread, the importer).
fn journal_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

/// The journal in `dir` (the account's folder of the key copy); empty when there is none or
/// it cannot be read.
pub(crate) fn read(dir: &Path) -> PushJournal {
    std::fs::read(dir.join(JOURNAL_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whole, to a temporary file renamed into place: a reader never sees half a journal.
fn write(dir: &Path, journal: &PushJournal) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec(journal)?;
    let tmp = dir.join(format!("{JOURNAL_FILE}.tmp"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dir.join(JOURNAL_FILE))
}

fn update(dir: &Path, change: impl FnOnce(&mut PushJournal) -> bool) {
    let _guard = journal_lock()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut journal = read(dir);
    if change(&mut journal) {
        if let Err(error) = write(dir, &journal) {
            log::warn!("writing the push journal failed: {error}");
        }
    }
}

/// Add an attempt at the push of `event_id`.
pub(crate) fn record_attempt(dir: &Path, event_id: &str, attempt: PushJournalAttempt) {
    let event = event_suffix(event_id);
    update(dir, |journal| {
        journal.add_attempt(event, attempt);
        true
    });
}

/// The plugin's word on the push of `event_id`; `closing` when it stops retrying. Ignored
/// for a push the journal does not hold (any more).
pub(crate) fn note(dir: &Path, event_id: &str, text: &str, closing: bool) {
    let event = event_suffix(event_id);
    let note = PushJournalNote {
        at: now_ms(),
        text: clip(text),
    };
    update(dir, |journal| journal.add_note(&event, note, closing));
}

/// The push journal of an account, oldest push first.
#[cfg(target_os = "android")]
#[tauri::command]
pub async fn kolpak_push_journal(
    app: tauri::AppHandle,
    user_id: String,
    device_id: String,
) -> Result<PushJournal, String> {
    let base = crate::push_keys::base_dir(&app)?;
    Ok(read(&crate::push_keys::mirror_dir(
        &base, &user_id, &device_id,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt(n: u32, ok: bool) -> PushJournalAttempt {
        let mut log = AttemptLog::new(n);
        let copy: Result<(), Failure> = Err(Failure::missing_key("no key"));
        log.record(STEP_COPY, Instant::now(), &copy, None);
        let device: Result<(), Failure> = if ok {
            Ok(())
        } else {
            Err(Failure::network("sync: connection closed"))
        };
        log.record(STEP_DEVICE, Instant::now(), &device, Some("1 sync".into()));
        if ok {
            log.finish(Some(STEP_DEVICE), None)
        } else {
            log.finish(None, Some(FailureKind::Network))
        }
    }

    #[test]
    fn kinds_rank_network_first() {
        use FailureKind::*;
        assert_eq!(FailureKind::of_all([MissingKey, Network, Other]), Network);
        assert_eq!(FailureKind::of_all([Other, MissingKey]), MissingKey);
        assert_eq!(FailureKind::of_all([]), Other);
        assert_eq!(Network.as_str(), "network");
        assert_eq!(MissingKey.as_str(), "missing_key");
    }

    #[test]
    fn event_suffix_keeps_the_end() {
        assert_eq!(event_suffix("$abcdefghijkl"), "efghijkl");
        assert_eq!(event_suffix("$abc"), "$abc");
        assert_eq!(event_suffix(""), "");
        assert_eq!(event_suffix("$ёжик-в-тумане"), "в-тумане");
    }

    #[test]
    fn retries_join_their_push_and_the_outcome_follows() {
        let mut journal = PushJournal::default();
        journal.add_attempt("event1".into(), attempt(0, false));
        journal.add_attempt("event2".into(), attempt(0, true));
        journal.add_attempt("event1".into(), attempt(1, false));
        journal.add_attempt("event1".into(), attempt(2, true));

        assert_eq!(journal.entries.len(), 2);
        let first = &journal.entries[0];
        assert_eq!(first.event, "event1");
        assert_eq!(
            first.attempts.iter().map(|a| a.n).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(first.outcome, OUTCOME_DECRYPTED);
        assert_eq!(first.via.as_deref(), Some(STEP_DEVICE));
        let failed = &first.attempts[1];
        assert_eq!(failed.kind.as_deref(), Some("network"));
        assert_eq!(failed.steps[0].kind.as_deref(), Some("missing_key"));
        assert_eq!(
            failed.steps[1].error.as_deref(),
            Some("sync: connection closed")
        );
        assert_eq!(failed.steps[1].detail.as_deref(), Some("1 sync"));
        assert_eq!(journal.entries[1].outcome, OUTCOME_DECRYPTED);

        // The same push delivered again is a new arrival.
        journal.add_attempt("event2".into(), attempt(0, false));
        assert_eq!(journal.entries.len(), 3);
        assert_eq!(journal.entries[2].outcome, OUTCOME_FAILED);
        // A retry whose push dropped out of the ring starts an entry of its own.
        journal.add_attempt("gone".into(), attempt(3, false));
        assert_eq!(journal.entries.len(), 4);
        assert_eq!(journal.entries[3].attempts[0].n, 3);
    }

    #[test]
    fn the_ring_keeps_the_newest_pushes() {
        let mut journal = PushJournal::default();
        for n in 0..(MAX_ENTRIES + 7) {
            journal.add_attempt(format!("event{n}"), attempt(0, n % 2 == 0));
        }
        assert_eq!(journal.entries.len(), MAX_ENTRIES);
        assert_eq!(journal.entries[0].event, "event7");
        assert_eq!(
            journal.entries.last().unwrap().event,
            format!("event{}", MAX_ENTRIES + 6)
        );

        // Attempts of one push are capped too, keeping the push itself.
        for n in 1..=(MAX_ATTEMPTS as u32 + 3) {
            journal.add_attempt("event7".into(), attempt(n, false));
        }
        let entry = &journal.entries[0];
        assert_eq!(entry.attempts.len(), MAX_ATTEMPTS);
        assert_eq!(entry.attempts[0].n, 0);
        assert_eq!(entry.attempts.last().unwrap().n, MAX_ATTEMPTS as u32 + 3);
    }

    #[test]
    fn notes_close_an_entry_unless_it_was_decrypted() {
        let mut journal = PushJournal::default();
        journal.add_attempt("failed".into(), attempt(0, false));
        journal.add_attempt("done".into(), attempt(0, true));
        let note = |text: &str| PushJournalNote {
            at: 1,
            text: text.into(),
        };

        assert!(journal.add_note("failed", note("offline, waiting for the network"), false));
        assert_eq!(journal.entries[0].outcome, OUTCOME_FAILED);
        assert!(journal.add_note("failed", note("gave up after 5 retries"), true));
        assert_eq!(journal.entries[0].outcome, OUTCOME_ABANDONED);
        assert_eq!(journal.entries[0].notes.len(), 2);

        assert!(journal.add_note("done", note("the notification is gone"), true));
        assert_eq!(journal.entries[1].outcome, OUTCOME_DECRYPTED);
        assert!(!journal.add_note("unknown", note("?"), true));

        for n in 0..(MAX_NOTES + 2) {
            journal.add_note("failed", note(&format!("note {n}")), false);
        }
        assert_eq!(journal.entries[0].notes.len(), MAX_NOTES);
        assert_eq!(
            journal.entries[0].notes.last().unwrap().text,
            format!("note {}", MAX_NOTES + 1)
        );
    }

    #[tokio::test]
    async fn steps_are_timed_and_long_errors_cut() {
        let mut log = AttemptLog::new(0);
        let copy: Result<(), Failure> = log
            .run(STEP_COPY, async { Err(Failure::other("x".repeat(1000))) })
            .await;
        assert!(copy.is_err());
        let device = log.run(STEP_DEVICE, async { Ok::<_, Failure>(7) }).await;
        assert_eq!(device, Ok(7));
        let attempt = log.finish(Some(STEP_DEVICE), None);
        assert!(attempt.ok);
        assert_eq!(attempt.kind, None);
        let error = attempt.steps[0].error.as_ref().unwrap();
        assert_eq!(error.chars().count(), MAX_ERROR_CHARS);
        assert!(error.ends_with('…'));
        assert_eq!(attempt.steps[0].kind.as_deref(), Some("other"));
        assert!(attempt.steps[1].ok);
    }

    #[test]
    fn the_file_round_trips_and_survives_damage() {
        let dir = std::env::temp_dir().join(format!("kolpak-push-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read(&dir), PushJournal::default());

        record_attempt(&dir, "$event-one-abcdefgh", attempt(0, false));
        record_attempt(&dir, "$event-one-abcdefgh", attempt(1, true));
        note(&dir, "$event-one-abcdefgh", "decrypted on retry 1", false);
        // A note for a push that is not there does not create one.
        note(&dir, "$unknown", "gave up", true);

        let journal = read(&dir);
        assert_eq!(journal.entries.len(), 1);
        let entry = &journal.entries[0];
        assert_eq!(entry.event, "abcdefgh");
        assert_eq!(entry.attempts.len(), 2);
        assert_eq!(entry.outcome, OUTCOME_DECRYPTED);
        assert_eq!(entry.notes[0].text, "decrypted on retry 1");
        assert!(!dir.join(format!("{JOURNAL_FILE}.tmp")).exists());

        // What the settings receive: camelCase, no secrets.
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join(JOURNAL_FILE)).unwrap()).unwrap();
        assert_eq!(json["entries"][0]["attempts"][1]["n"], 1);
        assert_eq!(
            json["entries"][0]["attempts"][0]["steps"][1]["name"],
            "device"
        );

        // A damaged file reads as empty and is replaced by the next write.
        std::fs::write(dir.join(JOURNAL_FILE), b"{not json").unwrap();
        assert_eq!(read(&dir), PushJournal::default());
        record_attempt(&dir, "$second", attempt(0, true));
        assert_eq!(read(&dir).entries.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
