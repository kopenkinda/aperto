//! A game's life in the library: per-game settings, remove/restore/forget, moving to the Trash,
//! startup clean-up, and relinking a moved folder. Spec: model-storage.md §8 ("update", "relink")
//! and §9. Owner: scan.
//!
//! Every command here takes the per-game lock (`core.lock(id)`) and, except renames, the idle
//! check (`core.idle(id)`).

use crate::Aperto;
use crate::error::{Context, Result, anyhow, bail};
use crate::model::{self, Kind};
use crate::scan::{self, ScanOptions, within};
use crate::store::{GAME_DATA, home, owned_path};
use regex::Regex;
use std::cmp::Ordering;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// Changed settings of one game; `None` fields are left alone (the UI sends only what changed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameChanges {
    /// Trimmed, 1 to 160 chars. Allowed while the game runs.
    pub name: Option<String>,
    /// NW.js only; must be installed. A downgrade backs up the browser data first.
    pub runtime: Option<Option<String>>,
    /// Windows only; setting one clears the other.
    pub bottle: Option<Option<String>>,
    pub wrapper: Option<Option<String>>,
    pub high_resolution: Option<bool>,
    /// The flags text, one per line: `parse_flags` for NW.js, `parse_arguments` otherwise.
    pub flags: Option<String>,
    /// NW.js, Ren'Py and RGSS only.
    pub sandbox: Option<bool>,
}

const GONE: &str = "This game is no longer in the library.";

/// Applies [`GameChanges`] with the Electron validation and copy.
pub fn update_game(core: &Aperto, id: &str, changes: GameChanges) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    let kind = game.kind();
    let name = match &changes.name {
        Some(name) => {
            let name = name.trim();
            if name.is_empty() || name.encode_utf16().count() > 160 {
                bail!("Enter a display name between 1 and 160 characters.");
            }
            Some(name.to_string())
        }
        None => None,
    };
    // A renamed game can keep running; launch settings wait until it closes.
    if changes != (GameChanges { name: changes.name.clone(), ..Default::default() }) {
        core.idle(id)?;
    }
    // Mac and Windows games take plain arguments; only NW.js has runtimes and switch rules.
    let flags = match &changes.flags {
        Some(text) if kind == Kind::Nwjs => Some(model::parse_flags(text)?),
        Some(text) => Some(model::parse_arguments(text)?),
        None => None,
    };
    if changes.sandbox.is_some() && !kind.sandboxable() {
        bail!("Aperto cannot sandbox this kind of game.");
    }
    let chosen = |place: &Option<Option<String>>| {
        place.as_ref().is_some_and(|place| place.as_deref().is_some_and(|name| !name.is_empty()))
    };
    if changes.bottle.is_some() || changes.wrapper.is_some() || changes.high_resolution.is_some() {
        if kind != Kind::Windows {
            bail!("Only Windows games run in a bottle.");
        }
        if let Some(steam) = &game.steam
            && (changes.bottle.as_ref().is_some_and(|bottle| bottle.as_deref() != Some(steam.bottle.as_str()))
                || chosen(&changes.wrapper))
        {
            bail!("A Steam game runs in the bottle Steam installed it in.");
        }
    }
    if let Some(runtime) = &changes.runtime {
        if kind != Kind::Nwjs {
            bail!("Only NW.js games use a runtime.");
        }
        if let Some(version) = runtime {
            if !core.store.read(|library| library.runtimes.iter().any(|item| &item.version == version)) {
                bail!("Install this runtime before assigning it.");
            }
            // Older runtimes may corrupt the data a newer one wrote, so it is copied first.
            if let Some(current) = &game.runtime
                && model::compare_versions(version, current) == Ordering::Less
            {
                let data = owned_path(&core.data_dir, "browser-data", id)?;
                if data.exists() {
                    let backup =
                        owned_path(&core.data_dir, "browser-data-backups", id)?.join(uuid::Uuid::new_v4().to_string());
                    copy_folder(&data, &backup).context("The browser data could not be backed up.")?;
                }
            }
        }
    }
    core.store.update(|library| {
        if let Some(Some(version)) = &changes.runtime
            && !library.runtimes.iter().any(|item| &item.version == version)
        {
            bail!("The selected runtime was removed. Choose another version.");
        }
        let game = library.game_mut(id).ok_or_else(|| anyhow!(GONE))?;
        if let Some(name) = name {
            game.name = name;
        }
        if let Some(flags) = flags {
            game.flags = flags;
        }
        if let Some(sandbox) = changes.sandbox {
            game.sandbox = Some(sandbox);
        }
        // A game runs in one place, so choosing a bottle or a wrapper clears the other.
        if let Some(bottle) = &changes.bottle {
            game.bottle = bottle.clone();
        }
        if let Some(wrapper) = &changes.wrapper {
            game.wrapper = wrapper.clone();
        }
        if chosen(&changes.bottle) {
            game.wrapper = None;
        }
        if chosen(&changes.wrapper) {
            game.bottle = None;
        }
        if let Some(high_resolution) = changes.high_resolution {
            game.high_resolution = Some(high_resolution);
        }
        if let Some(runtime) = &changes.runtime {
            game.runtime = runtime.clone();
        }
        Ok(())
    })
}

