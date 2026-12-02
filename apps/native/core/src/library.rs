//! A game's life in the library: per-game settings, remove/restore/forget, moving to the Trash,
//! startup clean-up, and relinking a moved folder. Spec: model-storage.md §8 ("update", "relink")
//! and §9. Owner: scan.
//!
//! Every command here takes the per-game lock (`core.lock(id)`) and, except renames, the idle
//! check (`core.idle(id)`).

use crate::Aperto;
use crate::error::Result;
use std::path::{Path, PathBuf};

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

/// Applies [`GameChanges`] with the Electron validation and copy.
pub fn update_game(core: &Aperto, id: &str, changes: GameChanges) -> Result<()> {
    let _ = (core, id, changes);
    todo!("scan")
}

/// Sets a game's tags (through `allowed_tags`).
pub fn set_tags(core: &Aperto, id: &str, tags: &[String]) -> Result<()> {
    let _ = (core, id, tags);
    todo!("scan")
}

/// Removes a game. `trash_folder`: uninstall through Steam for Steam installs, else move its
/// folder (and NW.js browser data) to the Trash, then forget it. Otherwise mark it removed,
/// deleting its browser data first when `delete_data`.
pub fn remove(core: &Aperto, id: &str, delete_data: bool, trash_folder: bool) -> Result<()> {
    let _ = (core, id, delete_data, trash_folder);
    todo!("scan")
}

/// The folder "Delete from disk" would move to the Trash (widened through single-entry wrapper
/// folders), or the refusal copy.
pub fn folder_to_trash(core: &Aperto, id: &str) -> Result<PathBuf> {
    let _ = (core, id);
    todo!("scan")
}

/// Brings a removed game back with its settings, tags and history.
pub fn restore_game(core: &Aperto, id: &str) -> Result<()> {
    let _ = (core, id);
    todo!("scan")
}

/// Forgets a removed game for good (no-op for listed games).
pub fn forget_game(core: &Aperto, id: &str) -> Result<()> {
    let _ = (core, id);
    todo!("scan")
}

/// Drops games, their launches and backups in one write, then deletes their data folders.
pub fn forget(core: &Aperto, ids: &[String]) -> Result<()> {
    let _ = (core, ids);
    todo!("scan")
}

/// Startup: forgets games whose folders were deleted and deletes data folders of unknown games.
/// STARTUP PATH: a no-op until the scan builder implements it.
pub fn clean_up(core: &Aperto) -> Result<()> {
    let _ = core;
    Ok(())
}

/// True only when the folder is really gone (not found), never for an unplugged `/Volumes` drive.
pub fn deleted(folder: &Path) -> bool {
    let _ = folder;
    todo!("scan")
}

/// Points a game at a folder the user picked ("Locate it").
pub fn relink(core: &Aperto, id: &str, folder: &Path) -> Result<()> {
    let _ = (core, id, folder);
    todo!("scan")
}

/// Adds the games found in a folder the user picked ("From a folder…"), restoring removed ones.
pub fn add_games_from(core: &Aperto, folder: &Path) -> Result<crate::scan::ScanReport> {
    let _ = (core, folder);
    todo!("scan")
}
