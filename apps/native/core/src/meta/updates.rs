//! Update checks (spec: metadata.md §4, f95-library-api.md §4, f95-press.md §1.6): unlinked
//! games are matched to F95zone by name first, then every linked thread's version is read, and
//! every game linked to itch.io is compared with the build itch.io offers; stamp
//! `updatesCheckedAt` only on success. Owner: meta.

use super::linking::{AutoTagReport, RefillReport};
use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::Result;
use crate::model::{self, Game, Kind, Link, Site, StoreSite, Update};
use crate::stores::{Platform, f95, itch};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError, TryLockError};

/// The metadata module's runtime state in [`Aperto::updates`]: update check progress, and one
/// run at a time of the update check, Find tags and Re-add tags.
#[derive(Debug, Default)]
pub struct UpdateChecks {
    pub progress: Mutex<Option<CheckProgress>>,
    pub running: Mutex<()>,
    /// The report of the Find tags run in progress or last finished.
    pub(crate) tagging: Mutex<Option<AutoTagReport>>,
    pub(crate) refilling: Mutex<Option<RefillReport>>,
}

/// How far a running update check is, and the game it asks about now (`None` while F95zone
/// answers for many threads at once).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckProgress {
    pub checked: usize,
    pub total: usize,
    pub game: Option<String>,
}

