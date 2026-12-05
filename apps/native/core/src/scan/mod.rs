//! Finding games: the games-folder walk, detection per kind, games installed outside it,
//! identity and duplicates, and what a scan writes. Spec: spec/scan.md. Owner: scan.

pub mod archives;
pub mod detect;
pub mod mac;
pub mod names;
pub mod steam;

use crate::Aperto;
use crate::error::{Context, Result};
use crate::library::{deleted, forget};
use crate::meta::artwork::import_icon;
use crate::model::{self, Game, Kind, Link, Links, Slot, SteamInstall};
use crate::store::{artwork_copy, sha256_hex};
use crate::windows::{crossover, detect::inspect_windows};
use archives::ArchivedEntry;
use detect::{application_roots, inspect_folder, inspect_renpy, inspect_rgss, inspect_root, is_skipped};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A game found on disk, before it is in the library. Paths are realpath-resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    /// `.exe`, `.app`, Ren'Py `<base>.py`, RGSS `<exec>.ini`; `None` for NW.js.
    pub executable: Option<PathBuf>,
    pub folder: PathBuf,
    pub root: PathBuf,
    pub name: String,
    /// NW.js/RPG Maker files corroborate the manifest (the walk only adds confirmed NW.js games).
    pub confirmed: bool,
    /// Icon source to import (png/jpg/webp, `.icns`, or `.exe`); never stored as is.
    pub artwork: Option<PathBuf>,
    /// Steam inside a CrossOver bottle.
    pub steam: Option<SteamInstall>,
    /// Mac game installed by Mac Steam.
    pub steam_app_id: Option<String>,
}

