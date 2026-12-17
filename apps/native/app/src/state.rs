//! `AppState`: the one GPUI entity every view reads (in both windows). It holds the core
//! context, the latest snapshot, and the UI state shared by the sidebar and the game page.
//! Shared shape; only the integrator changes it. Views call core through [`AppState::command`].

use aperto_core::launch::components::{self, DiskUsage};
use aperto_core::model::{self, Filters, Game, Sort};
use aperto_core::{Aperto, Event, Snapshot};
use futures::StreamExt as _;
use gpui_kit::{prelude::*, *};
use std::sync::Arc;

pub struct AppState {
    /// `None` when the library failed to load (then `load_error` says why).
    pub core: Option<Arc<Aperto>>,
    pub load_error: Option<String>,
    /// The latest snapshot; `loaded` turns true with the first one.
    pub snapshot: Snapshot,
    pub loaded: bool,
    /// The game the user picked; see [`AppState::shown_game`] for what the page shows.
    pub selected: Option<String>,
    /// Sidebar search text (`tag:` terms included).
    pub search: String,
    pub filters: Filters,
    pub sort: Sort,
    /// Sidebar sections folded shut, by key (`favorites`, `games`, `archived`, a collection id).
    pub collapsed: Vec<String>,
    /// Private collections and their games are in `snapshot`. Off at every start, and while it
    /// is off the snapshot has them taken out, so every view goes without them.
    pub private_shown: bool,
    /// Shows and hides private collections: ⇧⌘P until Settings assigns another.
    pub private_shortcut: Keystroke,
    /// Where the library's bytes are. Measured again when the set of game folders changes and
    /// when Disk usage opens; the last result stays while a new one is measured.
    pub disk_usage: Option<Arc<DiskUsage>>,
    disk_key: String,
    measuring: Option<Task<()>>,
    refreshing: Option<Task<()>>,
    refresh_again: bool,
}

/// Lets any window reach the one `Entity<AppState>`.
pub struct GlobalAppState(pub Entity<AppState>);
impl Global for GlobalAppState {}

impl AppState {
    pub fn global(cx: &App) -> Entity<AppState> {
        cx.global::<GlobalAppState>().0.clone()
    }

