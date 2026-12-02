//! `aperto://play/<id>` links and Spotlight shortcuts (spec: launch.md §10). Owner: launch.

use crate::Aperto;
use crate::error::Result;
use std::path::PathBuf;

/// `aperto://play/<id>`.
pub fn play_link(id: &str) -> String {
    format!("aperto://play/{id}")
}

/// The game id of a play link (trailing slash allowed, case-insensitive, UUID only).
pub fn parse_link(url: &str) -> Option<String> {
    let _ = url;
    todo!("launch")
}

/// Makes `~/Applications/Aperto Games/<name>.app` that opens the play link; returns its path
/// (the app reveals it in Finder).
pub fn create_shortcut(core: &Aperto, id: &str) -> Result<PathBuf> {
    let _ = (core, id);
    todo!("launch")
}