/// Copies a folder, keeping links as links.
fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&source)?, &target)?;
        } else if kind.is_dir() {
            copy_folder(&source, &target)?;
        } else {
            fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

/// Sets a game's tags (through `allowed_tags`).
pub fn set_tags(core: &Aperto, id: &str, tags: &[String]) -> Result<()> {
    let _lock = core.lock(id)?;
    core.game(id)?;
    core.store.update(|library| {
        let tags = model::allowed_tags(library, tags);
        library.game_mut(id).ok_or_else(|| anyhow!(GONE))?.tags = tags;
        Ok(())
    })
}

/// Removes a game. `trash_folder`: uninstall through Steam for Steam installs (the scan forgets
/// the game once its folder is gone), else move its folder (and NW.js browser data) to the Trash
/// and forget it. Otherwise mark it removed, deleting its browser data first when `delete_data`.
pub fn remove(core: &Aperto, id: &str, delete_data: bool, trash_folder: bool) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    // Checked again here, since the library may have changed since the dialog asked.
    if trash_folder {
        // Steam asks before it uninstalls, and the user may decline; the scan forgets the game,
        // with Aperto's data for it, once Steam has actually deleted its folder.
        if model::steam_app(&game).is_some() {
            return crate::windows::crossover::steam_uninstall(core, &game);
        }
        let folder = trash_target(core, &game)?;
        // Browser data can hold saves, so it goes to the Trash too, where it can be put back.
        // It goes first, so a failure never leaves a listed game whose folder is already gone.
        let browser_data = owned_path(&core.data_dir, "browser-data", id)?;
        if browser_data.exists() {
            move_to_trash(&browser_data).context("The game's browser data could not be moved to the Trash.")?;
        }
        move_to_trash(&folder).context("The game's folder could not be moved to the Trash.")?;
        // Forgotten, so the game downloaded again is added as new rather than hidden as removed.
        forget(core, |item| item.id == id)?;
        return Ok(());
    }
    if delete_data {
        for category in ["browser-data", "browser-data-backups"] {
            remove_all(&owned_path(&core.data_dir, category, id)?)?;
        }
    }
    core.store.update(|library| {
        library.game_mut(id).ok_or_else(|| anyhow!(GONE))?.removed = true;
        Ok(())
    })
}

/// Moves a file or folder to the Trash through NSFileManager, as Electron's shell.trashItem: the
/// default asks Finder through AppleScript, which needs the "control Finder" permission.
fn move_to_trash(path: &Path) -> std::result::Result<(), trash::Error> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos as _};
    let mut trash = trash::TrashContext::default();
    trash.set_delete_method(DeleteMethod::NsFileManager);
    trash.delete(path)
}

/// Deletes a file or folder; one that is already gone is fine.
fn remove_all(path: &Path) -> std::io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// The folder "Delete from disk" would move to the Trash (widened through single-entry wrapper
/// folders), or the refusal copy.
pub fn folder_to_trash(core: &Aperto, id: &str) -> Result<PathBuf> {
    let _lock = core.lock(id)?;
    trash_target(core, &core.game(id)?)
}