    /// Opens the library in `data_dir`, registers the global, forwards core events to the main
    /// thread, and starts the startup work. Notifications go to `notify(title, body, cx)`.
    pub fn init(data_dir: &std::path::Path, notify: fn(&str, &str, &mut App), cx: &mut App) -> Entity<AppState> {
        let (core, load_error) = match Aperto::open(data_dir) {
            Ok(core) => (Some(core), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let state = cx.new(|_| AppState {
            core: core.clone(),
            load_error,
            snapshot: Snapshot::default(),
            loaded: false,
            selected: None,
            search: String::new(),
            filters: Filters::default(),
            sort: Sort::default(),
            collapsed: Vec::new(),
            private_shown: false,
            private_shortcut: parse_shortcut("cmd-shift-p").unwrap_or_default(),
            disk_usage: None,
            disk_key: String::new(),
            measuring: None,
            refreshing: None,
            refresh_again: false,
        });
        cx.set_global(GlobalAppState(state.clone()));
        if let Some(core) = core {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
            core.listen(move |event| {
                let _ = tx.unbounded_send(event);
            });
            let weak = state.downgrade();
            cx.spawn(async move |cx| {
                while let Some(event) = rx.next().await {
                    let handled = cx.update(|cx| match event {
                        Event::Changed => weak.update(cx, |state, cx| state.refresh(cx)).is_ok(),
                        Event::Notify { title, body } => {
                            notify(&title, &body, cx);
                            true
                        }
                    });
                    if !handled {
                        break;
                    }
                }
            })
            .detach();
            core.startup();
            state.update(cx, |state, cx| state.refresh(cx));
        }
        state
    }

    /// Rebuilds the snapshot off the main thread (coalesced: one at a time, one more if asked
    /// meanwhile), then re-renders every observer.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        if self.refreshing.is_some() {
            self.refresh_again = true;
            return;
        }
        let work = cx.background_spawn(async move { core.snapshot() });
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            let mut snapshot = work.await;
            this.update(cx, |this, cx| {
                this.refreshing = None;
                if snapshot.revision >= this.snapshot.revision {
                    if !this.private_shown {
                        snapshot.hide_private();
                    }
                    this.snapshot = snapshot;
                    this.loaded = true;
                    this.games_changed(cx);
                    cx.notify();
                }
                if std::mem::take(&mut this.refresh_again) {
                    this.refresh(cx);
                }
            })
            .ok();
        }));
    }

    /// Runs blocking core work on the background pool, then refreshes the snapshot. The task
    /// resolves on the main thread with the result; errors carry the copy to show
    /// (`error.to_string()`; skip `aperto_core::error::is_cancelled` ones).
    pub fn command<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<T> + Send + 'static,
    ) -> Task<aperto_core::Result<T>> {
        let Some(core) = self.core.clone() else {
            let error = self.load_error.clone().unwrap_or_default();
            return Task::ready(Err(anyhow::anyhow!(error)));
        };
        let job = cx.background_spawn(async move { work(&core) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| this.refresh(cx)).ok();
            result
        })
    }

    /// Shows private collections and their games everywhere, or hides them again.
    pub fn show_private(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown == self.private_shown {
            return;
        }
        self.private_shown = shown;
        // Hiding does not wait for the next snapshot; showing needs one that has them.
        if !shown {
            self.snapshot.hide_private();
        }
        // Totals that count private games must not outlast them; the next snapshot measures again.
        self.disk_usage = None;
        self.measuring = None;
        self.disk_key.clear();
        self.refresh(cx);
        cx.notify();
    }

    /// Measures again when a game folder was added, removed or found again (missing folders take
    /// no space), and when private games come or go.
    fn games_changed(&mut self, cx: &mut Context<Self>) {
        let snapshot = &self.snapshot;
        let mut folders: Vec<&str> = snapshot
            .library
            .games
            .iter()
            .filter(|game| !snapshot.is_missing(&game.id))
            .map(|game| game.folder.as_str())
            .collect();
        folders.sort_unstable();
        let key = format!("{}\n{}", self.private_shown, folders.join("\n"));
        if key != self.disk_key {
            self.disk_key = key;
            self.measure_disk(cx);
        }
    }

    pub fn measure_disk(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        let skip = if self.private_shown { Default::default() } else { self.snapshot.private_games.clone() };
        let job = cx.background_spawn(async move { components::disk_usage(&core, &skip) });
        self.measuring = Some(cx.spawn(async move |this, cx| {
            let usage = job.await;
            this.update(cx, |this, cx| {
                this.measuring = None;
                match usage {
                    Ok(usage) => this.disk_usage = Some(Arc::new(usage)),
                    Err(error) => log::warn!("Could not measure disk usage: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn measuring_disk(&self) -> bool {
        self.measuring.is_some()
    }

    /// The main window became active (throttled scan in core).
    pub fn focused(&self) {
        if let Some(core) = &self.core {
            core.focused();
        }
    }

    /// Listed games after search and filters, in the chosen order.
    pub fn visible_games(&self) -> Vec<&Game> {
        let snapshot = &self.snapshot;
        let now = model::now_ms();
        let games = snapshot.library.games.iter().filter(|game| {
            model::matches_game(game, &self.filters, &self.search, &snapshot.running, &snapshot.missing, now)
        });
        model::sort_games(games, self.sort, &snapshot.library.launches)
    }

    /// "Something is always open": the selected game if still listed (even when filtered out),
    /// else the first visible game, else the first game.
    pub fn shown_game(&self) -> Option<&Game> {
        let games = &self.snapshot.library.games;
        self.selected
            .as_deref()
            .and_then(|id| games.iter().find(|game| game.id == id))
            .or_else(|| self.visible_games().first().copied())
            .or(games.first())
    }

    pub fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.selected = id;
        cx.notify();
    }
}

/// A shortcut as `<data>/ui.json` keeps it (`cmd-shift-p`).
pub fn parse_shortcut(text: &str) -> Option<Keystroke> {
    Keystroke::parse_with_os(text, OperatingSystem::Mac).ok()
}
