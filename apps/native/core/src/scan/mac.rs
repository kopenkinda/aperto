//! Mac app games: app bundles in the games folder, games in the Applications folders, and Mac
//! Steam installs. Spec: scan.md §3 "Mac app" and "Installed outside the games folder".
//! Owner: scan. Read Info.plist with the `plist` crate (not plutil).

use super::Candidate;
use std::path::Path;

/// A Mac app game (skips helper apps such as uninstallers and crash reporters).
pub fn inspect_mac(app: &Path) -> Option<Candidate> {
    let _ = app;
    todo!("scan")
}

/// Games in `/Applications` and `~/Applications` (App Store category "games"), launchers skipped.
pub fn application_games() -> Vec<Candidate> {
    todo!("scan")
}

/// Mac games installed by Mac Steam, in every Steam library, linked to their Steam app.
pub fn mac_steam_games() -> Vec<Candidate> {
    todo!("scan")
}
