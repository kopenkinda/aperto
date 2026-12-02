//! emerladCoder's RPG Maker cheat menu, downloaded at a pinned commit (spec: metadata.md §8
//! "Cheat menu"). Owner: meta.

use super::plugins::{CHEAT_MENU, Change, PluginList, change_plugins, originally_has, rpg_maker_folder};
use crate::Aperto;
use crate::error::{Result, anyhow};
use crate::net;
use crate::store::{atomic_write, sha256_hex};
use std::fs;
use std::time::Duration;

// Its repository has no license, so Aperto downloads it when asked instead of shipping it,
// pinned to one commit and checked against these hashes.
const COMMIT: &str = "3e789f4d55846f8a4179e331397680d4165a4a21";
const FILES: [(&str, &str); 2] = [
    ("Cheat_Menu.js", "bb2a0708e9020f7101246c0a42242d888d37477b2b2a404baa0316ecc5db648c"),
    ("Cheat_Menu.css", "f9a6000d16f11c00011d32014eadf5cedd49d02883b9c7b78bedc17276b992a9"),
];

/// Adds (writing `Cheat_Menu.js`/`.css` first) or removes the cheat menu plugin.
pub fn set_cheat_menu(core: &Aperto, id: &str, hash: &str, enabled: bool) -> Result<PluginList> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    core.idle(id)?;
    let folder =
        rpg_maker_folder(&game).ok_or_else(|| anyhow!("The cheat menu works in RPG Maker MV and MZ games only."))?;
    let plugins = folder.join("js/plugins");
    if enabled {
        for (name, data) in files(core)? {
            atomic_write(&plugins.join(name), &data, 0o644, None)?;
        }
    }
    let list = change_plugins(core, &game, hash, Change::Managed { name: CHEAT_MENU, enabled })?;
    // Files the game shipped with itself stay.
    if !enabled && !originally_has(core, &game, CHEAT_MENU)? {
        for (name, _) in FILES {
            let _ = fs::remove_file(plugins.join(name));
        }
    }
    Ok(list)
}

/// The cheat menu's files, downloaded once into the data folder and verified on every use.
fn files(core: &Aperto) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let cache = core.data_dir.join("cheat-menu").join(COMMIT);
    FILES
        .iter()
        .map(|&(name, hash)| {
            let file = cache.join(name);
            if let Ok(data) = fs::read(&file)
                && sha256_hex(&data) == hash
            {
                return Ok((name, data));
            }
            let url = format!(
                "https://raw.githubusercontent.com/emerladCoder/RPG-Maker-MV-Cheat-Menu-Plugin/{COMMIT}/Cheat_Menu/www/js/plugins/{name}"
            );
            let data = net::fetch_pinned(&url, hash, "cheat menu", Duration::from_secs(30))?;
            atomic_write(&file, &data, 0o644, None)?;
            Ok((name, data))
        })
        .collect()
}
