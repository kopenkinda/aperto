//! emerladCoder's RPG Maker cheat menu, downloaded at a pinned commit (spec: metadata.md §8
//! "Cheat menu"). Owner: meta.

use super::plugins::PluginList;
use crate::Aperto;
use crate::error::Result;

/// Adds (writing `Cheat_Menu.js`/`.css` first) or removes the cheat menu plugin.
pub fn set_cheat_menu(core: &Aperto, id: &str, hash: &str, enabled: bool) -> Result<PluginList> {
    let _ = (core, id, hash, enabled);
    todo!("meta")
}