/// What the last scan did (runtime only; the scan summary toast).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub folder: String,
    pub finished_at: String,
    /// Started by the user, not on launch or focus.
    pub requested: bool,
    /// Names of games added or restored.
    pub added: Vec<String>,
    /// Names of listed games whose folders were deleted (forgotten).
    pub removed: Vec<String>,
    pub duplicates: Vec<Duplicate>,
    /// `"{path}: {reason}"` lines.
    pub problems: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Duplicate {
    pub folder: String,
    /// Name of the library game it copies.
    pub of: String,
    /// Id of the library game it copies.
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanOptions {
    /// Bring back removed games found there ("From a folder…" only).
    pub restore_removed: bool,
    pub requested: bool,
}

/// Runtime scan state in [`Aperto::scans`]. Scans run one at a time (`serial`).
#[derive(Debug, Default)]
pub struct Scans {
    pub serial: Mutex<()>,
    pub scanning: Mutex<bool>,
    pub last: Mutex<Option<ScanReport>>,
    /// Archives listed by the last scan (Press installed only).
    pub archives: Mutex<Vec<ArchivedEntry>>,
    /// Archives being unarchived, for the status bar and so Quit asks first and cancels them.
    pub unarchiving: Mutex<Vec<(archives::Unarchiving, crate::Cancel)>>,
    /// Windows games whose exe icon was tried this session (tried once each).
    icon_attempts: Mutex<HashSet<String>>,
}

impl Scans {
    pub fn scanning(&self) -> bool {
        *self.scanning.lock().unwrap()
    }

    pub fn last(&self) -> Option<ScanReport> {
        self.last.lock().unwrap().clone()
    }

    pub fn archives(&self) -> Vec<ArchivedEntry> {
        self.archives.lock().unwrap().clone()
    }

    pub fn unarchiving(&self) -> Vec<archives::Unarchiving> {
        self.unarchiving.lock().unwrap().iter().map(|(job, _)| job.clone()).collect()
    }

    /// "Stop" on an unarchive; it removes what it extracted so far.
    pub fn stop_unarchive(&self, archive: &Path) {
        for (job, cancel) in self.unarchiving.lock().unwrap().iter() {
            if job.path == archive {
                cancel.cancel();
            }
        }
    }
}

const MAX_DEPTH: usize = 5;
const MAX_FOLDERS: usize = 5000;

/// `child` is `parent` or inside it.
pub(crate) fn within(child: &str, parent: &str) -> bool {
    child == parent || child.strip_prefix(parent).is_some_and(|rest| rest.starts_with('/'))
}

/// A folder's entry names, sorted so results do not depend on the disk's order.
pub(crate) fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Scans the saved games folder; `Ok(None)` without one, except that a requested scan still adds
/// games installed outside it (a Steam install needs no games folder). Runs after a running scan
/// finishes. STARTUP PATH: must never panic.
pub fn scan_games_folder(core: &Aperto, requested: bool) -> Result<Option<ScanReport>> {
    let folder = core.store.read(|library| library.games_folder.clone());
    if folder.is_none() && !requested {
        refresh_archives(core);
        return Ok(None);
    }
    let options = ScanOptions { restore_removed: false, requested };
    let report = scan_with(core, folder.as_deref().map(Path::new), options, installed_games);
    if let Ok(report) = &report {
        log::info!(
            "Scanned {}: {} added, {} removed, {} duplicates, {} problems",
            folder.as_deref().unwrap_or("installed games"),
            report.added.len(),
            report.removed.len(),
            report.duplicates.len(),
            report.problems.len()
        );
    }
    refresh_archives(core);
    report.map(Some)
}

/// Lists the games folder's archives again (after a scan, or after one was unarchived).
pub(crate) fn refresh_archives(core: &Aperto) {
    let folder = core.store.read(|library| library.games_folder.clone());
    let archives = folder.map(|folder| archives::list_archives(core, Path::new(&folder))).unwrap_or_default();
    let mut current = core.scans.archives.lock().unwrap();
    if *current != archives {
        log::info!("Archives in the games folder: {}", archives.len());
        *current = archives;
        drop(current);
        core.changed();
    }
}

/// Scans `folder` (the games folder, or one picked with "From a folder…"), merges games installed
/// outside it, writes new/restored games, forgets deleted ones, and records the report.
pub fn scan_folder(core: &Aperto, folder: &Path, options: ScanOptions) -> Result<ScanReport> {
    scan_with(core, Some(folder), options, installed_games)
}

/// [`scan_folder`] with the games installed outside it supplied, so tests leave the Mac alone.
/// Without a folder only those games are merged.
pub(crate) fn scan_with(
    core: &Aperto,
    folder: Option<&Path>,
    options: ScanOptions,
    installed: fn() -> Vec<Candidate>,
) -> Result<ScanReport> {
    // Back to back, not shared: a download's scan must see files that landed after a running one began.
    let _serial = core.scans.serial.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *core.scans.scanning.lock().unwrap() = true;
    core.changed();
    let report = discover(core, folder, options, installed);
    *core.scans.scanning.lock().unwrap() = false;
    if let Ok(report) = &report {
        *core.scans.last.lock().unwrap() = Some(report.clone());
    }
    core.changed();
    report
}

/// Adds every game found under `folder`. A folder already referenced by the library is skipped,
/// including games the user removed, unless the user picked the folder by hand. A copy of a game
/// that is already known (same name, folder version, and game data) is reported and ignored.
fn discover(
    core: &Aperto,
    folder: Option<&Path>,
    options: ScanOptions,
    installed: fn() -> Vec<Candidate>,
) -> Result<ScanReport> {
    let (walked, problems) = folder.map(find_games).transpose()?.unwrap_or_default();
    // Apps and Steam installs, on the Mac and in CrossOver bottles, wherever the games folder is.
    // They come first, so a Steam library inside the games folder keeps its games' Steam links.
    let mut found = installed();
    let mut roots: HashSet<PathBuf> = found.iter().map(|candidate| candidate.root.clone()).collect();
    found.extend(walked.into_iter().filter(|candidate| roots.insert(candidate.root.clone())));
    let scan_root = folder.map(|folder| text(&fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())));
    let library = core.library();
    let mut known = HashMap::new();
    for game in &library.games {
        // Use the folder's preferred root, as the scan does, so both sides hash the same manifest.
        let current = detect_game(Path::new(&game.folder))
            .or_else(|| inspect_root(Path::new(&game.folder), Path::new(&game.root)).ok());
        if let Some(current) = current {
            known.insert(fingerprint(&current), (game.id.clone(), game.name.clone()));
        }
    }
    let latest =
        library.runtimes.iter().map(|runtime| &runtime.version).max_by(|a, b| model::compare_versions(a, b)).cloned();
    let mut added: Vec<Game> = Vec::new();
    let mut restored = HashSet::new();
    let mut duplicates = Vec::new();
    for candidate in found {
        let (root, folder) = (text(&candidate.root), text(&candidate.folder));
        if let Some(existing) = library.games.iter().find(|game| game.root == root || within(&game.root, &folder)) {
            // Only games in the picked folder; Steam and Applications games are found on every scan.
            if existing.removed
                && options.restore_removed
                && scan_root.as_deref().is_some_and(|top| within(&existing.folder, top))
            {
                restored.insert(existing.id.clone());
            }
            continue;
        }
        let key = fingerprint(&candidate);
        if let Some((id, of)) = known.get(&key) {
            duplicates.push(Duplicate { folder, of: of.clone(), id: id.clone() });
            continue;
        }
        // Games installed outside the games folder, by Steam or as apps, have their own names;
        // their folders carry no versions.
        let name = match scan_root.as_deref() {
            Some(scan_root)
                if candidate.steam.is_none() && candidate.steam_app_id.is_none() && within(&folder, scan_root) =>
            {
                let base = match candidate.name.as_str() {
                    "" => candidate.folder.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    name => name.to_string(),
                };
                names::versioned_name(&base, &candidate.folder, Path::new(scan_root))
            }
            _ => candidate.name.clone(),
        };
        let game = new_game(candidate, name, latest.clone());
        known.insert(key, (game.id.clone(), game.name.clone()));
        added.push(game);
    }
    // A game whose folder was deleted, listed or removed, is forgotten with Aperto's data for it,
    // so the game downloaded again is added as new rather than hidden as removed. One on a
    // disconnected drive is kept until the drive is back. Checked again when written, since
    // "Locate it" may have pointed the game at a new folder meanwhile.
    let vanished: Vec<&String> =
        library.games.iter().filter(|game| deleted(Path::new(&game.folder))).map(|game| &game.id).collect();
    mark_custom_icons(core)?;
    fill_windows_icons(core);
    let forgotten = if vanished.is_empty() {
        Vec::new()
    } else {
        forget(core, |game| vanished.contains(&&game.id) && deleted(Path::new(&game.folder)))?
    };
    if !added.is_empty() || !restored.is_empty() {
        let added = added.clone();
        core.store.update(|state| {
            for game in state.games.iter_mut().filter(|game| restored.contains(&game.id)) {
                game.removed = false;
                game.runtime = if game.kind() == Kind::Nwjs { game.runtime.take().or(latest.clone()) } else { None };
            }
            // Another scan or a relink may have claimed a folder while this one was reading.
            for game in added {
                if !state.games.iter().any(|item| item.root == game.root) {
                    state.games.push(game);
                }
            }
            Ok(())
        })?;
    }
    Ok(ScanReport {
        folder: folder.map(text).unwrap_or_default(),
        finished_at: model::now_iso(),
        requested: options.requested,
        added: added
            .iter()
            .map(|game| game.name.clone())
            .chain(library.games.iter().filter(|game| restored.contains(&game.id)).map(|game| game.name.clone()))
            .collect(),
        removed: library
            .games
            .iter()
            .filter(|game| !game.removed && forgotten.contains(&game.id))
            .map(|game| game.name.clone())
            .collect(),
        duplicates,
        problems,
    })
}

