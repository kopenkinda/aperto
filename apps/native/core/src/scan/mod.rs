//! Finding games: the games-folder walk, detection per kind, games installed outside it,
//! identity and duplicates, and what a scan writes. Spec: spec/scan.md. Owner: scan.

pub mod archives;
pub mod detect;
pub mod mac;
pub mod names;
pub mod steam;

use crate::Aperto;
use crate::error::Result;
use crate::model::{Kind, SteamInstall};
use archives::ArchivedEntry;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A game found on disk, before it is in the library. Paths are realpath-resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    /// `.exe`, `.app`, Ren'Py `<base>.py`, RGSS `<exec>.ini`; `None` for NW.js.
    pub executable: Option<PathBuf>,
    pub folder: PathBuf,
    pub root: PathBuf,
    pub name: String,
    /// NW.js/RPG Maker files corroborate the manifest (the walk only adds confirmed NW.js games).
    pub confirmed: bool,
    /// Icon source to import (png/jpg/webp, `.icns`, or `.exe`); never stored as is.
    pub artwork: Option<PathBuf>,
    /// Steam inside a CrossOver bottle.
    pub steam: Option<SteamInstall>,
    /// Mac game installed by Mac Steam.
    pub steam_app_id: Option<String>,
}

/// What the last scan did (runtime only; the scan summary toast).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub folder: String,
    pub finished_at: String,
    /// Started by the user, not on launch or focus.
    pub requested: bool,
    /// Names of games added or restored.
    pub added: Vec<String>,
    /// Names of listed games whose folders were deleted (forgotten).
    pub removed: Vec<String>,
    pub duplicates: Vec<Duplicate>,
    /// `"{path}: {reason}"` lines.
    pub problems: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Duplicate {
    pub folder: String,
    /// Name of the library game it copies.
    pub of: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanOptions {
    /// Bring back removed games found there ("From a folder…" only).
    pub restore_removed: bool,
    pub requested: bool,
}

/// Runtime scan state in [`Aperto::scans`]. Scans run one at a time (`serial`).
#[derive(Debug, Default)]
pub struct Scans {
    pub serial: Mutex<()>,
    pub scanning: Mutex<bool>,
    pub last: Mutex<Option<ScanReport>>,
    /// Archives listed by the last scan (Press installed only).
    pub archives: Mutex<Vec<ArchivedEntry>>,
}

impl Scans {
    pub fn scanning(&self) -> bool {
        *self.scanning.lock().unwrap()
    }

    pub fn last(&self) -> Option<ScanReport> {
        self.last.lock().unwrap().clone()
    }

    pub fn archives(&self) -> Vec<ArchivedEntry> {
        self.archives.lock().unwrap().clone()
    }
}

/// Scans the saved games folder; `Ok(None)` without one. Runs after a running scan finishes.
/// STARTUP PATH: returns `Ok(None)` until the scan builder implements it.
pub fn scan_games_folder(core: &Aperto, requested: bool) -> Result<Option<ScanReport>> {
    let _ = (core, requested);
    Ok(None)
}

/// Scans `folder` (the games folder, or one picked with "From a folder…"), merges games installed
/// outside it, writes new/restored games, forgets deleted ones, and records the report.
pub fn scan_folder(core: &Aperto, folder: &Path, options: ScanOptions) -> Result<ScanReport> {
    let _ = (core, folder, options);
    todo!("scan")
}

/// The breadth-first walk of a games folder: candidates plus problem lines. Fails when the folder
/// is missing (so nothing gets removed).
pub fn find_games(folder: &Path) -> Result<(Vec<Candidate>, Vec<String>)> {
    let _ = folder;
    todo!("scan")
}

/// Detects the game in one folder (relink, known-game fingerprints, original icon): NW.js
/// (unconfirmed accepted), Ren'Py, RGSS, Mac, Windows.
pub fn detect_game(folder: &Path) -> Option<Candidate> {
    let _ = folder;
    todo!("scan")
}

/// Games outside the games folder: Applications games, Mac Steam, Steam in CrossOver bottles.
/// Errors give `[]`.
pub fn installed_games() -> Vec<Candidate> {
    todo!("scan")
}

/// Identity of one copy of a game, to skip duplicates (in memory only).
pub fn fingerprint(candidate: &Candidate) -> String {
    let _ = candidate;
    todo!("scan")
}
