//! F95zone update checks for linked games (spec: metadata.md §4, f95-press.md §1.6: one
//! checker.php request per 100 games, stamp `updatesCheckedAt` only on success). Owner: meta.

use super::linking::{AutoTagReport, RefillReport};
use crate::Aperto;
use crate::error::Result;
use crate::model::{self, Site, Update};
use crate::stores::f95;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError, TryLockError};

/// The metadata module's runtime state in [`Aperto::updates`]: update check progress, and one
/// run at a time of the update check, Find tags and Re-add tags.
#[derive(Debug, Default)]
pub struct UpdateChecks {
    pub progress: Mutex<Option<(usize, usize)>>,
    pub running: Mutex<()>,
    /// The report of the Find tags run in progress or last finished.
    pub(crate) tagging: Mutex<Option<AutoTagReport>>,
    pub(crate) refilling: Mutex<Option<RefillReport>>,
}

impl UpdateChecks {
    /// `(checked, total)` while a check runs.
    pub fn progress(&self) -> Option<(usize, usize)> {
        *self.progress.lock().unwrap()
    }
}

/// Runs `work` holding `slot`; a call while it runs waits and shares its report.
pub(crate) fn shared<T: Clone>(slot: &Mutex<Option<T>>, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let mut run = match slot.try_lock() {
        Ok(run) => run,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            let run = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(report) = run.clone() {
                return Ok(report);
            }
            // The run failed: try again.
            run
        }
    };
    *run = None;
    let report = work()?;
    *run = Some(report.clone());
    Ok(report)
}

/// The checker answers at most 100 threads per request.
const BATCH: usize = 100;
const STALE_MS: i64 = 12 * 3_600_000;

/// Checks every linked game (adult content on only), writes `update`, and notifies newly found
/// updates ("<name> has an update" / "<n> games have updates").
pub fn check_updates(core: &Aperto) -> Result<()> {
    // Updates come from F95zone, which only adult content turns on.
    if !core.store.read(|library| library.adult()) {
        return Ok(());
    }
    let _run = match core.updates.running.try_lock() {
        Ok(run) => run,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => {
            // A check is running: this call ends with it.
            drop(core.updates.running.lock());
            return Ok(());
        }
    };
    let result = check(core);
    *core.updates.progress.lock().unwrap() = None;
    core.changed();
    result
}

fn check(core: &Aperto) -> Result<()> {
    let library = core.library();
    // Versions already known to be newer, so only updates found by this check are announced.
    let before: HashMap<String, Option<String>> = library
        .listed()
        .map(|game| (game.id.clone(), game.update.as_ref().map(|update| update.latest.clone())))
        .collect();
    let mut seen = HashSet::new();
    let threads: Vec<String> = library
        .listed()
        .filter_map(|game| game.link(Site::F95).map(|link| link.id.clone()))
        .filter(|id| seen.insert(id.clone()))
        .collect();
    let mut versions = HashMap::new();
    // Any failed batch leaves `updatesCheckedAt` alone so the next focus tries again, and the
    // manual "Check now" sees the error.
    let mut failure = None;
    for (index, batch) in threads.chunks(BATCH).enumerate() {
        *core.updates.progress.lock().unwrap() = Some((index * BATCH, threads.len()));
        core.changed();
        match f95::versions(batch) {
            Ok(found) => versions.extend(found),
            Err(error) => failure = Some(error),
        }
    }
    let now = model::now_iso();
    core.store.update(|library| {
        for game in library.games.iter_mut().filter(|game| !game.removed) {
            // Read by the thread the game is linked to now: the user may have linked another
            // thread, or unlinked this one, during the check.
            let Some(latest) = game.link(Site::F95).and_then(|link| versions.get(&link.id)) else { continue };
            game.update = Some(Update {
                installed: model::installed_version(game),
                latest: latest.clone(),
                checked_at: now.clone(),
            });
        }
        if failure.is_none() {
            library.updates_checked_at = Some(now.clone());
        }
        Ok(())
    })?;
    let found: Vec<_> = core.store.read(|library| {
        library
            .listed()
            .filter(|game| model::update_available(game))
            .filter(|game| {
                before.get(&game.id).cloned().flatten() != game.update.as_ref().map(|update| update.latest.clone())
            })
            .map(|game| {
                (game.name.clone(), game.update.as_ref().map(|update| update.latest.clone()).unwrap_or_default())
            })
            .collect()
    });
    match found.as_slice() {
        [] => {}
        [(name, latest)] => core.notifier.notify(format!("{name} has an update"), format!("Version {latest} is out.")),
        many => core.notifier.notify(
            format!("{} games have updates", many.len()),
            many.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", "),
        ),
    }
    failure.map_or(Ok(()), Err)
}

/// Checks when adult content is on and the last check is missing or older than 12 h. Runs on
/// the caller's thread (startup, focus and the adult content switch call it in the background).
pub fn check_updates_if_stale(core: &Aperto) -> Result<()> {
    let due = core.store.read(|library| {
        library.adult()
            && library
                .updates_checked_at
                .as_deref()
                .and_then(model::parse_iso)
                .is_none_or(|last| model::now_ms() - last >= STALE_MS)
    });
    if due { check_updates(core) } else { Ok(()) }
}
