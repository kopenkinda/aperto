//! RPG Maker MV/MZ plugin lists, with the crash-safe backup protocol, and the getPixel fix (spec:
//! metadata.md §8). Owner: meta.

use crate::Aperto;
use crate::error::Result;
use crate::model::Game;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plugin {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// Its `js/plugins/<name>.js` is not there.
    pub missing: bool,
}

/// A game's plugin list (managed plugins left out). `hash` guards every edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginList {
    pub hash: String,
    pub plugins: Vec<Plugin>,
    pub can_restore: bool,
    /// Changed outside Aperto since its last write: editing is paused.
    pub conflict: bool,
    pub cheat_menu: bool,
}

/// `None` when the game is not an MV/MZ export.
pub fn plugins(core: &Aperto, id: &str) -> Result<Option<PluginList>> {
    let _ = (core, id);
    todo!("meta")
}

/// Turns one plugin (index in the full list) on or off.
pub fn toggle_plugin(core: &Aperto, id: &str, hash: &str, index: usize, enabled: bool) -> Result<PluginList> {
    let _ = (core, id, hash, index, enabled);
    todo!("meta")
}

/// Puts back the exact original plugins.js.
pub fn restore_plugins(core: &Aperto, id: &str, hash: &str) -> Result<PluginList> {
    let _ = (core, id, hash);
    todo!("meta")
}

/// Saves `pixelFix`, then adds or removes the fix.
pub fn set_pixel_fix(core: &Aperto, id: &str, enabled: bool) -> Result<Option<PluginList>> {
    let _ = (core, id, enabled);
    todo!("meta")
}

/// Before every NW.js launch: adds or removes the getPixel fix as the setting says (launch logs
/// failures and goes on).
pub fn apply_pixel_fix(core: &Aperto, game: &Game) -> Result<()> {
    let _ = (core, game);
    todo!("meta")
}

/// `<data>/plugin-backups/<id>/original.js` ("Show backup").
pub fn backup_file(core: &Aperto, id: &str) -> Result<PathBuf> {
    crate::store::owned_path(&core.data_dir, "plugin-backups", id).map(|folder| folder.join("original.js"))
}
