//! CrossOver: bottles, the exact wine arguments, the high resolution rule, running and stopping
//! games, and Steam inside bottles (spec: windows.md §1, §4, §6, §7, §9). Owner: windows.

use crate::Aperto;
use crate::error::Result;
use crate::model::Game;
use crate::scan::Candidate;
use std::path::{Path, PathBuf};

/// CrossOver's wine; its existence is the only "CrossOver installed" test.
pub const WINE: &str = "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine";

/// `~/Library/Application Support/CrossOver/Bottles`.
pub fn bottles_folder() -> PathBuf {
    crate::store::home().join("Library/Application Support/CrossOver/Bottles")
}

/// Bottle names (folders with `cxbottle.conf`), locale-sorted; `None` without CrossOver.
pub fn list_bottles() -> Option<Vec<String>> {
    if !Path::new(WINE).exists() {
        return None;
    }
    let mut bottles: Vec<String> = std::fs::read_dir(bottles_folder())
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().join("cxbottle.conf").exists())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    bottles.sort_by(|a, b| crate::model::compare_text(a, b));
    Some(bottles)
}

/// Whether wine runs a game or a tool (`reg.exe`, `taskkill.exe`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    Game,
    Tool,
}

/// `--bottle B --no-update` + game: `--dll winemenubuilder.exe=d` / tool: `--no-gui --cx-app`, then `args`.
pub fn wine_args(bottle: &str, args: &[String], run: Run) -> Vec<String> {
    let _ = (bottle, args, run);
    todo!("windows")
}

/// Checks CrossOver and the bottle, refuses a Retina conflict with another running game, and
/// switches the bottle's high resolution mode when needed.
pub fn prepare_bottle(core: &Aperto, game: &Game, bottle: &str) -> Result<()> {
    let _ = (core, game, bottle);
    todo!("windows")
}

/// Whether `user.reg` text has Retina mode on in the Mac Driver section.
pub fn retina_mode_in(user_reg: &str) -> bool {
    let _ = user_reg;
    todo!("windows")
}

/// Runs a Windows game's .exe in a bottle as a tracked session (CrossOver "Run Command" style).
pub fn launch_in_bottle(core: &Aperto, game: &Game, bottle: &str) -> Result<()> {
    let _ = (core, game, bottle);
    todo!("windows")
}

/// `<letter>:\<path>\` names of a Mac folder in a bottle, one per drive that contains it.
pub fn windows_folders(bottle: &str, folder: &Path) -> Vec<String> {
    let _ = (bottle, folder);
    todo!("windows")
}

/// SIGKILLs every Mac process whose command line starts with a Windows name of `folder`.
pub fn end_programs_in(bottle: &str, folder: &Path) -> Result<()> {
    let _ = (bottle, folder);
    todo!("windows")
}

/// Steam games installed inside bottles (only with CrossOver).
pub fn bottle_steam_games() -> Vec<Candidate> {
    todo!("windows")
}

/// A Windows path (`C:\…`) in a bottle as a Mac path, through `dosdevices`.
pub fn bottle_path(bottle: &str, windows_path: &str) -> Option<PathBuf> {
    let _ = (bottle, windows_path);
    todo!("windows")
}

/// Plays a Steam-in-bottle game through that bottle's Steam and follows it.
pub fn play_with_bottle_steam(core: &Aperto, game: &Game) -> Result<()> {
    let _ = (core, game);
    todo!("windows")
}

/// Asks the bottle's Steam (or Mac Steam) to uninstall a Steam game.
pub fn steam_uninstall(core: &Aperto, game: &Game) -> Result<()> {
    let _ = (core, game);
    todo!("windows")
}
