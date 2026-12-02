//! mkxp-z for RPG Maker XP–VX Ace games: downloads and per-launch settings (spec: launch.md
//! §4.2). Owner: launch. Keep test runs isolated: the data path must stay inside the data folder.

use crate::Aperto;
use crate::error::Result;
use crate::task::Cancel;
use std::path::{Path, PathBuf};

/// A prepared mkxp-z launch. Call [`MkxpLaunch::started`] once the process started (or failed),
/// which hands the shared `mkxp.json` to the next launch.
pub struct MkxpLaunch {
    pub app: PathBuf,
    pub executable: PathBuf,
    /// Extra folders the sandbox lets it read (app, Kawariki, RTP).
    pub read: Vec<PathBuf>,
    /// The game's mkxp-z data folder (sandbox write).
    pub data: PathBuf,
}

impl MkxpLaunch {
    pub fn started(self) {
        todo!("launch")
    }
}

/// Downloads mkxp-z, Kawariki and the RTP once, then writes mkxp.json for this game.
pub fn mkxp_launch(core: &Aperto, game_id: &str, root: &Path, cancel: &Cancel) -> Result<MkxpLaunch> {
    let _ = (core, game_id, root, cancel);
    todo!("launch")
}