/// The library record for the game in `folder`, named as a scan of the games folder (else of
/// its parent) would name it. Not written.
pub(crate) fn new_game_in(core: &Aperto, folder: &Path) -> Option<Game> {
    let candidate = detect_game(folder)?;
    let library = core.library();
    let games_folder = library.games_folder.as_ref().and_then(|top| fs::canonicalize(top).ok());
    let top = match games_folder {
        Some(top) if candidate.folder.starts_with(&top) => top,
        _ => candidate.folder.parent().unwrap_or(&candidate.folder).to_path_buf(),
    };
    let base = match candidate.name.as_str() {
        "" => candidate.folder.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        name => name.to_string(),
    };
    let name = names::versioned_name(&base, &candidate.folder, &top);
    let latest =
        library.runtimes.iter().map(|runtime| &runtime.version).max_by(|a, b| model::compare_versions(a, b)).cloned();
    Some(new_game(candidate, name, latest))
}

/// The library record of a newly found game.
fn new_game(candidate: Candidate, name: String, latest_runtime: Option<String>) -> Game {
    let link = |id: &str| {
        Some(Links { steam: Some(Link { id: id.into(), title: candidate.name.clone() }), ..Default::default() })
    };
    let links = match (&candidate.steam, &candidate.steam_app_id) {
        (Some(steam), _) => link(&steam.app_id),
        (None, Some(app_id)) => link(app_id),
        (None, None) => None,
    };
    Game {
        id: uuid::Uuid::new_v4().to_string(),
        folder: text(&candidate.folder),
        root: text(&candidate.root),
        name: name.chars().take(160).collect(),
        artwork: candidate.artwork.as_deref().and_then(import_icon),
        runtime: if candidate.kind == Kind::Nwjs { latest_runtime } else { None },
        kind: Some(candidate.kind),
        executable: candidate.executable.as_deref().map(text),
        bottle: candidate.steam.as_ref().map(|steam| steam.bottle.clone()),
        steam: candidate.steam,
        links,
        added_at: model::now_iso(),
        ..Default::default()
    }
}

