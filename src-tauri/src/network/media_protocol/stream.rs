//! Kolpak: a media file that is still downloading, served while it grows.
//!
//! The homeserver (Synapse) does not answer byte ranges, so a video can only be fetched from
//! its start to its end. Without this the loopback server handed the player nothing until
//! the whole file was in the cache. Now the download runs in the background
//! (`prepare_loopback_stream`), writing to its cache file, and the loopback server answers
//! the player's ranges as soon as the bytes are there, waiting for the ones that are not.
//! A download nobody reads any more (the player went away) is dropped after a while.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Condvar, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Running,
    Done,
    Failed,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Wait {
    /// This many bytes from the start of the file are there.
    Ready(u64),
    /// The download failed or was dropped; nothing more will come.
    Failed,
    TimedOut,
}

struct State {
    written: u64,
    phase: Phase,
    last_reader_left: Instant,
}

pub(super) struct Progress {
    total: u64,
    state: Mutex<State>,
    changed: Condvar,
    readers: AtomicUsize,
}

impl Progress {
    pub(super) fn new(total: u64) -> Self {
        Self {
            total,
            state: Mutex::new(State {
                written: 0,
                phase: Phase::Running,
                last_reader_left: Instant::now(),
            }),
            changed: Condvar::new(),
            readers: AtomicUsize::new(0),
        }
    }

    /// The size of the whole file (the upstream Content-Length).
    pub(super) fn total(&self) -> u64 {
        self.total
    }

    pub(super) fn advance(&self, written: u64) {
        if let Ok(mut state) = self.state.lock() {
            state.written = written;
        }
        self.changed.notify_all();
    }

    pub(super) fn finish(&self, ok: bool) {
        if let Ok(mut state) = self.state.lock() {
            state.phase = if ok { Phase::Done } else { Phase::Failed };
        }
        self.changed.notify_all();
    }

    pub(super) fn phase(&self) -> Phase {
        self.state
            .lock()
            .map(|state| state.phase)
            .unwrap_or(Phase::Failed)
    }

    /// Block until the byte at `position` has been written (or the download ended).
    pub(super) fn wait_for(&self, position: u64, timeout: Duration) -> Wait {
        let deadline = Instant::now() + timeout;
        let Ok(mut state) = self.state.lock() else {
            return Wait::Failed;
        };
        loop {
            if state.written > position {
                return Wait::Ready(state.written);
            }
            match state.phase {
                Phase::Failed => return Wait::Failed,
                // Finished short of `position`: the file is shorter than announced.
                Phase::Done => return Wait::Failed,
                Phase::Running => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return Wait::TimedOut;
            }
            state = match self.changed.wait_timeout(state, deadline - now) {
                Ok((state, _)) => state,
                Err(_) => return Wait::Failed,
            };
        }
    }

    /// Counts a reader in until the guard is dropped.
    pub(super) fn reader(&self) -> ReaderGuard<'_> {
        self.readers.fetch_add(1, Ordering::AcqRel);
        ReaderGuard { progress: self }
    }

    /// How long nobody has been reading; None while someone is.
    pub(super) fn idle_for(&self) -> Option<Duration> {
        if self.readers.load(Ordering::Acquire) > 0 {
            return None;
        }
        self.state
            .lock()
            .ok()
            .map(|state| state.last_reader_left.elapsed())
    }
}

pub(super) struct ReaderGuard<'a> {
    progress: &'a Progress,
}

impl Drop for ReaderGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.progress.state.lock() {
            state.last_reader_left = Instant::now();
        }
        self.progress.readers.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, thread};

    #[test]
    fn a_reader_waits_for_the_bytes_it_needs() {
        let progress = Arc::new(Progress::new(100));
        progress.advance(10);
        assert_eq!(
            progress.wait_for(5, Duration::from_millis(10)),
            Wait::Ready(10)
        );

        let writer = Arc::clone(&progress);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            writer.advance(60);
        });
        assert_eq!(
            progress.wait_for(50, Duration::from_secs(5)),
            Wait::Ready(60)
        );
        handle.join().expect("writer");
    }

    #[test]
    fn a_failed_or_short_download_releases_its_readers() {
        let progress = Arc::new(Progress::new(100));
        progress.advance(10);
        assert_eq!(
            progress.wait_for(50, Duration::from_millis(20)),
            Wait::TimedOut
        );

        let writer = Arc::clone(&progress);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            writer.finish(false);
        });
        assert_eq!(progress.wait_for(50, Duration::from_secs(5)), Wait::Failed);
        handle.join().expect("writer");

        let short = Progress::new(100);
        short.advance(40);
        short.finish(true);
        assert_eq!(short.wait_for(50, Duration::from_secs(5)), Wait::Failed);
        assert_eq!(short.wait_for(39, Duration::from_secs(5)), Wait::Ready(40));
    }

    #[test]
    fn idle_time_counts_from_the_last_reader_leaving() {
        let progress = Progress::new(100);
        {
            let _reader = progress.reader();
            assert_eq!(progress.idle_for(), None);
        }
        let idle = progress.idle_for().expect("idle after the reader left");
        assert!(idle < Duration::from_secs(1));
    }
}
