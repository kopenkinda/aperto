//! Shared plumbing for long, blocking work: cancellation, progress, per-game locks, and the
//! change notifier that tells the app to re-read the snapshot.

use crate::error::{Cancelled, Result, bail};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// A cancel flag shared between the UI (which sets it) and blocking core work (which checks it).
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the work to stop at its next check.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// `Err(Cancelled)` once cancelled; call between steps and inside read loops.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() { Err(Cancelled.into()) } else { Ok(()) }
    }
}

/// One progress report: the line the UI shows and how far along it is (0..=1), or `None` when
/// the size is unknown or the step cannot measure itself (unpacking, installing).
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub detail: String,
    pub fraction: Option<f64>,
}

impl Progress {
    pub fn step(detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), fraction: None }
    }
}

/// Progress callback passed to long work. Called from the worker thread.
pub type OnProgress<'a> = &'a (dyn Fn(Progress) + Send + Sync);

/// Something core tells the app outside of a command's result.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Library or runtime state changed: re-read the snapshot.
    Changed,
    /// A system notification; the app shows it only when no Aperto window is focused.
    Notify { title: String, body: String },
}

type Listener = Arc<dyn Fn(Event) + Send + Sync>;

/// Delivers [`Event`]s to the one listener the app registers. Cheap to clone; safe from any thread.
#[derive(Clone, Default)]
pub struct Notifier(Arc<RwLock<Option<Listener>>>);

impl Notifier {
    /// Replaces the listener. The app forwards events into its main thread through a channel.
    pub fn listen(&self, listener: impl Fn(Event) + Send + Sync + 'static) {
        *self.0.write().unwrap() = Some(Arc::new(listener));
    }

    pub fn send(&self, event: Event) {
        let listener = self.0.read().unwrap().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    pub fn changed(&self) {
        self.send(Event::Changed);
    }

    pub fn notify(&self, title: impl Into<String>, body: impl Into<String>) {
        self.send(Event::Notify { title: title.into(), body: body.into() });
    }
}

impl std::fmt::Debug for Notifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notifier")
    }
}

/// Per-key busy locks: one operation per game at a time (key = game id, or `"runtimes"`).
/// Stop does not take one, so a game can be stopped while its launch is still preparing.
#[derive(Debug, Default)]
pub struct Locks(Mutex<HashSet<String>>);

impl Locks {
    /// Takes the lock for `key` until the guard drops, or fails with the Electron copy.
    pub fn take(&self, key: &str) -> Result<LockGuard<'_>> {
        if !self.0.lock().unwrap().insert(key.to_string()) {
            bail!("An operation for this game is already in progress.");
        }
        Ok(LockGuard { locks: self, key: key.to_string() })
    }

    pub fn is_held(&self, key: &str) -> bool {
        self.0.lock().unwrap().contains(key)
    }
}

/// Releases its key when dropped.
#[derive(Debug)]
pub struct LockGuard<'a> {
    locks: &'a Locks,
    key: String,
}

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        self.locks.0.lock().unwrap().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_operation_on_the_same_game_is_refused_until_the_first_ends() {
        let locks = Locks::default();
        let first = locks.take("a").unwrap();
        let error = locks.take("a").unwrap_err().to_string();
        assert_eq!(error, "An operation for this game is already in progress.");
        assert!(locks.take("b").is_ok());
        drop(first);
        assert!(locks.take("a").is_ok());
    }
}