/// Libraries from before `customIcon` existed only record a chosen icon as its copy in `.aperto`,
/// so each such game is checked once and the answer stored.
fn mark_custom_icons(core: &Aperto) -> Result<()> {
    let found: HashMap<String, bool> = core
        .library()
        .games
        .iter()
        .filter(|game| game.custom_icon.is_none())
        .filter_map(|game| {
            let (folder, name) = artwork_copy(game, Slot::Icon, &core.data_dir).ok()?;
            let custom =
                ["png", "jpg", "webp"].iter().any(|extension| folder.join(format!("{name}.{extension}")).exists());
            Some((game.id.clone(), custom))
        })
        .collect();
    if found.is_empty() {
        return Ok(());
    }
    core.store.update(|state| {
        for game in state.games.iter_mut().filter(|game| game.custom_icon.is_none()) {
            game.custom_icon = found.get(&game.id).copied();
        }
        Ok(())
    })
}

/// Gives Windows games imported before icon extraction, or whose icon was not readable then, the
/// icon from their executable. Each game is tried once per session; an icon is never replaced.
fn fill_windows_icons(core: &Aperto) {
    for game in core.library().games {
        let Some(executable) = game.executable.as_deref() else { continue };
        if game.removed || game.artwork.is_some() || game.kind() != Kind::Windows {
            continue;
        }
        if !core.scans.icon_attempts.lock().unwrap().insert(game.id.clone()) {
            continue;
        }
        let Some(artwork) = import_icon(Path::new(executable)) else { continue };
        let saved = core.store.update(|state| {
            if let Some(current) = state.game_mut(&game.id).filter(|current| current.artwork.is_none()) {
                current.artwork = Some(artwork);
            }
            Ok(())
        });
        if let Err(error) = saved {
            log::warn!("Could not save the icon of {}: {error:#}", game.name);
        }
    }
}