/// The game's own folder, widened through wrapper folders that hold nothing else, as an extracted
/// archive often leaves (`Game-v1.2/Game/`), but never to the games folder itself. Refuses folders
/// that hold the games folder, the home folder, or another game.
fn trash_target(core: &Aperto, game: &model::Game) -> Result<PathBuf> {
    // Game folders are stored resolved, so the games folder is compared resolved too.
    let library = core.library();
    let top = library.games_folder.as_ref().map(|setting| {
        fs::canonicalize(setting).map(|top| top.to_string_lossy().into_owned()).unwrap_or(setting.clone())
    });
    let mut target = PathBuf::from(&game.folder);
    while let Some(top) = &top
        && let Some(parent) = target.parent().map(|parent| parent.to_string_lossy().into_owned())
        && within(&parent, top)
        && &parent != top
    {
        let siblings = fs::read_dir(&parent)
            .map(|entries| entries.flatten().filter(|entry| entry.file_name() != ".DS_Store").count());
        if siblings.ok() != Some(1) {
            break;
        }
        target = PathBuf::from(parent);
    }
    check_trash(&library, top.as_deref(), &target, &game.id)?;
    Ok(target)
}

/// Refuses to move `target` to the Trash when it holds a listed game other than `except`, the
/// games folder (`top`, resolved), or the home folder.
fn check_trash(library: &model::Library, top: Option<&str>, target: &Path, except: &str) -> Result<()> {
    let target_text = target.to_string_lossy();
    let other = library.listed().find(|other| other.id != except && within(&other.folder, &target_text));
    if let Some(other) = other {
        bail!("The game's folder also holds {}, so Aperto will not move it to the Trash.", other.name);
    }
    let holds_games_folder = top.is_some_and(|top| within(top, &target_text));
    if target.parent().is_none() || within(&home().to_string_lossy(), &target_text) || holds_games_folder {
        bail!("Aperto will not move this folder to the Trash. Remove it in Finder instead.");
    }
    Ok(())
}

/// "Move the old version to the Trash" after an update (the user's choice only): moves the old
/// copy's folder to the Trash and forgets the removed record that kept scans from adding it back.
pub fn trash_old_copy(core: &Aperto, folder: &Path) -> Result<()> {
    let library = core.library();
    let top = library.games_folder.as_ref().and_then(|top| fs::canonicalize(top).ok());
    check_trash(&library, top.as_ref().map(|top| top.to_string_lossy()).as_deref(), folder, "")?;
    move_to_trash(folder).context("The old version could not be moved to the Trash.")?;
    let text = folder.to_string_lossy();
    forget(core, |game| game.removed && within(&game.folder, &text))?;
    Ok(())
}

/// Brings a removed game back with its settings, tags and history.
pub fn restore_game(core: &Aperto, id: &str) -> Result<()> {
    let _lock = core.lock(id)?;
    let library = core.library();
    let Some(game) = library.game(id).filter(|game| game.removed) else {
        bail!("This game is not in the removed games.");
    };
    if !Path::new(&game.root).exists() {
        bail!("{}'s folder is gone, so it cannot come back.", game.name);
    }
    if library.listed().any(|other| other.root == game.root) {
        bail!("{}'s folder is in the library again as another game.", game.name);
    }
    core.store.update(|library| {
        library.game_mut(id).ok_or_else(|| anyhow!(GONE))?.removed = false;
        Ok(())
    })
}

/// Forgets a removed game for good (no-op for listed games).
pub fn forget_game(core: &Aperto, id: &str) -> Result<()> {
    let _lock = core.lock(id)?;
    if core.store.read(|library| library.game(id).is_some_and(|game| game.removed)) {
        // Checked again when written: an import may have brought it back meanwhile.
        forget(core, |game| game.id == id && game.removed)?;
    }
    Ok(())
}

/// Drops the games `which` picks in the library as it is when written, with their launches and
/// backups, in one write, then deletes their data folders. Returns their ids.
pub fn forget(core: &Aperto, which: impl Fn(&model::Game) -> bool) -> Result<Vec<String>> {
    let ids = core.store.update(|library| {
        let ids: Vec<String> = library.games.iter().filter(|game| which(game)).map(|game| game.id.clone()).collect();
        library.games.retain(|game| !ids.contains(&game.id));
        library.launches.retain(|launch| !ids.contains(&launch.game_id));
        library.backups.retain(|backup| !ids.contains(&backup.game_id));
        Ok(ids)
    })?;
    for id in &ids {
        for category in GAME_DATA {
            let removed = owned_path(&core.data_dir, category, id).and_then(|folder| Ok(remove_all(&folder)?));
            if let Err(error) = removed {
                log::warn!("Could not delete a game's data: {error:#}");
            }
        }
    }
    Ok(ids)
}

