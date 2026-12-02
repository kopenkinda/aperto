//! Steam store account, owned games, and installing through the Steam client (spec: stores.md
//! §2 Steam, §4.1). Owner: stores-a.

use super::OwnedGame;
use crate::Aperto;
use crate::accounts::{AccountState, SignInResult};
use crate::error::Result;
use crate::task::{Cancel, OnProgress};

/// SteamID64: the first 17 digits of the decoded `steamLoginSecure` cookie.
pub fn steam_id_from_cookie(value: &str) -> Option<String> {
    let _ = value;
    todo!("stores-a")
}

/// Owned app ids from `dynamicstore/userdata`; `None` when signed out (both lists empty).
pub fn owned_app_ids(json: &str) -> Option<Vec<u64>> {
    let _ = json;
    todo!("stores-a")
}

/// Stores the cookies, reads the persona name ("your Steam account" fallback), signs in.
pub fn finish_sign_in(core: &Aperto, result: SignInResult) -> Result<()> {
    let _ = (core, result);
    todo!("stores-a")
}

/// The account state the stored cookies prove (network errors keep it signed in).
pub fn verify(core: &Aperto) -> Result<AccountState> {
    let _ = core;
    todo!("stores-a")
}

pub fn owned_games(core: &Aperto) -> Result<Vec<OwnedGame>> {
    let _ = core;
    todo!("stores-a")
}

/// Asks Mac Steam or a bottle's Steam to install the game and follows its manifest until done.
pub fn install(core: &Aperto, game: &OwnedGame, cancel: &Cancel, on_progress: OnProgress) -> Result<()> {
    let _ = (core, game, cancel, on_progress);
    todo!("stores-a")
}