/// The breadth-first walk of a games folder: candidates plus problem lines. Fails when the folder
/// is missing (so nothing gets removed).
pub fn find_games(folder: &Path) -> Result<(Vec<Candidate>, Vec<String>)> {
    let start = fs::canonicalize(folder)
        .with_context(|| format!("Aperto could not find the games folder {}.", folder.display()))?;
    let mut games = Vec::new();
    let mut problems = Vec::new();
    let mut visited = HashSet::new();
    let mut queue = VecDeque::from([(start, 0)]);
    while visited.len() < MAX_FOLDERS
        && let Some((folder, depth)) = queue.pop_front()
    {
        let Ok(real) = fs::canonicalize(&folder) else { continue };
        if !visited.insert(real.clone()) {
            continue;
        }
        // The walk stops descending at a game, so a game's own `www` or bundled `app.nw` is never
        // reported as a second game.
        if application_roots(&real).iter().any(|root| root.join("package.json").exists()) {
            let review = inspect_folder(&real);
            match review.game {
                Some(game) if game.confirmed => games.push(game),
                Some(_) => {}
                None => problems.extend(review.problems),
            }
            continue;
        }
        // A Ren'Py build also holds a Windows .exe and sometimes a Mac app, all for the same game.
        // So does an RPG Maker XP–VX Ace game, which mkxp-z runs natively.
        if let Some(native) = inspect_renpy(&real).or_else(|| inspect_rgss(&real)) {
            games.push(native);
            continue;
        }
        // Nothing inside an app bundle is a separate game.
        if real.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("app")) {
            games.extend(mac::inspect_mac(&real));
            continue;
        }
        // NW.js games run natively, so a folder is only treated as a Windows game without one.
        if let Some(windows) = windows_game(&real) {
            games.push(windows);
            continue;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        let mut children: Vec<(String, bool)> = fs::read_dir(&real)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| {
                let walkable = entry.file_type().is_ok_and(|kind| kind.is_dir() || kind.is_symlink());
                (entry.file_name().to_string_lossy().into_owned(), walkable)
            })
            .collect();
        // The order decides which of two copies is the original and which the duplicate.
        children.sort_by(|a, b| model::compare_text(&a.0, &b.0));
        for (name, walkable) in children {
            if walkable && !is_skipped(&name) {
                queue.push_back((real.join(name), depth + 1));
            }
        }
    }
    Ok((games, problems))
}

/// A Windows game in `folder`. Only folders with an `.exe` at the top can hold one, and most
/// folders a walk passes through have none, so those are not inspected further.
fn windows_game(folder: &Path) -> Option<Candidate> {
    let has_exe = fs::read_dir(folder).ok()?.flatten().any(|entry| {
        Path::new(&entry.file_name()).extension().is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    });
    if has_exe { inspect_windows(folder) } else { None }
}

/// Detects the game in one folder (relink, known-game fingerprints, original icon): NW.js
/// (unconfirmed accepted), Ren'Py, RGSS, Mac, Windows.
pub fn detect_game(folder: &Path) -> Option<Candidate> {
    inspect_folder(folder)
        .game
        .or_else(|| inspect_renpy(folder))
        .or_else(|| inspect_rgss(folder))
        .or_else(|| mac::inspect_mac(folder))
        .or_else(|| windows_game(folder))
}

/// Games outside the games folder: Applications games, Mac Steam, Steam in CrossOver bottles.
/// Errors give `[]`.
pub fn installed_games() -> Vec<Candidate> {
    let mut games = mac::application_games();
    games.extend(mac::mac_steam_games());
    if Path::new(crossover::WINE).exists() {
        games.extend(crossover::bottle_steam_games());
    }
    games
}

