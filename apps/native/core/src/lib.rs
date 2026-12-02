//! aperto-core: everything Aperto does, without UI. Synchronous and blocking (std::fs,
//! std::process, ureq); the app calls it from background threads. See
//! `.scratch/rewrite/CONTRACT.md` for module ownership and conventions.
//!
//! [`Aperto`] is the shared context every command takes: the data folder, the library store,
//! account state, per-game locks, and the runtime-only state (running sessions, downloads, scan
//! status) that never goes into library.json.

pub mod accounts;
pub mod error;
pub mod launch;
pub mod library;
pub mod meta;
pub mod model;
pub mod net;
pub mod scan;
pub mod settings;
pub mod snapshot;
pub mod store;
pub mod stores;
pub mod task;
pub mod windows;

pub use error::{Cancelled, Error, Result};
pub use snapshot::Snapshot;
pub use task::{Cancel, Event, OnProgress, Progress};

use crate::model::{Game, HookEvent, Library};
use crate::store::{Store, StoreWatch};
use crate::task::{LockGuard, Locks, Notifier};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The shared core context. Create one with [`Aperto::open`] and share it as `Arc<Aperto>`.
pub struct Aperto {
    /// `APERTO_DATA_DIR` or `~/Library/Application Support/Aperto`.
    pub data_dir: PathBuf,
    pub store: Arc<Store>,
    pub accounts: accounts::Accounts,
    /// Per-game busy locks (`"An operation for this game is already in progress."`).
    pub locks: Locks,
    pub notifier: Notifier,
    pub sessions: launch::sessions::Sessions,
    pub runtime_downloads: launch::nwjs::RuntimeDownloads,
    pub downloads: stores::downloads::Downloads,
    pub scans: scan::Scans,
    pub updates: meta::updates::UpdateChecks,
    pub agents: launch::agents::AgentCache,
    pub ratings: windows::rating::Ratings,
    pub stores: stores::StoreState,
    watch: Mutex<Option<StoreWatch>>,
    last_focus_scan: Mutex<Option<Instant>>,
}

impl Aperto {
    /// Opens the library in `data_dir`. Fails (with the copy to show) when library.json cannot be
    /// read; the app then shows that error and runs no scan, watch or hooks.
    pub fn open(data_dir: &Path) -> Result<Arc<Aperto>> {
        let notifier = Notifier::default();
        let store = Arc::new(Store::open(data_dir, notifier.clone())?);
        Ok(Arc::new(Aperto {
            data_dir: data_dir.to_path_buf(),
            accounts: accounts::Accounts::new(data_dir, notifier.clone()),
            store,
            locks: Locks::default(),
            notifier,
            sessions: Default::default(),
            runtime_downloads: Default::default(),
            downloads: Default::default(),
            scans: Default::default(),
            updates: Default::default(),
            agents: Default::default(),
            ratings: Default::default(),
            stores: Default::default(),
            watch: Mutex::new(None),
            last_focus_scan: Mutex::new(None),
        }))
    }

    /// Registers the app's listener for [`Event`]s (changes and notifications).
    pub fn listen(&self, listener: impl Fn(Event) + Send + Sync + 'static) {
        self.notifier.listen(listener);
    }

    /// Tells the app that runtime state changed (library writes notify on their own).
    pub fn changed(&self) {
        self.notifier.changed();
    }

    /// A copy of the current library.
    pub fn library(&self) -> Library {
        self.store.library()
    }

    /// A listed (not removed) game, or `"This game is no longer in the library."`.
    pub fn game(&self, id: &str) -> Result<Game> {
        self.store
            .read(|library| library.game(id).filter(|game| !game.removed).cloned())
            .ok_or_else(|| error::anyhow!("This game is no longer in the library."))
    }

    /// Fails with `"Close the game before changing its files or settings."` while it runs.
    pub fn idle(&self, id: &str) -> Result<()> {
        if self.sessions.is_running(id) {
            error::bail!("Close the game before changing its files or settings.");
        }
        Ok(())
    }

    /// The per-game busy lock (key: game id, or `"runtimes"`).
    pub fn lock(&self, key: &str) -> Result<LockGuard<'_>> {
        self.locks.take(key)
    }

    /// Everything the UI renders. Blocking (checks files); call off the main thread.
    pub fn snapshot(&self) -> Snapshot {
        snapshot::snapshot(self)
    }

    /// After a successful open: watch library.json, run the appStart hook, verify accounts, find
    /// coding agents, clean up, scan the games folder, then check F95zone updates if stale.
    /// Returns at once; the work runs on its own threads. Failures are logged.
    pub fn startup(self: &Arc<Self>) {
        match Store::watch(&self.store) {
            Ok(watch) => *self.watch.lock().unwrap() = Some(watch),
            Err(error) => log::warn!("Could not watch library.json: {error:#}"),
        }
        *self.last_focus_scan.lock().unwrap() = Some(Instant::now());
        // Before any download can start: staging folders a quit or crash left behind.
        stores::downloads::clean_staging(self);
        launch::hooks::run_app_hook(self, HookEvent::AppStart);
        self.background("accounts", accounts::verify_all);
        self.background("agents", launch::agents::refresh);
        self.background("startup scan", |core| {
            // First, before a scan can list an archive to unarchive.
            scan::archives::clean_temporary(core);
            // Cleaning up first means a game deleted while Aperto was closed and downloaded
            // again is added as new by the scan.
            library::clean_up(core)?;
            scan::scan_games_folder(core, false)?;
            meta::updates::check_updates_if_stale(core)
        });
    }

    /// The main window became active: renew the coding agent list when it is old, and scan the
    /// games folder and check stale updates at most once per 30 s.
    pub fn focused(self: &Arc<Self>) {
        self.background("agents", launch::agents::refresh);
        {
            let mut last = self.last_focus_scan.lock().unwrap();
            if last.is_some_and(|at| at.elapsed() < Duration::from_secs(30)) {
                return;
            }
            *last = Some(Instant::now());
        }
        self.background("focus scan", |core| {
            scan::scan_games_folder(core, false)?;
            meta::updates::check_updates_if_stale(core)
        });
    }

    /// Quitting now would cut off a running or preparing game, a download, or an unarchive.
    pub fn busy(&self) -> bool {
        self.sessions.busy()
            || !self.runtime_downloads.list().is_empty()
            || !self.downloads.list().is_empty()
            || !self.scans.unarchiving.lock().unwrap().is_empty()
    }

    /// Quitting. Stops every game and cancels every download and unarchive, waits (at most 5 s)
    /// until the games have recorded their playtime and the rest have removed their temporary
    /// folders, then starts the appQuit hook, which keeps running after Aperto exits. Blocking.
    pub fn quit(&self) {
        self.sessions.stop_all();
        self.runtime_downloads.cancel_all();
        self.downloads.cancel_all();
        self.scans.unarchiving.lock().unwrap().iter().for_each(|(_, cancel)| cancel.cancel());
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.busy() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        launch::hooks::run_app_hook(self, HookEvent::AppQuit);
    }

    /// Runs blocking work on a new thread, logging its failure.
    pub fn background(self: &Arc<Self>, name: &'static str, work: impl FnOnce(&Aperto) -> Result<()> + Send + 'static) {
        let core = Arc::clone(self);
        let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
            if let Err(error) = work(&core)
                && !error::is_cancelled(&error)
            {
                log::warn!("{name} failed: {error:#}");
            }
        });
        if let Err(error) = spawned {
            log::warn!("Could not start {name}: {error}");
        }
    }
}
