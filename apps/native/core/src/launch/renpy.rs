//! Ren'Py: what a game needs and the release that runs it (spec: launch.md §4.1). Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::task::Cancel;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenpyNeeds {
    /// Python 3 build (Ren'Py 8), else 2 (Ren'Py 7).
    pub python3: bool,
    /// Exact `x.y.z` from `vc_version`, when known.
    pub exact: Option<String>,
    /// The game's own Apple Silicon lib folder (`mac-universal`, `py3-mac-universal`).
    pub own: Option<String>,
}

pub fn renpy_needs(root: &Path) -> RenpyNeeds {
    let _ = root;
    todo!("launch")
}

/// What to run: the game's own build or a downloaded release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenpyLaunch {
    /// Launch label: `Ren'Py` or `Ren'Py <v>`.
    pub runtime: String,
    /// Folder the sandbox lets it run from.
    pub folder: PathBuf,
    pub executable: PathBuf,
    pub args: Vec<String>,
}

/// Picks (and downloads once, from renpy.org with range reads) the release a game needs.
pub fn renpy_launch(core: &Aperto, root: &Path, script: &Path, cancel: &Cancel) -> Result<RenpyLaunch> {
    let _ = (core, root, script, cancel);
    todo!("launch")
}
