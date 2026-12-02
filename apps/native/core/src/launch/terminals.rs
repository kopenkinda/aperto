//! Terminals that open game folders (spec: launch.md §13). Owner: launch.

use crate::Aperto;
use crate::error::Result;
use crate::model::Library;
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
    let folders = [PathBuf::from("/Applications"), crate::store::home().join("Applications"), PathBuf::from("/System/Applications")];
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
    let _ = (core, id);
    todo!("launch")
}

/// Runs a `.command` script in a terminal (Warp only opens folders, so Terminal runs it).
pub fn run_script(terminal_id: &str, script: &Path) -> Result<()> {
    let _ = (terminal_id, script);
    todo!("launch")
}
