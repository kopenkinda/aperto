//! Terminals that open game folders (spec: launch.md §13). Owner: launch.

use crate::Aperto;
use crate::error::{Result, bail};
use crate::launch::run_tool;
use crate::model::{Game, Kind, Library};
use std::path::{Path, PathBuf};

/// An installed terminal: bundle id and name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub id: String,
    pub name: String,
}

/// Supported terminals, in priority order: (bundle id, name, bundle path under an Applications folder).
pub const KNOWN: [(&str, &str, &str); 4] = [
    ("com.mitchellh.ghostty", "Ghostty", "Ghostty.app"),
    ("com.googlecode.iterm2", "iTerm", "iTerm.app"),
    ("dev.warp.Warp-Stable", "Warp", "Warp.app"),
    ("com.apple.Terminal", "Terminal", "Utilities/Terminal.app"),
];

/// Installed terminals, the automatic choice first.
pub fn installed() -> Vec<Terminal> {
    let folders = [
        PathBuf::from("/Applications"),
        crate::store::home().join("Applications"),
        PathBuf::from("/System/Applications"),
    ];
    KNOWN
        .iter()
        .filter(|(_, _, bundle)| folders.iter().any(|folder| folder.join(bundle).exists()))
        .map(|(id, name, _)| Terminal { id: id.to_string(), name: name.to_string() })
        .collect()
}

/// The library's terminal if installed, else the first installed one.
pub fn chosen(library: &Library, installed: &[Terminal]) -> Option<Terminal> {
    library
        .terminal
        .as_ref()
        .and_then(|id| installed.iter().find(|terminal| &terminal.id == id))
        .or(installed.first())
        .cloned()
}

/// Opens the game's folder (its parent for Mac apps) in the chosen terminal.
pub fn open_terminal(core: &Aperto, id: &str) -> Result<()> {
    let _lock = core.lock(id)?;
    let game = core.game(id)?;
    let terminal = terminal_for(core)?;
    run_tool("/usr/bin/open", &["-b", &terminal.id, &game_folder(&game).to_string_lossy()])?;
    Ok(())
}

/// The terminal to open things in: "No supported terminal was found." without one.
pub(crate) fn terminal_for(core: &Aperto) -> Result<Terminal> {
    let Some(terminal) = chosen(&core.library(), &installed()) else {
        bail!("No supported terminal was found.");
    };
    Ok(terminal)
}

/// Where a shell opens for a game: its root, or the folder holding a Mac game's app bundle.
pub(crate) fn game_folder(game: &Game) -> PathBuf {
    let root = Path::new(&game.root);
    match game.kind() {
        Kind::Mac => root.parent().unwrap_or(root).to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// Runs a `.command` script in a terminal (Warp only opens folders, so Terminal runs it).
pub fn run_script(terminal_id: &str, script: &Path) -> Result<()> {
    let runs_scripts = ["com.mitchellh.ghostty", "com.googlecode.iterm2", "com.apple.Terminal"].contains(&terminal_id);
    let terminal = if runs_scripts { terminal_id } else { "com.apple.Terminal" };
    run_tool("/usr/bin/open", &["-b", terminal, &script.to_string_lossy()])?;
    Ok(())
}
