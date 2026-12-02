//! DLsite account (cookies), purchases and downloads (spec: stores.md §2 DLsite, §4.5).
//! Owner: stores-b.

use super::OwnedGame;
use crate::Aperto;
use crate::accounts::{AccountState, CookieJar, SignInResult};
use crate::error::Result;
use crate::task::{Cancel, OnProgress};
use std::path::{Path, PathBuf};

/// Whether these cookies are signed in (the purchases API answers 2xx).
pub fn signed_in(cookies: &CookieJar) -> bool {
    let _ = cookies;
    todo!("stores-b")
}

/// Stores the cookies after one last check; the name is always "your DLsite account".
pub fn finish_sign_in(core: &Aperto, result: SignInResult) -> Result<()> {
    let _ = (core, result);
    todo!("stores-b")
}

pub fn verify(core: &Aperto) -> Result<AccountState> {
    let _ = core;
    todo!("stores-b")
}

/// Work numbers in a purchases response (array, `{works}`, or `{sales}`).
pub fn purchased_works(json: &str) -> Vec<String> {
    let _ = json;
    todo!("stores-b")
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let _ = core;
    todo!("stores-b")
}

/// Downloads a work (one file or numbered parts) into `staging`; returns the files.
pub fn download(core: &Aperto, game: &OwnedGame, staging: &Path, cancel: &Cancel, on_progress: OnProgress) -> Result<Vec<PathBuf>> {
    let _ = (core, game, staging, cancel, on_progress);
    todo!("stores-b")
}
