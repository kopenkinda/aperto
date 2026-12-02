//! The icon Explorer shows for an .exe: first icon group, largest then deepest image (spec:
//! windows.md §12). Owner: windows.

use std::path::{Path, PathBuf};

/// Writes the icon to a temp `.png` or `.ico` the caller deletes; `None` for anything unreadable.
pub fn extract_icon(exe: &Path) -> Option<PathBuf> {
    let _ = exe;
    todo!("windows")
}