/// Identity of one copy of a game, to skip duplicates (in memory only).
pub fn fingerprint(candidate: &Candidate) -> String {
    let read = |file: PathBuf| sha256_hex(&fs::read(file).unwrap_or_default());
    let last = |path: &Path, count: usize| {
        let path = text(path);
        let segments: Vec<&str> = path.split('/').collect();
        model::versions_in(&segments[segments.len().saturating_sub(count)..])
    };
    // Letters and digits only, so punctuation and spacing differences do not matter.
    let plain = |name: &str| {
        let lower = name.to_lowercase();
        let spaced: String = lower.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
        spaced.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let value = if candidate.kind == Kind::Mac {
        let parent = candidate.root.parent().unwrap_or(Path::new("/"));
        serde_json::json!([
            candidate.name.to_lowercase(),
            last(parent, 2),
            read(candidate.root.join("Contents/Info.plist"))
        ])
    } else if let Some(executable) = &candidate.executable {
        // Windows builds are too large to hash; the executable's name and size stand in for content.
        let size = fs::metadata(executable).map(|meta| meta.len()).unwrap_or(0);
        let file = executable.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        serde_json::json!([plain(&candidate.name), last(&candidate.folder, 3), file, size])
    } else {
        // MV/MZ editors rewrite `System.json` on every save, so separate releases differ even when
        // their folders carry no version.
        let root = &candidate.root;
        // A blank `name` and the one Aperto writes in its place at launch (detect::name_manifest)
        // count as none; a shipped name is part of the game.
        let mut manifest: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&fs::read(root.join("package.json")).unwrap_or_default()).unwrap_or_default();
        let shipped = manifest.get("name").and_then(|name| name.as_str()).filter(|name| !name.trim().is_empty());
        if shipped.is_none_or(|name| name == detect::launch_name(&manifest, root, &candidate.folder)) {
            manifest.remove("name");
        }
        serde_json::json!([
            plain(&detect::title(&manifest, root, &candidate.folder)),
            last(root, 4),
            sha256_hex(serde_json::to_string(&manifest).unwrap_or_default().as_bytes()),
            read(root.join("data/System.json")),
            read(root.join("www/data/System.json")),
        ])
    };
    sha256_hex(value.to_string().as_bytes())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::library;
    use std::sync::Arc;

    pub(crate) fn none() -> Vec<Candidate> {
        Vec::new()
    }

    pub(crate) fn open() -> (tempfile::TempDir, Arc<Aperto>, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let core = Aperto::open(&dir.path().join("data")).unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        (dir, core, base)
    }

    /// An RPG Maker MV game with its `System.json`.
    pub(crate) fn write_game(folder: &Path, system: serde_json::Value) {
        fs::create_dir_all(folder.join("data")).unwrap();
        fs::create_dir_all(folder.join("js")).unwrap();
        fs::write(folder.join("package.json"), r#"{"name":"rmmv","main":"index.html"}"#).unwrap();
        fs::write(folder.join("index.html"), "<!doctype html>").unwrap();
        fs::write(folder.join("js/rpg_core.js"), "// MV fixture").unwrap();
        fs::write(folder.join("data/System.json"), system.to_string()).unwrap();
    }

    pub(crate) fn scan(core: &Aperto, folder: &Path) -> ScanReport {
        scan_with(core, Some(folder), ScanOptions { restore_removed: false, requested: false }, none).unwrap()
    }

    fn names(core: &Aperto) -> Vec<String> {
        let mut names: Vec<String> = core.library().listed().map(|game| game.name.clone()).collect();
        names.sort();
        names
    }

    #[test]
    fn adds_each_game_once_ignores_copies_and_keeps_separate_versions() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        let moon = serde_json::json!({"gameTitle": "Moon Road", "versionId": 1});
        write_game(&shelf.join("Moon_Road_v1.0.2/Moon Road"), moon.clone());
        write_game(&shelf.join("Moon_Road_v1.0.4/Moon Road"), moon.clone());
        write_game(&shelf.join("Moon_Road_v1.0.4 (copy)/Moon Road"), moon);
        write_game(
            &shelf.join("Moon Road extracted/Moon Road"),
            serde_json::json!({"gameTitle": "Moon Road", "versionId": 9}),
        );
        // A deployed game with both a root and a www manifest is one game.
        let deployed = shelf.join("Ember Hall");
        write_game(&deployed.join("www"), serde_json::json!({"gameTitle": "Ember Hall"}));
        fs::write(deployed.join("package.json"), r#"{"name":"rmmv","main":"www/index.html"}"#).unwrap();
        let mut report = scan(&core, &shelf);
        report.added.sort();
        assert_eq!(report.added, ["Ember Hall", "Moon Road", "Moon Road v1.0.2", "Moon Road v1.0.4"]);
        let copy = text(&shelf.join("Moon_Road_v1.0.4 (copy)/Moon Road"));
        let id = core.library().games.into_iter().find(|game| game.name == "Moon Road v1.0.4").unwrap().id;
        assert_eq!(report.duplicates, [Duplicate { folder: copy, of: "Moon Road v1.0.4".into(), id }]);
        assert_eq!(scan(&core, &shelf).added, Vec::<String>::new());
        assert_eq!(core.library().games.len(), 4);
    }

    #[test]
    fn naming_a_manifest_at_launch_keeps_the_game_recognizable() {
        let (_dir, _core, base) = open();
        let game = base.join("Moon Road");
        write_game(&game, serde_json::json!({"gameTitle": "Moon Road"}));
        fs::write(game.join("package.json"), r#"{"name":"","main":"index.html"}"#).unwrap();
        let before = fingerprint(&detect_game(&game).unwrap());
        detect::name_manifest(&game, &game).unwrap();
        assert_eq!(fingerprint(&detect_game(&game).unwrap()), before);

        // Titled only by its folder.
        let game = base.join("Starfall");
        write_game(&game, serde_json::json!({}));
        fs::write(game.join("package.json"), r#"{"main":"index.html"}"#).unwrap();
        let before = fingerprint(&detect_game(&game).unwrap());
        detect::name_manifest(&game, &game).unwrap();
        assert_eq!(fingerprint(&detect_game(&game).unwrap()), before);
    }

    #[test]
    fn games_that_differ_only_in_their_shipped_names_are_not_copies() {
        let (_dir, _core, base) = open();
        // Placeholder names, so both are titled by their folder.
        let prints: Vec<String> = ["rmmv", "rmmz"]
            .iter()
            .map(|name| {
                let game = base.join(name).join("Starfall");
                fs::create_dir_all(&game).unwrap();
                fs::write(game.join("index.html"), "<!doctype html>").unwrap();
                let manifest = serde_json::json!({"name": name, "main": "index.html"});
                fs::write(game.join("package.json"), manifest.to_string()).unwrap();
                fingerprint(&detect_game(&game).unwrap())
            })
            .collect();
        assert_ne!(prints[0], prints[1]);
    }

    #[test]
    fn adds_games_installed_outside_the_games_folder_under_their_own_names() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        fs::create_dir_all(&shelf).unwrap();
        fn factorio() -> Vec<Candidate> {
            let app = PathBuf::from("/Applications/factorio-1.1.app");
            vec![Candidate {
                kind: Kind::Mac,
                executable: Some(app.clone()),
                folder: app.clone(),
                root: app,
                name: "Factorio: Space Age".into(),
                confirmed: true,
                artwork: None,
                steam: None,
                steam_app_id: None,
            }]
        }
        scan_with(&core, Some(&shelf), ScanOptions::default(), factorio).unwrap();
        assert_eq!(names(&core), ["Factorio: Space Age"]);
    }

    #[test]
    fn takes_games_whose_folders_were_deleted_out_of_the_list() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        write_game(&shelf.join("Moon Road"), serde_json::json!({"gameTitle": "Moon Road"}));
        write_game(&shelf.join("Ember Hall"), serde_json::json!({"gameTitle": "Ember Hall"}));
        scan(&core, &shelf);
        fs::remove_dir_all(shelf.join("Moon Road")).unwrap();
        assert_eq!(scan(&core, &shelf).removed, ["Moon Road"]);
        assert_eq!(names(&core), ["Ember Hall"]);
        assert_eq!(scan(&core, &shelf).removed, Vec::<String>::new());
        // Downloaded again into the same place, it comes back as a new game.
        write_game(&shelf.join("Moon Road"), serde_json::json!({"gameTitle": "Moon Road"}));
        assert_eq!(scan(&core, &shelf).added.len(), 1);
        assert_eq!(names(&core), ["Ember Hall", "Moon Road"]);
    }

    #[test]
    fn a_missing_games_folder_fails_the_scan_and_removes_nothing() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        write_game(&shelf.join("Moon Road"), serde_json::json!({"gameTitle": "Moon Road"}));
        scan(&core, &shelf);
        fs::rename(&shelf, base.join("unplugged")).unwrap();
        let options = ScanOptions::default();
        assert!(
            scan_with(&core, Some(&shelf), options, none)
                .unwrap_err()
                .to_string()
                .contains("could not find the games folder")
        );
        assert_eq!(names(&core), ["Moon Road"]);
    }

    #[test]
    fn does_not_bring_back_a_removed_game_on_a_later_scan() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        write_game(&shelf.join("Moon Road"), serde_json::json!({"gameTitle": "Moon Road"}));
        scan(&core, &shelf);
        let id = core.library().games[0].id.clone();
        library::remove(&core, &id, false, false).unwrap();
        assert_eq!(scan(&core, &shelf).added, Vec::<String>::new());
        assert_eq!(names(&core), Vec::<String>::new());
    }

    #[test]
    fn a_steam_library_inside_the_games_folder_keeps_its_games_linked_to_steam() {
        static APP: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        fn steam() -> Vec<Candidate> {
            let game = mac::inspect_mac(APP.get().unwrap()).unwrap();
            vec![Candidate { name: "Deep".into(), steam_app_id: Some("20".into()), ..game }]
        }
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        let app = shelf.join("SteamLibrary/steamapps/common/Deep/Deep.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/MacOS/Deep"), "").unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Deep</string></dict></plist>"#;
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        APP.set(app).unwrap();
        scan_with(&core, Some(&shelf), ScanOptions::default(), steam).unwrap();
        let games = core.library().games;
        assert_eq!(games.len(), 1);
        assert_eq!(
            games[0].links.as_ref().and_then(|links| links.steam.as_ref()).map(|link| link.id.as_str()),
            Some("20")
        );
    }

    #[test]
    fn walks_into_renpy_and_rgss_games_but_not_past_them() {
        let (_dir, _core, base) = open();
        let write = |root: PathBuf, files: &[&str]| {
            for name in files {
                fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
                fs::write(root.join(name), "").unwrap();
            }
        };
        let renpy = base.join("Moonlit_Garden-1.2-pc");
        write(
            renpy.clone(),
            &[
                "MoonlitGarden.py",
                "MoonlitGarden.exe",
                "renpy/__init__.py",
                "game/script.rpyc",
                "MoonlitGarden.app/Contents/Info.plist",
            ],
        );
        let rgss = base.join("Lantern Road");
        write(rgss.clone(), &["Game.exe", "Game.rgss2a"]);
        fs::write(rgss.join("Game.ini"), "[Game]\nLibrary=System\\RGSS202E.dll\nTitle=Lantern Road\nRTP=RPGVX\n")
            .unwrap();
        let (games, problems) = find_games(&base).unwrap();
        let found: Vec<_> = games.iter().map(|game| (game.kind, game.root.clone(), game.name.as_str())).collect();
        assert_eq!(found, [(Kind::Rgss, rgss, "Lantern Road"), (Kind::Renpy, renpy.clone(), "MoonlitGarden")]);
        assert_eq!(games[1].artwork, Some(renpy.join("MoonlitGarden.exe")));
        assert_eq!(problems, Vec::<String>::new());
    }
}
