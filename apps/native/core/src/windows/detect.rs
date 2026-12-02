//! Finding a Windows game in a folder (spec: windows.md §3). Owner: windows.

use crate::scan::Candidate;
use std::path::Path;

/// A Windows game: its main `.exe` (Unity first, then the folder-named, then the largest), not
/// installers or helpers, never inside an `.app`.
pub fn inspect_windows(folder: &Path) -> Option<Candidate> {
    let _ = folder;
    todo!("windows")
}
