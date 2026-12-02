//! Archived games via Press's 7zz (PLAN "archived games via Press"; spec f95-press.md Part 2).
//! Owner: scan.
//!
//! Archives at the top of the games folder show as archived entries when Press is installed.
//! Unarchiving lists the archive first (rejecting absolute paths, `..`, and links), extracts into
//! a temporary dot-folder inside the games folder with `-snld20`, checks links stay inside, then
//! renames to a free name beside the archive and rescans. Passwords go to 7zz on stdin, never in
//! argv, and are never stored.

use crate::error::Result;
use crate::task::{Cancel, OnProgress};
use crate::Aperto;
use std::path::{Path, PathBuf};

/// `7zz` inside Press.app in `/Applications` or `~/Applications`.
pub fn press_binary() -> Option<PathBuf> {
    todo!("scan")
}

/// An archive that can be unarchived (first volume of a multipart set only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedEntry {
    pub path: PathBuf,
    /// Archive stem without volume suffixes, cleaned like a game name.
    pub name: String,
}

/// Archives at the top level of `games_folder`, minus those a library game records as its source.
pub fn list_archives(core: &Aperto, games_folder: &Path) -> Vec<ArchivedEntry> {
    let _ = (core, games_folder);
    todo!("scan")
}

/// Whether a file name is an archive's first volume (`.zip`, `.7z`, `.rar`, `.7z.001`,
/// `.zip.001`, `.part1.rar`), case-insensitive.
pub fn is_first_volume(file_name: &str) -> bool {
    let _ = file_name;
    todo!("scan")
}

/// 7zz needs a password the caller did not give, or the one given was wrong. The UI asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasswordNeeded;

impl std::fmt::Display for PasswordNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This archive needs a password.")
    }
}

impl std::error::Error for PasswordNeeded {}

/// Extracts `archive` beside it and rescans; returns the new folder. Fails with
/// [`PasswordNeeded`] when a password is needed or wrong; cancel leaves nothing behind.
pub fn unarchive(
    core: &Aperto,
    archive: &Path,
    password: Option<&str>,
    cancel: &Cancel,
    on_progress: OnProgress,
) -> Result<PathBuf> {
    let _ = (core, archive, password, cancel, on_progress);
    todo!("scan")
}
