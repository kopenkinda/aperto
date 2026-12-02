//! Epic Games through Legendary (spec: stores.md §2 Epic, §4.2). Owner: stores-a. Every
//! Legendary run sets `LEGENDARY_CONFIG_PATH=<data>/legendary`.

use super::OwnedGame;
use crate::Aperto;
use crate::accounts::AccountState;
use crate::error::Result;
use crate::task::{Cancel, OnProgress};
use std::path::{Path, PathBuf};

/// Legendary 0.21.1, downloaded and verified once into `<data>/legendary-client/0.21.1/legendary`.
pub fn legendary(core: &Aperto) -> Result<PathBuf> {
    let _ = core;
    todo!("stores-a")
}

/// The `code` query parameter of Epic's redirect.
pub fn epic_code(url: &str) -> Option<String> {
    let _ = url;
    todo!("stores-a")
}

/// `legendary auth --code <code>`, then reads the account name.
pub fn finish_sign_in(core: &Aperto, redirect_url: &str) -> Result<()> {
    let _ = (core, redirect_url);
    todo!("stores-a")
}

/// Legendary's own sign-in state (not `--offline`, so expired tokens show as Expired).
pub fn verify(core: &Aperto) -> Result<AccountState> {
    let _ = core;
    todo!("stores-a")
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let _ = core;
    todo!("stores-a")
}

/// `"42.50%, 00:00:07 left"` and 0.425 from Legendary's output.
pub fn parse_progress(output: &str) -> Option<(String, f64)> {
    let _ = output;
    todo!("stores-a")
}

/// `legendary --yes install` into `staging`; returns the folder Legendary created.
pub fn install(core: &Aperto, game: &OwnedGame, staging: &Path, cancel: &Cancel, on_progress: OnProgress) -> Result<PathBuf> {
    let _ = (core, game, staging, cancel, on_progress);
    todo!("stores-a")
}
