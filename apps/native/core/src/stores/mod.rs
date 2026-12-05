//! Store accounts, owned games, downloads and installs. Spec: spec/stores.md, F95:
//! spec/f95-press.md, spec/f95-library-api.md. Owners: stores-a (mod.rs, steam, epic, downloads, remote_zip; also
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
use crate::accounts::AccountState;
use crate::error::{Result, bail};
use crate::model::{Kind, StoreSite};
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

    /// The build an installed copy of `kind` came from, so an update stays the same kind: Mac
    /// apps from Mac builds, everything else (Windows, NW.js, Ren'Py, RGSS) from Windows ones.
    pub fn first_for(kind: Kind) -> Platform {
        if kind == Kind::Mac { Platform::Mac } else { Platform::Windows }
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

    /// A store's owned list as last read, until its account or the adult setting changes.
    pub fn cached_owned(&self, store: StoreSite) -> Option<Vec<OwnedGame>> {
        self.owned.lock().unwrap().get(&store).cloned()
    }
}

/// The games the signed-in account owns, sorted as the store spec says; cached per store.
/// Refused without a signed-in account, so no surface lists games for an account it does not show.
pub fn owned_games(core: &Aperto, store: StoreSite) -> Result<Vec<OwnedGame>> {
    let generation = core.accounts.generation(store);
    match core.accounts.state(store) {
        _ if store == StoreSite::F95 => bail!("F95zone has no games to download."),
        AccountState::SignedOut if store == StoreSite::Dlsite => {
            bail!("Turn on adult sexual content and sign in to DLsite in Settings first.")
        }
        AccountState::SignedOut => bail!("Sign in to {} in Settings first.", store.label()),
        AccountState::Expired { .. } => bail!("{} signed Aperto out. Sign in again in Settings.", store.label()),
        AccountState::Checking | AccountState::SignedIn { .. } => {}
    }
    let games = match store {
        StoreSite::Steam => steam::owned_games(core, generation),
        StoreSite::Epic => epic::owned_games(core, generation),
        StoreSite::Gog => gog::owned_games(core, generation),
        StoreSite::Itch => itch::owned_games(core, generation),
        StoreSite::Dlsite => dlsite::owned_games(core, generation),
        StoreSite::F95 => Ok(Vec::new()),
    };
    // A list or error read while the account changed belongs to the old account: never return or
    // cache it; read the current account's instead. Checked under the cache's lock, so a sign-in's
    // or sign-out's `forget_owned` comes after this insert.
    let mut owned = core.stores.owned.lock().unwrap();
    if core.accounts.generation(store) != generation {
        drop(owned);
        return owned_games(core, store);
    }
    let games = games?;
    owned.insert(store, games.clone());
    Ok(games)
}
