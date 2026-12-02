//! itch.io API key account, owned games and downloads (spec: stores.md §2 itch.io, §4.3).
//! Owner: stores-b.

use super::OwnedGame;
use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::Result;
use crate::task::{Cancel, OnProgress};
use std::path::{Path, PathBuf};

/// "Paste the API key from itch.io's API keys page." unless `^[A-Za-z0-9]{20,64}$`; checks the
/// profile, then stores the key.
pub fn sign_in(core: &Aperto, key: &str) -> Result<()> {
    let _ = (core, key);
    todo!("stores-b")
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    let _ = core;
    todo!("stores-b")
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let _ = core;
    todo!("stores-b")
}

/// Downloads the best upload (Mac, then Windows, then web; no demos) into `staging`; returns the
/// downloaded file.
pub fn download(core: &Aperto, game: &OwnedGame, staging: &Path, cancel: &Cancel, on_progress: OnProgress) -> Result<PathBuf> {
    let _ = (core, game, staging, cancel, on_progress);
    todo!("stores-b")
}