/// Startup: forgets games whose folders were deleted and deletes data folders of unknown games.
/// STARTUP PATH: must never panic. Cleaning up first means a game deleted while Aperto was closed
/// and downloaded again is added as new by the scan.
pub fn clean_up(core: &Aperto) -> Result<()> {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-f0-9-]{36}$").unwrap());
    let vanished: Vec<String> =
        core.library().games.into_iter().filter(|game| deleted(Path::new(&game.folder))).map(|game| game.id).collect();
    if !vanished.is_empty() {
        forget(core, |game| vanished.contains(&game.id) && deleted(Path::new(&game.folder)))?;
    }
    // Removed games count as known, so their data stays.
    let known: Vec<String> = core.library().games.into_iter().map(|game| game.id).collect();
    for category in GAME_DATA {
        for entry in fs::read_dir(core.data_dir.join(category)).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if ID.is_match(&name)
                && !known.contains(&name)
                && let Err(error) = remove_all(&entry.path())
            {
                log::warn!("Could not delete leftover game data: {error}");
            }
        }
    }
    Ok(())
}

/// True only when the folder is really gone (not found), never for an unplugged `/Volumes` drive.
pub fn deleted(folder: &Path) -> bool {
    static VOLUME: LazyLock<Regex> = LazyLock::new(|| Regex::new("^/Volumes/[^/]+").unwrap());
    let text = folder.to_string_lossy();
    if let Some(volume) = VOLUME.find(&text)
        && !Path::new(volume.as_str()).exists()
    {
        return false;
    }
    // Only "not found" counts; a folder Aperto may not read is still there.
    fs::symlink_metadata(folder).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// Points a game at a folder the user picked ("Locate it").
pub fn relink(core: &Aperto, id: &str, folder: &Path) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    let candidate = relink_candidate(core, &game, folder)?;
    point_at(core, id, &candidate, None)
}

/// The game of `game`'s kind in `folder`, unless another game has it.
fn relink_candidate(core: &Aperto, game: &model::Game, folder: &Path) -> Result<scan::Candidate> {
    let Some(candidate) = scan::detect_game(folder).filter(|candidate| candidate.kind == game.kind()) else {
        bail!("No {} was found there.", game.kind().game_label());
    };
    let root = candidate.root.to_string_lossy();
    if core.store.read(|library| library.games.iter().any(|other| other.id != game.id && other.root == root)) {
        bail!("That folder already belongs to another game reference.");
    }
    Ok(candidate)
}

/// Points game `id` at `candidate`, adding `old_copy` in the same write.
fn point_at(core: &Aperto, id: &str, candidate: &scan::Candidate, old_copy: Option<model::Game>) -> Result<()> {
    core.store.update(|library| {
        let game = library.game_mut(id).ok_or_else(|| anyhow!(GONE))?;
        game.folder = candidate.folder.to_string_lossy().into_owned();
        game.root = candidate.root.to_string_lossy().into_owned();
        if let Some(executable) = &candidate.executable {
            game.executable = Some(executable.to_string_lossy().into_owned());
        }
        if let Some(old_copy) = &old_copy
            && !library.games.iter().any(|other| other.root == old_copy.root)
        {
            library.games.push(old_copy.clone());
        }
        Ok(())
    })
}

/// Updates a game to a newer copy the user asked for (itch.io "Update"): copies the saves the new
/// copy lacks from the old one, then points the game at the new copy, keeping its id, settings,
/// tags, history, links and artwork. The old copy stays on disk, recorded as a removed game so
/// scans do not add it back. Returns the old copy's folder, widened as "Delete from disk" would.
pub fn update_to_copy(core: &Aperto, id: &str, folder: &Path) -> Result<PathBuf> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    let candidate = relink_candidate(core, &game, folder)?;
    let old = trash_target(core, &game).unwrap_or_else(|_| PathBuf::from(&game.folder));
    copy_saves(Path::new(&game.folder), &candidate.folder)
        .context("The saves could not be copied to the new version.")?;
    let old_copy = scan::new_game_in(core, Path::new(&game.folder)).map(|copy| model::Game { removed: true, ..copy });
    point_at(core, id, &candidate, old_copy)?;
    Ok(old)
}

