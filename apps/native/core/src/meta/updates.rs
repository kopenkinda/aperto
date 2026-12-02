//! F95zone update checks for linked games (spec: metadata.md §4, f95-press.md §1.6: one
//! checker.php request per 100 games, stamp `updatesCheckedAt` only on success). Owner: meta.

use crate::Aperto;
use crate::error::Result;
use std::sync::Mutex;

/// Update check progress in [`Aperto::updates`]; one check at a time.
#[derive(Debug, Default)]
pub struct UpdateChecks {
    pub progress: Mutex<Option<(usize, usize)>>,
    pub running: Mutex<()>,
}

impl UpdateChecks {
    /// `(checked, total)` while a check runs.
    pub fn progress(&self) -> Option<(usize, usize)> {
        *self.progress.lock().unwrap()
    }
}

/// Checks every linked game (adult content on only), writes `update`, and notifies newly found
/// updates ("<name> has an update" / "<n> games have updates").
pub fn check_updates(core: &Aperto) -> Result<()> {
    let _ = core;
    todo!("meta")
}

/// Checks when adult content is on and the last check is missing or older than 12 h.
/// STARTUP PATH: a no-op until the meta builder implements it.
pub fn check_updates_if_stale(core: &Aperto) -> Result<()> {
    let _ = core;
    Ok(())
}
