//! Detection of NW.js, Ren'Py and RPG Maker XP–VX Ace (RGSS) games. Spec: scan.md §3.
//! Owner: scan. (Windows: `windows::detect`; Mac apps: `scan::mac`.)

use super::Candidate;
use crate::error::Result;
use std::path::Path;

/// Result of looking at a folder's NW.js application roots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NwjsInspection {
    pub game: Option<Candidate>,
    /// `"{root relative to folder}: {error}"`.
    pub problems: Vec<String>,
}

/// Tries `folder`, `www`, `package.nw`, `Contents/Resources/app.nw`; the first valid root wins.
pub fn inspect_folder(folder: &Path) -> NwjsInspection {
    let _ = folder;
    todo!("scan")
}

/// Validates one NW.js root's manifest and entry (errors carry the Electron copy, such as
/// "package.json needs a local main entry."). Launch calls this before every NW.js start.
pub fn inspect_root(folder: &Path, root: &Path) -> Result<Candidate> {
    let _ = (folder, root);
    todo!("scan")
}

/// Gives a manifest without a `name` one (slug of the game name), keeping the file's bytes
/// otherwise. Called at NW.js launch.
pub fn name_manifest(root: &Path, game_name: &str) -> Result<()> {
    let _ = (root, game_name);
    todo!("scan")
}

/// A Ren'Py game (`renpy/` and `game/` folders plus a launcher `.py`).
pub fn inspect_renpy(folder: &Path) -> Option<Candidate> {
    let _ = folder;
    todo!("scan")
}

/// What an RGSS game's `.ini` and data say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgssGame {
    /// 1 (XP), 2 (VX), 3 (VX Ace).
    pub version: u8,
    /// `Standard`, `RPGVX` or `RPGVXAce` when the game names an RTP.
    pub rtp: Option<String>,
    /// The `.ini`/`.exe` stem.
    pub exec_name: String,
    pub title: Option<String>,
}

/// Reads an RGSS game in `root`; `None` when it is not one (WOLF RPG games stay Windows games).
pub fn rgss_game(root: &Path) -> Option<RgssGame> {
    let _ = root;
    todo!("scan")
}

/// An RPG Maker XP–VX Ace game, run natively with mkxp-z.
pub fn inspect_rgss(folder: &Path) -> Option<Candidate> {
    let _ = folder;
    todo!("scan")
}

/// Files the walk should not descend into or report.
pub fn is_skipped(name: &str) -> bool {
    name.starts_with('.') || name == "node_modules" || name == "__MACOSX"
}