/// Copies the saves kept inside a game's folder into a newer copy's, never replacing a file the
/// newer copy has: RPG Maker MV/MZ `www/save` and `save`, Ren'Py `game/saves`, and RPG Maker
/// XP–VX Ace `Save*.rxdata`/`.rvdata`/`.rvdata2` beside the game. Nothing else.
fn copy_saves(old: &Path, new: &Path) -> std::io::Result<()> {
    static RGSS_SAVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^save.*\.(rxdata|rvdata2?)$").unwrap());
    fn merge(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let (source, target) = (entry.path(), to.join(entry.file_name()));
            let kind = entry.file_type()?;
            if kind.is_dir() {
                merge(&source, &target)?;
            } else if kind.is_file() && fs::symlink_metadata(&target).is_err() {
                fs::copy(&source, &target)?;
            }
        }
        Ok(())
    }
    for folder in ["www/save", "save", "game/saves"] {
        if old.join(folder).is_dir() {
            merge(&old.join(folder), &new.join(folder))?;
        }
    }
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let target = new.join(entry.file_name());
        if RGSS_SAVE.is_match(&entry.file_name().to_string_lossy())
            && entry.file_type()?.is_file()
            && fs::symlink_metadata(&target).is_err()
        {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Adds the games found in a folder the user picked ("From a folder…"), restoring removed ones.
/// Returns the folders in it that look like listed games, for the UI to ask about.
pub fn add_games_from(core: &Aperto, folder: &Path) -> Result<Vec<LookAlike>> {
    add_from(core, folder, scan::installed_games)
}

/// [`add_games_from`] with the games installed outside the folder supplied (tests).
fn add_from(core: &Aperto, folder: &Path, installed: fn() -> Vec<scan::Candidate>) -> Result<Vec<LookAlike>> {
    let options = ScanOptions { restore_removed: true, requested: true };
    let report = scan::scan_with(core, Some(folder), options, installed)?;
    let top = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf()).to_string_lossy().into_owned();
    let library = core.library();
    Ok(report
        .duplicates
        .iter()
        .filter(|copy| within(&copy.folder, &top))
        .filter_map(|copy| LookAlike::of(copy, &library, None))
        .collect())
}

/// A folder the user brought in (From a folder…, Unarchive, a store download) that looks like a
/// listed game: same name, version and game data. Scans skip it; the UI asks instead whether it
/// updates that game ([`update_from`]) or is added on its own ([`add_separately`]). Also the
/// error unarchiving and downloading return, so the UI can downcast it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookAlike {
    /// The game's folder inside what was brought in.
    pub folder: PathBuf,
    pub game_id: String,
    pub game_name: String,
    /// The Press archive it came from, recorded on the game that gets the folder.
    pub source_archive: Option<PathBuf>,
}

impl LookAlike {
    /// The question about a copy a scan skipped; `None` when the game it copies was removed (the
    /// callers keep their own message for that).
    pub(crate) fn of(copy: &scan::Duplicate, library: &model::Library, source_archive: Option<&Path>) -> Option<Self> {
        let game = library.game(&copy.id).filter(|game| !game.removed)?;
        Some(Self {
            folder: PathBuf::from(&copy.folder),
            game_id: game.id.clone(),
            game_name: game.name.clone(),
            source_archive: source_archive.map(Path::to_path_buf),
        })
    }
}

impl std::fmt::Display for LookAlike {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let folder = self.folder.file_name().unwrap_or_default().to_string_lossy();
        write!(f, "{folder} looks like {}, which is already in your library.", self.game_name)
    }
}

impl std::error::Error for LookAlike {}

/// "Update <Game>": points the game at the new folder, keeping its id, settings, tags, history
/// and artwork; the old folder is left as it is. Returns the game's id.
pub fn update_from(core: &Aperto, look: &LookAlike) -> Result<String> {
    relink(core, &look.game_id, &look.folder)?;
    if let Some(archive) = &look.source_archive {
        core.store.update(|library| {
            library.game_mut(&look.game_id).ok_or_else(|| anyhow!(GONE))?.source_archive =
                Some(archive.to_string_lossy().into_owned());
            Ok(())
        })?;
        scan::refresh_archives(core);
    }
    Ok(look.game_id.clone())
}

