//! Steam's manifest formats and install state, shared by Mac Steam, bottle Steam (windows) and
//! "Install with Steam" (stores::steam). Spec: scan.md §3 "Steam manifests". Owner: scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Every `"key" "value"` pair of a VDF/ACF file: keys lowercased, nesting flattened, values in
/// order, `\\` unescaped.
pub fn steam_values(text: &str) -> HashMap<String, Vec<String>> {
    let _ = text;
    todo!("scan")
}

/// An installed Steam app (`StateFlags & 4`), skipping redistributables, tools and soundtracks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SteamApp {
    pub app_id: String,
    pub name: String,
    pub installdir: String,
    /// realpath of `steamapps/common/<installdir>`.
    pub folder: PathBuf,
}

/// Installed apps of one Steam library folder.
pub fn installed_apps(library: &Path) -> Vec<SteamApp> {
    let _ = library;
    todo!("scan")
}

/// Mac Steam's folder (`~/Library/Application Support/Steam`) and every library it lists.
pub fn mac_steam_libraries() -> Vec<PathBuf> {
    todo!("scan")
}

/// Progress of a Steam install, from its app manifest in the first library that has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallState {
    /// Flag 4 set and flag 1024 clear.
    pub done: bool,
    pub received: u64,
    pub total: Option<u64>,
}

pub fn install_state(libraries: &[PathBuf], app_id: &str) -> Option<InstallState> {
    let _ = (libraries, app_id);
    todo!("scan")
}
