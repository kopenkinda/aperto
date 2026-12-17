//! What the UI renders: the library (listed games only) plus runtime state. Built off the main
//! thread after every change; the app drops snapshots older than one it already has (`revision`).

use crate::Aperto;
use crate::accounts::AccountState;
use crate::launch::nwjs::RuntimeDownload;
use crate::launch::terminals::{self, Terminal};
use crate::model::{Agent, Game, Library, StoreSite};
use crate::scan::ScanReport;
use crate::scan::archives::{ArchivedEntry, Unarchiving};
use crate::stores::downloads::StoreDownload;
use crate::windows::{crossover, sikarugir};
use std::collections::HashSet;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// [`crate::store::Store::revision`] this snapshot was built from.
    pub revision: u64,
    /// The library with `games` filtered to listed (not removed) games.
    pub library: Library,
    /// Listed games whose files are gone (muted, not playable).
    pub missing: Vec<String>,
    /// Removed games whose folder still exists (Settings can restore them).
    pub removed_games: Vec<RemovedGame>,
    pub running: Vec<String>,
    /// Games whose launch is still preparing; Stop cancels it.
    pub preparing: Vec<String>,
    pub runtime_downloads: Vec<RuntimeDownload>,
    pub store_downloads: Vec<StoreDownload>,
    pub scanning: bool,
    pub last_scan: Option<ScanReport>,
    /// `(checked, total)` while an F95zone update check runs.
    pub checking_updates: Option<crate::meta::updates::CheckProgress>,
    /// CrossOver bottles; `None` when CrossOver is not installed.
    pub bottles: Option<Vec<String>>,
    pub wrappers: Vec<String>,
    /// Installed coding agents (all; filter with `model::shown_agents`).
    pub agents: Vec<Agent>,
    /// Installed terminals, the automatic choice first.
    pub terminals: Vec<Terminal>,
    pub accounts: Vec<(StoreSite, AccountState)>,
    /// Archives at the top of the games folder that can be unarchived (only with Press).
    pub archives: Vec<ArchivedEntry>,
    pub unarchiving: Vec<Unarchiving>,
    /// Games in a private collection, removed ones included. [`Snapshot::hide_private`] takes
    /// them out; the list stays.
    pub private_games: HashSet<String>,
    /// [`Snapshot::hide_private`] ran: the same revision then holds fewer games and collections.
    pub private_hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedGame {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub artwork: Option<String>,
}

impl Snapshot {
    pub fn game(&self, id: &str) -> Option<&Game> {
        self.library.game(id)
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.running.iter().any(|running| running == id)
    }

    /// Running, or still preparing to: the page shows Stop.
    pub fn is_active(&self, id: &str) -> bool {
        self.is_running(id) || self.preparing.iter().any(|preparing| preparing == id)
    }

    pub fn is_missing(&self, id: &str) -> bool {
        self.missing.iter().any(|missing| missing == id)
    }

    /// Takes private collections and their games out, as if the library never had them, so no
    /// view has to know about them.
    pub fn hide_private(&mut self) {
        let private = &self.private_games;
        if let Some(check) = &mut self.checking_updates {
            let hidden =
                |name: &String| self.library.games.iter().any(|game| private.contains(&game.id) && game.name == *name);
            check.game = check.game.take().filter(|name| !hidden(name));
        }
        self.library.games.retain(|game| !private.contains(&game.id));
        self.library.collections.retain(|collection| !collection.private);
        self.removed_games.retain(|game| !private.contains(&game.id));
        self.private_hidden = true;
    }

    pub fn account(&self, store: StoreSite) -> AccountState {
        self.accounts.iter().find(|(site, _)| *site == store).map_or(AccountState::Checking, |(_, state)| state.clone())
    }
}

/// The file whose absence makes a game missing: `root` for Steam-in-bottle games, else the
/// executable, else `root/package.json` (NW.js).
pub fn check_file(game: &Game) -> std::path::PathBuf {
    if game.steam.is_some() {
        return game.root.clone().into();
    }
    match &game.executable {
        Some(executable) => executable.into(),
        None => Path::new(&game.root).join("package.json"),
    }
}

pub(crate) fn snapshot(core: &Aperto) -> Snapshot {
    let revision = core.store.revision();
    let mut library = core.library();
    let removed_games = library
        .games
        .iter()
        .filter(|game| game.removed && Path::new(&game.root).exists())
        .map(|game| RemovedGame {
            id: game.id.clone(),
            name: game.name.clone(),
            folder: game.folder.clone(),
            artwork: game.artwork.clone(),
        })
        .collect();
    let missing: Vec<String> =
        library.listed().filter(|game| !check_file(game).exists()).map(|game| game.id.clone()).collect();
    let running = core.sessions.running();
    let private_games = library.private_games(&running, &missing);
    library.games.retain(|game| !game.removed);
    Snapshot {
        revision,
        missing,
        removed_games,
        private_games,
        private_hidden: false,
        running,
        preparing: core.sessions.preparing(),
        runtime_downloads: core.runtime_downloads.list(),
        store_downloads: core.downloads.list(),
        scanning: core.scans.scanning(),
        last_scan: core.scans.last(),
        checking_updates: core.updates.progress(),
        bottles: crossover::list_bottles(),
        wrappers: sikarugir::list_wrappers(),
        agents: core.agents.list(),
        terminals: terminals::installed(),
        accounts: core.accounts.all(),
        archives: core.scans.archives(),
        unarchiving: core.scans.unarchiving(),
        library,
    }
}