/// "Add as a separate game": adds the new folder as a game of its own. Returns its id.
pub fn add_separately(core: &Aperto, look: &LookAlike) -> Result<String> {
    let Some(mut game) = scan::new_game_in(core, &look.folder) else {
        bail!("Aperto found no game it can run in {}.", look.folder.display());
    };
    game.source_archive = look.source_archive.as_ref().map(|archive| archive.to_string_lossy().into_owned());
    let id = game.id.clone();
    core.store.update(|library| {
        if library.games.iter().any(|other| other.root == game.root) {
            bail!("That folder already belongs to another game reference.");
        }
        library.games.push(game);
        Ok(())
    })?;
    scan::refresh_archives(core);
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::tests::{open, scan, write_game};

    /// "From a folder…" without the games installed on this Mac.
    fn import(core: &Aperto, folder: &Path) -> model::Game {
        let options = ScanOptions { restore_removed: true, requested: true };
        scan::scan_with(core, Some(folder), options, scan::tests::none).unwrap();
        core.library().listed().next().unwrap().clone()
    }

    fn removed_games(core: &Aperto) -> Vec<String> {
        let library = core.library();
        library
            .games
            .iter()
            .filter(|game| game.removed && Path::new(&game.root).exists())
            .map(|game| game.id.clone())
            .collect()
    }

    #[test]
    fn persists_records_ignores_repeat_imports_and_reconnects_retained_data_on_re_import() {
        let (dir, core, base) = open();
        let folder = base.join("The Quiet Valley");
        write_game(&folder, serde_json::json!({}));
        let game = import(&core, &folder);
        assert_eq!(game.name, "The Quiet Valley");
        set_tags(&core, &game.id, &["Adventure".into(), " adventure ".into()]).unwrap();
        crate::settings::set_favorite(&core, &game.id, true).unwrap();
        let browser_data = owned_path(&core.data_dir, "browser-data", &game.id).unwrap();
        fs::create_dir_all(&browser_data).unwrap();
        fs::write(browser_data.join("save.json"), "save").unwrap();
        import(&core, &folder);
        assert_eq!(core.library().games.len(), 1);
        remove(&core, &game.id, false, false).unwrap();
        assert_eq!(core.library().listed().count(), 0);
        assert_eq!(import(&core, &folder).id, game.id);
        assert_eq!(fs::read_to_string(browser_data.join("save.json")).unwrap(), "save");
        let reopened = Aperto::open(&dir.path().join("data")).unwrap().library();
        assert_eq!(
            (reopened.games[0].tags.clone(), reopened.games[0].is_favorite()),
            (vec!["adventure".to_string()], true)
        );
    }

    #[test]
    fn lists_removed_games_restores_them_with_their_settings_and_forgets_them_for_good() {
        let (_dir, core, base) = open();
        write_game(&base.join("The Quiet Valley"), serde_json::json!({}));
        let game = import(&core, &base.join("The Quiet Valley"));
        set_tags(&core, &game.id, &["rpg".into()]).unwrap();
        remove(&core, &game.id, false, false).unwrap();
        assert_eq!(removed_games(&core), std::slice::from_ref(&game.id));
        restore_game(&core, &game.id).unwrap();
        assert_eq!(core.game(&game.id).unwrap().tags, ["rpg"]);
        assert_eq!(removed_games(&core), Vec::<String>::new());
        assert_eq!(restore_game(&core, &game.id).unwrap_err().to_string(), "This game is not in the removed games.");
        remove(&core, &game.id, false, false).unwrap();
        forget_game(&core, &game.id).unwrap();
        assert!(core.library().games.is_empty());
    }

    #[test]
    fn deletes_browser_data_only_when_selected_and_keeps_saves_and_plugin_backups() {
        let (_dir, core, base) = open();
        let folder = base.join("The Quiet Valley");
        write_game(&folder, serde_json::json!({}));
        let game = import(&core, &folder);
        let data = |category: &str| owned_path(&core.data_dir, category, &game.id).unwrap();
        fs::create_dir_all(data("browser-data")).unwrap();
        fs::create_dir_all(data("plugin-backups")).unwrap();
        fs::write(data("plugin-backups").join("original.js"), "plugins").unwrap();
        fs::write(folder.join("save.json"), "original save").unwrap();
        remove(&core, &game.id, true, false).unwrap();
        assert!(!data("browser-data").exists());
        assert!(data("plugin-backups").join("original.js").exists());
        assert_eq!(fs::read_to_string(folder.join("save.json")).unwrap(), "original save");
    }

    #[test]
    fn cleans_up_on_start_forgetting_games_deleted_meanwhile_and_their_leftover_data() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        write_game(&shelf.join("Moon Road"), serde_json::json!({"gameTitle": "Moon Road"}));
        scan(&core, &shelf);
        let moon = core.library().games[0].id.clone();
        let orphan = owned_path(&core.data_dir, "browser-data", "00000000-0000-4000-8000-000000000000").unwrap();
        let kept = owned_path(&core.data_dir, "browser-data", &moon).unwrap();
        fs::create_dir_all(&orphan).unwrap();
        fs::create_dir_all(&kept).unwrap();
        clean_up(&core).unwrap();
        assert!(!orphan.exists());
        assert!(kept.exists());
        fs::remove_dir_all(shelf.join("Moon Road")).unwrap();
        clean_up(&core).unwrap();
        assert!(core.library().games.is_empty());
        assert!(!kept.exists());
    }

    #[test]
    fn a_game_on_an_unplugged_drive_is_not_deleted() {
        assert!(!deleted(Path::new("/Volumes/Aperto Test Drive That Is Not Here/Games/Moon Road")));
        assert!(deleted(Path::new("/tmp/aperto-test-folder-that-is-not-here")));
        assert!(!deleted(Path::new("/tmp")));
    }

    #[test]
    fn trashes_a_games_folder_with_its_archive_wrapper_but_never_the_games_folder() {
        let (_dir, core, base) = open();
        let shelf = base.join("shelf");
        write_game(&shelf.join("Ember_Road-v1/Ember Road"), serde_json::json!({"gameTitle": "Ember Road"}));
        write_game(&shelf.join("Ash"), serde_json::json!({"gameTitle": "Ash"}));
        fs::write(shelf.join("Ash/notes.txt"), "z").unwrap();
        crate::settings::set_games_folder(&core, Some(shelf.to_string_lossy().into_owned())).unwrap();
        scan(&core, &shelf);
        let named = |name: &str| core.library().games.iter().find(|game| game.name.starts_with(name)).unwrap().clone();
        assert_eq!(folder_to_trash(&core, &named("Ember").id).unwrap(), shelf.join("Ember_Road-v1"));
        assert_eq!(folder_to_trash(&core, &named("Ash").id).unwrap(), shelf.join("Ash"));
        // A game sitting directly in the games folder would take every other game with it.
        let ember = named("Ember");
        crate::settings::set_games_folder(&core, Some(ember.folder.clone())).unwrap();
        assert!(folder_to_trash(&core, &ember.id).unwrap_err().to_string().contains("will not move"));
    }

    /// Moon Road in the library with a tag and a launch, and a copy of it brought in with "From a
    /// folder…": the question about the copy.
    fn look_alike(core: &Aperto, base: &Path) -> (model::Game, LookAlike) {
        let moon = serde_json::json!({"gameTitle": "Moon Road"});
        write_game(&base.join("old/Moon Road"), moon.clone());
        let game = import(core, &base.join("old"));
        set_tags(core, &game.id, &["rpg".into()]).unwrap();
        let launch = serde_json::json!({"id": "l1", "gameId": game.id, "runtime": "0.90.0",
            "startedAt": "2026-01-01T00:00:00.000Z", "flags": [], "endedAt": "2026-01-01T01:00:00.000Z",
            "outcome": "ended", "detail": "", "log": ""});
        core.store
            .update(|library| {
                library.launches.push(serde_json::from_value(launch).unwrap());
                Ok(())
            })
            .unwrap();
        write_game(&base.join("new/Moon Road"), moon);
        let looks = add_from(core, &base.join("new"), scan::tests::none).unwrap();
        let folder = base.join("new/Moon Road");
        let expected =
            LookAlike { folder, game_id: game.id.clone(), game_name: "Moon Road".into(), source_archive: None };
        assert_eq!(looks, std::slice::from_ref(&expected));
        assert_eq!(expected.to_string(), "Moon Road looks like Moon Road, which is already in your library.");
        (core.game(&game.id).unwrap(), expected)
    }

    #[test]
    fn asking_about_a_look_alike_changes_nothing() {
        let (_dir, core, base) = open();
        let (game, _) = look_alike(&core, &base);
        assert_eq!(core.library().games, [game]);
        assert!(base.join("old/Moon Road/package.json").exists() && base.join("new/Moon Road/package.json").exists());
    }

    #[test]
    fn updating_a_game_from_a_look_alike_keeps_it_and_points_it_at_the_new_folder() {
        let (_dir, core, base) = open();
        let (game, look) = look_alike(&core, &base);
        assert_eq!(update_from(&core, &look).unwrap(), game.id);
        let library = core.library();
        assert_eq!(library.games.len(), 1);
        let updated = &library.games[0];
        assert_eq!((&updated.id, &updated.tags), (&game.id, &game.tags));
        assert_eq!(updated.folder, base.join("new/Moon Road").to_string_lossy());
        assert_eq!(library.launches.len(), 1);
        assert!(base.join("old/Moon Road/package.json").exists());
    }

    #[test]
    fn updating_from_an_unarchived_look_alike_records_its_archive() {
        let (_dir, core, base) = open();
        let (game, look) = look_alike(&core, &base);
        let archive = base.join("Moon Road.zip");
        update_from(&core, &LookAlike { source_archive: Some(archive.clone()), ..look }).unwrap();
        assert_eq!(core.game(&game.id).unwrap().source_archive.as_deref(), Some(archive.to_str().unwrap()));
    }

    #[test]
    fn a_look_alike_can_be_added_as_a_separate_game() {
        let (_dir, core, base) = open();
        let (game, look) = look_alike(&core, &base);
        let id = add_separately(&core, &look).unwrap();
        assert_ne!(id, game.id);
        assert_eq!(core.game(&game.id).unwrap(), game);
        assert_eq!(core.game(&id).unwrap().folder, base.join("new/Moon Road").to_string_lossy());
        assert_eq!(core.library().listed().count(), 2);
    }

    #[test]
    fn copies_saves_the_new_copy_lacks_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        let files = [
            ("www/save/file1.rpgsave", "mv"),
            ("save/global.rmmzsave", "old global"),
            ("game/saves/1-1-LT1.save", "renpy"),
            ("Save01.rvdata2", "vx ace"),
            ("Save2.rxdata", "xp"),
            ("www/data/System.json", "game data"),
            ("notes.txt", "notes"),
        ];
        for (file, text) in files {
            fs::create_dir_all(old.join(file).parent().unwrap()).unwrap();
            fs::write(old.join(file), text).unwrap();
        }
        fs::create_dir_all(new.join("save")).unwrap();
        fs::write(new.join("save/global.rmmzsave"), "new global").unwrap();
        copy_saves(&old, &new).unwrap();
        let read = |file: &str| fs::read_to_string(new.join(file)).ok();
        assert_eq!(read("www/save/file1.rpgsave").as_deref(), Some("mv"));
        assert_eq!(read("save/global.rmmzsave").as_deref(), Some("new global"));
        assert_eq!(read("game/saves/1-1-LT1.save").as_deref(), Some("renpy"));
        assert_eq!(read("Save01.rvdata2").as_deref(), Some("vx ace"));
        assert_eq!(read("Save2.rxdata").as_deref(), Some("xp"));
        assert_eq!((read("www/data/System.json"), read("notes.txt")), (None, None));
    }

    #[test]
    fn keeps_launch_arguments_as_written_and_refuses_a_runtime_for_other_kinds() {
        let (_dir, core, base) = open();
        // A Ren'Py game: plain arguments like Windows games, and no icon to import.
        let folder = base.join("Lantern Road");
        for part in ["renpy", "game"] {
            fs::create_dir_all(folder.join(part)).unwrap();
        }
        fs::write(folder.join("Lantern.py"), "").unwrap();
        fs::write(folder.join("Lantern.sh"), "").unwrap();
        let game = import(&core, &folder);
        let flags = "-screen-fullscreen\n0\n-popupwindow";
        update_game(&core, &game.id, GameChanges { flags: Some(flags.into()), ..Default::default() }).unwrap();
        let runtime = GameChanges { runtime: Some(None), ..Default::default() };
        assert_eq!(update_game(&core, &game.id, runtime).unwrap_err().to_string(), "Only NW.js games use a runtime.");
        let bottle = GameChanges { bottle: Some(Some("Steam".into())), ..Default::default() };
        assert_eq!(
            update_game(&core, &game.id, bottle).unwrap_err().to_string(),
            "Only Windows games run in a bottle."
        );
        assert_eq!(core.game(&game.id).unwrap().flags, ["-screen-fullscreen", "0", "-popupwindow"]);
    }
}