impl UpdateChecks {
    pub fn progress(&self) -> Option<CheckProgress> {
        self.progress.lock().unwrap().clone()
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

const STALE_MS: i64 = 12 * 3_600_000;

/// Links games F95zone knows by exactly one game of their name and checks every linked thread
/// (adult content on only), checks games linked to itch.io (signed in only), writes `update`, and
/// notifies newly found updates ("<name> has an update" / "<n> games have updates").
pub fn check_updates(core: &Aperto) -> Result<()> {
    if !core.store.read(|library| library.adult()) && itch_games(core).is_empty() {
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
    let result = check(core, None);
    *core.updates.progress.lock().unwrap() = None;
    core.changed();
    result
}

/// Checks one game now, as the full check would (name match, linked thread, itch.io page), after
/// any check already running. Gives what it learned: `None` when no site told a version (not
/// linked, adult content off, or signed out of itch.io).
pub fn check_game(core: &Aperto, id: &str) -> Result<Option<Update>> {
    let _run = core.updates.running.lock().unwrap_or_else(PoisonError::into_inner);
    let started = model::now_iso();
    let result = check(core, Some(id));
    *core.updates.progress.lock().unwrap() = None;
    core.changed();
    result?;
    Ok(core.game(id)?.update.filter(|update| update.checked_at >= started))
}

/// Listed games linked to itch.io, with their page and kind, when an itch.io account is signed in
/// (or still being checked, as at startup).
fn itch_games(core: &Aperto) -> Vec<(String, String, String, Kind)> {
    if !matches!(core.accounts.state(StoreSite::Itch), AccountState::SignedIn { .. } | AccountState::Checking) {
        return Vec::new();
    }
    core.store.read(|library| {
        library
            .listed()
            .filter_map(|game| {
                game.link(Site::Itch).map(|link| (game.id.clone(), game.name.clone(), link.id.clone(), game.kind()))
            })
            .collect()
    })
}

/// Checks every listed game, or only the game `only`.
fn check(core: &Aperto, only: Option<&str>) -> Result<()> {
    let library = core.library();
    let wanted = |game: &&Game| only.is_none_or(|id| game.id == id);
    // F95zone updates come only with adult content on; itch.io ones regardless.
    let adult = library.adult();
    // Versions already known to be newer, so only updates found by this check are announced.
    let before: HashMap<String, Option<String>> = library
        .listed()
        .map(|game| (game.id.clone(), game.update.as_ref().map(|update| update.latest.clone())))
        .collect();
    let unlinked: Vec<&Game> = library
        .listed()
        .filter(wanted)
        .filter(|game| adult && game.link(Site::F95).is_none() && !super::linking::f95_unlinked(game))
        .collect();
    let mut seen = HashSet::new();
    let threads: Vec<String> = library
        .listed()
        .filter(|game| adult && wanted(game))
        .filter_map(|game| game.link(Site::F95).map(|link| link.id.clone()))
        .filter(|id| seen.insert(id.clone()))
        .collect();
    // The game each thread belongs to, so the status bar can say which one is checked.
    let thread_games: HashMap<&str, &str> = library
        .listed()
        .filter(wanted)
        .filter_map(|game| game.link(Site::F95).map(|link| (link.id.as_str(), game.name.as_str())))
        .collect();
    let mut itch_games = itch_games(core);
    itch_games.retain(|(id, ..)| only.is_none_or(|only| id == only));
    let total = unlinked.len() + threads.len() + itch_games.len();
    let progress = |checked: usize, game: Option<&str>| {
        let game = game.map(String::from);
        *core.updates.progress.lock().unwrap() = Some(CheckProgress { checked, total, game });
        core.changed();
    };
    // Any failed request leaves `updatesCheckedAt` alone so the next focus tries again, and the
    // manual "Check now" sees the error.
    let mut failure = None;
    let mut matched = Vec::new();
    for (index, game) in unlinked.iter().enumerate() {
        progress(index, Some(&game.name));
        match f95::match_thread(core, &game.name) {
            Ok(Some(hit)) => matched.push((game.id.clone(), hit)),
            Ok(None) => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let (versions, result) = f95::versions(core, &threads, &mut |checked, thread| {
        progress(unlinked.len() + checked, thread.and_then(|thread| thread_games.get(thread).copied()))
    });
    let failure = failure.or(result.err());
    // The version itch.io offers of each game it was asked about (`None`: none it can tell).
    let mut itch_versions: HashMap<String, Option<String>> = HashMap::new();
    let mut itch_failure = None;
    for (index, (id, name, page, kind)) in itch_games.iter().enumerate() {
        progress(unlinked.len() + threads.len() + index, Some(name));
        match itch::latest(core, page, Some(Platform::first_for(*kind))) {
            Ok(found) => {
                itch_versions.insert(id.clone(), found.and_then(|(_, version)| version));
            }
            Err(error) => {
                itch_failure = Some(error);
                break;
            }
        }
    }
    let failure = failure.or(itch_failure);
    let now = model::now_iso();
    core.store.update(|library| {
        for (id, hit) in &matched {
            // Still unlinked: the user may have linked it during the check.
            let Some(game) = library.game_mut(id).filter(|game| !game.removed && game.link(Site::F95).is_none()) else {
                continue;
            };
            let link = Link { id: hit.thread_id.clone(), title: hit.name.clone() };
            game.links.get_or_insert_default().set(Site::F95, Some(link));
        }
        for game in library.games.iter_mut().filter(|game| !game.removed) {
            // Read by the thread the game is linked to now: the user may have linked another
            // thread, or unlinked this one, during the check.
            let f95 = game.link(Site::F95).and_then(|link| {
                versions.get(&link.id).or_else(|| {
                    let hit = matched.iter().find(|(id, hit)| *id == game.id && hit.thread_id == link.id);
                    hit.and_then(|(_, hit)| hit.version.as_ref())
                })
            });
            let itch = itch_versions.get(&game.id).cloned();
            record(game, itch, f95.cloned());
        }
        if failure.is_none() && only.is_none() {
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

/// Records what a check learned on `game`: `itch` is what itch.io said when asked (`Some(None)`:
/// no version), `f95` the linked thread's version. A game from itch.io (still linked) is updated
/// from there when itch.io tells a version, else from F95zone.
fn record(game: &mut Game, itch: Option<Option<String>>, f95: Option<String>) {
    let itch = itch.filter(|_| game.link(Site::Itch).is_some());
    if let Some(latest) = itch.clone().flatten() {
        game.update = Some(update_record(game, latest, Site::Itch));
    } else if let Some(latest) = f95 {
        game.update = Some(update_record(game, latest, Site::F95));
    } else if itch.is_some() && game.update.as_ref().is_some_and(|update| update.site() == Site::Itch) {
        // itch.io no longer tells a version, so the one it told before is stale.
        game.update = None;
    }
}

/// What a check learned: this copy's version and the one `site` (F95zone or itch.io) offers.
pub(crate) fn update_record(game: &Game, latest: String, site: Site) -> Update {
    Update {
        installed: model::installed_version(game, Some(&latest)),
        latest,
        checked_at: model::now_iso(),
        // F95zone records stay as the Electron app writes them.
        site: (site != Site::F95).then_some(site),
    }
}

/// Checks when there is something to check (adult content on, or games linked to a signed-in
/// itch.io account) and the last check is missing or older than 12 h. Runs on the caller's thread
/// (startup, focus and the adult content switch call it in the background).
pub fn check_updates_if_stale(core: &Aperto) -> Result<()> {
    let stale = core.store.read(|library| {
        library
            .updates_checked_at
            .as_deref()
            .and_then(model::parse_iso)
            .is_none_or(|last| model::now_ms() - last >= STALE_MS)
    });
    if stale { check_updates(core) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_from_itch_io_is_updated_from_there_else_from_f95zone() {
        let mut game =
            Game { folder: "/games/Magic Academy/Magic-Academy-0.8.6.1-mac.app".into(), ..Default::default() };
        let itch = Link { id: "wild-pear-games.itch.io/magic-academy-full".into(), title: "Magic Academy".into() };
        let f95 = Link { id: "12345".into(), title: "Magic Academy".into() };
        game.links.get_or_insert_default().set(Site::F95, Some(f95));
        let latest = |game: &Game| game.update.as_ref().map(|update| (update.latest.clone(), update.site()));

        // Not linked to itch.io: F95zone's version, even if itch.io was asked.
        record(&mut game, Some(Some("0.8.7".into())), Some("0.7.5.2".into()));
        assert_eq!(latest(&game), Some(("0.7.5.2".into(), Site::F95)));

        game.links.get_or_insert_default().set(Site::Itch, Some(itch));
        record(&mut game, Some(Some("0.8.7".into())), Some("0.7.5.2".into()));
        assert_eq!(latest(&game), Some(("0.8.7".into(), Site::Itch)));
        assert_eq!(game.update.as_ref().unwrap().installed.as_deref(), Some("0.8.6.1"));
        assert!(model::update_available(&game));
        // Written with "site", read back the same; F95zone records keep the Electron shape.
        let json = serde_json::to_value(game.update.as_ref().unwrap()).unwrap();
        assert_eq!(json["site"], "itch");
        assert!(serde_json::to_value(update_record(&game, "1".into(), Site::F95)).unwrap().get("site").is_none());

        // itch.io not asked (signed out): the record stays; asked without a version: F95zone's.
        record(&mut game, None, None);
        assert_eq!(latest(&game), Some(("0.8.7".into(), Site::Itch)));
        record(&mut game, Some(None), Some("0.7.5.2".into()));
        assert_eq!(latest(&game), Some(("0.7.5.2".into(), Site::F95)));
    }
}
