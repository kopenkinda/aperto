//! GOG account (token exchange and serialized refresh), owned games, installers (spec:
//! stores.md §2 GOG, §4.4). Owner: stores-b. Client id/secret are GOG Galaxy's public ones.

use super::OwnedGame;
use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::Result;
use crate::task::{Cancel, OnProgress};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// In-memory access token. Refreshes hold `refresh` so two callers never trade the same
/// refresh token (GOG rotates them).
#[derive(Debug, Default)]
pub struct GogSession {
    /// `(access token, expires at unix seconds)`.
    pub access: Mutex<Option<(String, i64)>>,
    pub refresh: Mutex<()>,
}

/// Exchanges the redirect's `code` (missing: nothing happens), stores the refresh token, signs in.
pub fn finish_sign_in(core: &Aperto, redirect_url: &str) -> Result<()> {
    let _ = (core, redirect_url);
    todo!("stores-b")
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    let _ = core;
    todo!("stores-b")
}

/// A valid access token, refreshing (serialized) when expired.
pub fn access_token(core: &Aperto) -> Result<String> {
    let _ = core;
    todo!("stores-b")
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let _ = core;
    todo!("stores-b")
}

/// Sum of GOG sizes such as `"1.5 GB"` (1024 powers).
pub fn size_of(sizes: &[&str]) -> u64 {
    let _ = sizes;
    todo!("stores-b")
}

/// Downloads the installer files and installs (Mac pkg expanded, never run; Windows Inno Setup
/// in the default bottle) into `staging`; returns the game folder.
pub fn install(core: &Aperto, game: &OwnedGame, staging: &Path, cancel: &Cancel, on_progress: OnProgress) -> Result<PathBuf> {
    let _ = (core, game, staging, cancel, on_progress);
    todo!("stores-b")
}
