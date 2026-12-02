//! Store accounts, owned games, downloads and installs. Spec: spec/stores.md, F95:
//! spec/f95-press.md. Owners: stores-a (mod.rs, steam, epic, downloads, remote_zip; also
//! `accounts` functions and `net`), stores-b (gog, itch, dlsite, f95).

pub mod dlsite;
pub mod downloads;
pub mod epic;
pub mod f95;
pub mod gog;
pub mod itch;
pub mod remote_zip;
pub mod steam;

use crate::Aperto;
use crate::error::Result;
use crate::model::StoreSite;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
    Web,
}

impl Platform {
    pub fn label(self) -> &'static str {
        match self {
            Platform::Mac => "Mac",
            Platform::Windows => "Windows",
            Platform::Linux => "Linux",
            Platform::Web => "Web",
        }
    }
}

/// A game a store account owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedGame {
    pub site: StoreSite,
    /// What downloading needs: itch download key, GOG product id, Steam app id, Epic app_name,
    /// DLsite work number.
    pub id: String,
    /// The store's game id (downloads are keyed `site:game_id`).
    pub game_id: String,
    pub title: String,
    /// Link id: itch page without scheme, GOG slug, Steam app id, Epic app_name, DLsite work.
    pub page: String,
    pub cover: Option<String>,
    pub author: String,
    pub platforms: Vec<Platform>,
}

/// Store runtime state in [`Aperto::stores`]: owned lists per store and GOG's tokens.
#[derive(Default)]
pub struct StoreState {
    pub owned: Mutex<HashMap<StoreSite, Vec<OwnedGame>>>,
    pub gog: gog::GogSession,
}

impl StoreState {
    /// Drops a store's cached owned list (sign-in, sign-out, adult content changes).
    pub fn forget_owned(&self, store: StoreSite) {
        self.owned.lock().unwrap().remove(&store);
    }
}

/// The games the signed-in account owns, sorted as the store spec says; cached per store.
pub fn owned_games(core: &Aperto, store: StoreSite) -> Result<Vec<OwnedGame>> {
    let games = match store {
        StoreSite::Steam => steam::owned_games(core)?,
        StoreSite::Epic => epic::owned_games(core)?,
        StoreSite::Gog => gog::owned_games(core)?,
        StoreSite::Itch => itch::owned_games(core)?,
        StoreSite::Dlsite => dlsite::owned_games(core)?,
    };
    core.stores.owned.lock().unwrap().insert(store, games.clone());
    Ok(games)
}
