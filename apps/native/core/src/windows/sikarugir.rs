//! Sikarugir wrappers (spec: windows.md §8). Owner: windows. Never kill a wrapper's launcher;
//! stop with `WSS-wineserverkill`.

use crate::Aperto;
use crate::error::Result;
use crate::model::Game;
use std::path::{Path, PathBuf};

/// `~/Applications/Sikarugir`.
pub fn wrappers_folder() -> PathBuf {
    crate::store::home().join("Applications/Sikarugir")
}

/// Wrapper names (`<Name>.app` with `wineskinlauncher` and `SharedSupport/wine/bin`), locale-sorted.
pub fn list_wrappers() -> Vec<String> {
    let mut wrappers: Vec<String> = std::fs::read_dir(wrappers_folder())
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let stem = name.len().checked_sub(4).filter(|&at| name[at..].eq_ignore_ascii_case(".app"))?;
                    let app = entry.path();
                    (app.join("Contents/MacOS/wineskinlauncher").exists()
                        && app.join("Contents/SharedSupport/wine/bin").exists())
                    .then(|| name[..stem].to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    wrappers.sort_by(|a, b| crate::model::compare_text(a, b));
    wrappers
}

/// The CRLF batch file every wrapper launch runs.
pub const BATCH: &str = "@echo off\r\ncd /d \"%APERTO_FOLDER%\"\r\n\"%APERTO_PROGRAM%\" %APERTO_ARGUMENTS%\r\n>\"%APERTO_STATUS%\" echo %ERRORLEVEL%\r\n";

/// `APERTO_FOLDER`, `APERTO_PROGRAM`, `APERTO_STATUS` (as `Z:\…`) and `APERTO_ARGUMENTS`
/// (each quoted); an argument with `"` is refused.
pub fn wrapper_env(root: &Path, program: &Path, args: &[String], status: &Path) -> Result<Vec<(String, String)>> {
    let _ = (root, program, args, status);
    todo!("windows")
}

/// Runs a Windows game in a wrapper as a tracked session.
pub fn launch_in_wrapper(core: &Aperto, game: &Game, wrapper: &str) -> Result<()> {
    let _ = (core, game, wrapper);
    todo!("windows")
}
