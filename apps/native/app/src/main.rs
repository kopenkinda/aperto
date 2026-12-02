//! Bootstrap: app menu and keys, `aperto://` links, notifications, stepping aside while games
//! run, and quitting (cookbook §2-4, §12-14; Electron `main.ts`). Owner: platform.
//!
//! Single instance comes from LaunchServices: a bundled app runs once, and opening it again
//! (Finder, Dock, Spotlight, a link) reaches `on_reopen`/`on_open_urls` here.

use aperto_app::state::AppState;
use aperto_app::window::{self, Windows};
use aperto_app::{platform, theme};
use aperto_core::Aperto;
use aperto_core::launch::{self, Via, shortcuts};
use futures::StreamExt as _;
use gpui_kit::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

actions!(aperto, [About, Quit, OpenSettings, CloseWindow, Minimize, Zoom, Hide, HideOthers, ShowAll]);

/// How long quitting waits for stopped games to record their playtime and for cancelled
/// downloads to clean up (Electron waited a fixed second, which could lose the playtime).
const QUIT_WAIT: Duration = Duration::from_secs(5);

/// Set once quitting is decided, so a second Cmd-Q quits without asking again.
static QUITTING: AtomicBool = AtomicBool::new(false);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // Links arrive before `run` has an App. The channel holds them until the library is open
    // (Electron's pendingLinks).
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.on_open_urls(move |urls| {
        let _ = url_tx.unbounded_send(urls);
    })
    .on_reopen(window::open_main);

    app.run(move |cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        cx.set_app_identity("com.aperto.desktop", "Aperto");
        cx.set_global(Windows::default());
        let state = AppState::init(&aperto_core::store::data_dir(), platform::notify::notify_if_background, cx);

        cx.bind_keys([
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
        ]);
        cx.on_action(|_: &About, _| about());
        cx.on_action(|_: &Quit, cx| quit(cx));
        cx.on_action(|_: &OpenSettings, cx| window::open_settings(None, cx));
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &CloseWindow, cx| window::with_active_window(cx, |window| window.remove_window()));
        cx.on_action(|_: &Minimize, cx| window::with_active_window(cx, |window| window.minimize_window()));
        cx.on_action(|_: &Zoom, cx| window::with_active_window(cx, |window| window.zoom_window()));
        // Dock Quit, logout and shutdown skip the Quit action and its prompt. Games still get
        // the time to record their playtime; then the appQuit hook starts.
        cx.on_app_quit(|cx| {
            if let Some(core) = AppState::global(cx).read(cx).core.clone() {
                if !QUITTING.swap(true, Ordering::Relaxed) {
                    stop_and_wait(&core);
                }
                core.quit();
            }
            async {}
        })
        .detach();
        set_menus(cx);
        cx.on_system_notification_response(|_, cx| {
            cx.activate(true);
            window::open_main(cx);
        });
        step_aside(&state, cx);
        cx.spawn(async move |cx| {
            while let Some(urls) = url_rx.next().await {
                cx.update(|cx| open_links(urls, cx));
            }
        })
        .detach();

        window::open_main(cx);
        cx.activate(true);
    });
}

/// Electron's default macOS menus, plus Settings.
fn set_menus(cx: &mut App) {
    use component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    cx.set_menus([
        Menu::new("Aperto").items([
            MenuItem::action("About Aperto", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Aperto", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Aperto", Quit),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Close", CloseWindow),
        ]),
    ]);
}

/// The standard About panel (name, version and icon from the bundle).
fn about() {
    if let Some(main_thread) = objc2_foundation::MainThreadMarker::new() {
        objc2_app_kit::NSApplication::sharedApplication(main_thread).orderFrontStandardAboutPanel(None);
    }
}

/// Aperto steps aside while a game runs: its windows minimize when the first game starts, and
/// come back with Aperto in front when the last one closes (Electron `changed`).
fn step_aside(state: &Entity<AppState>, cx: &mut App) {
    let mut playing = false;
    cx.observe(state, move |state, cx| {
        let running = !state.read(cx).snapshot.running.is_empty();
        if running == playing || QUITTING.load(Ordering::Relaxed) {
            return;
        }
        playing = running;
        let windows = cx.windows();
        cx.defer(move |cx| {
            for handle in windows {
                handle
                    .update(cx, |_, window, _| if running { window.minimize_window() } else { window.activate_window() })
                    .ok();
            }
            if !running {
                cx.activate(true);
            }
        });
    })
    .detach();
}

/// Our Quit asks first while games run or anything downloads (runtimes and store games).
fn quit(cx: &mut App) {
    match AppState::global(cx).read(cx).core.clone() {
        Some(core) if !QUITTING.load(Ordering::Relaxed) && busy(&core) => {
            window::with_main_window(cx, move |window, cx| {
                let answer = window.prompt(
                    PromptLevel::Info,
                    "Quit Aperto?",
                    Some("Running games will be stopped and downloads will be cancelled."),
                    &["Keep open", "Stop and quit"],
                    cx,
                );
                cx.spawn(async move |cx| {
                    if answer.await != Ok(1) || QUITTING.swap(true, Ordering::Relaxed) {
                        return;
                    }
                    cx.background_executor().spawn(async move { stop_and_wait(&core) }).await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
        }
        _ => cx.quit(),
    }
}

/// Quitting now would cut off a running game or a download.
fn busy(core: &Aperto) -> bool {
    !core.sessions.running().is_empty()
        || !core.runtime_downloads.list().is_empty()
        || !core.downloads.list().is_empty()
}

/// Stops every game and cancels every download, then waits (at most [`QUIT_WAIT`]) until the
/// games have recorded their playtime and the downloads have removed their staging folders.
/// Blocking.
fn stop_and_wait(core: &Aperto) {
    core.sessions.stop_all();
    core.runtime_downloads.cancel_all();
    core.downloads.cancel_all();
    let deadline = Instant::now() + QUIT_WAIT;
    while busy(core) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `aperto://play/<id>` from shortcuts and Spotlight starts the game (through Steam when Steam
/// installed it, like Play). Other links are ignored, and so is every link when the library
/// failed to load (`command` then fails without running anything).
fn open_links(urls: Vec<String>, cx: &mut App) {
    let state = AppState::global(cx);
    for id in urls.iter().filter_map(|url| shortcuts::parse_link(url)) {
        let task = state.update(cx, |state, cx| {
            state.command(cx, move |core| {
                Ok(launch::launch(core, &id, Via::Steam)
                    .err()
                    .filter(|error| !aperto_core::error::is_cancelled(error))
                    .map(|error| link_failure(core, &id, &error)))
            })
        });
        cx.spawn(async move |cx| {
            if let Ok(Some((message, detail))) = task.await {
                cx.update(|cx| {
                    window::with_main_window(cx, move |window, cx| {
                        // The alert stays up on its own; nothing waits for its answer.
                        drop(window.prompt(PromptLevel::Warning, &message, detail.as_deref(), &["OK"], cx));
                    })
                });
            }
        })
        .detach();
    }
}

/// The alert for a link whose game could not start: its message and detail (Electron copy). A
/// removed game counts as gone; Electron named it and said "This game is no longer in the
/// library." instead.
fn link_failure(core: &Aperto, id: &str, error: &anyhow::Error) -> (String, Option<String>) {
    match core.game(id) {
        Ok(game) => (format!("{} could not start.", game.name), Some(error.to_string())),
        Err(_) => ("That game is no longer in Aperto.".into(), None),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui_kit's glob (with test-support) shadows `#[test]`.
    use super::{Aperto, Duration, busy, link_failure, stop_and_wait};
    use aperto_core::launch::sessions::Session;
    use aperto_core::model::StoreSite;
    use aperto_core::stores::downloads::StoreDownload;
    use aperto_core::task::Cancel;
    use std::sync::Arc;

    const ID: &str = "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10";

    fn open(games: &str) -> (tempfile::TempDir, Arc<Aperto>) {
        let dir = tempfile::tempdir().unwrap();
        let library = format!(r#"{{"version":1,"games":[{games}],"runtimes":[],"launches":[],"backups":[]}}"#);
        std::fs::write(dir.path().join("library.json"), library).unwrap();
        let core = Aperto::open(dir.path()).unwrap();
        (dir, core)
    }

    #[test]
    fn stop_and_quit_waits_for_games_to_record_and_downloads_to_stop() {
        let (_dir, core) = open("");
        // A game that takes a while to close and record, as a real session does (exit + 1 s).
        let session_core = Arc::clone(&core);
        let stop = Box::new(move || {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                session_core.sessions.map.lock().unwrap().remove(ID);
            });
        });
        core.sessions.map.lock().unwrap().insert(ID.into(), Session { place: None, stopped: false, stop: Some(stop) });
        // A store download that removes itself once it sees the cancel.
        let cancel = Cancel::new();
        let download = StoreDownload {
            site: StoreSite::Gog,
            game_id: "1".into(),
            title: "Moon Road".into(),
            detail: String::new(),
            progress: None,
        };
        core.downloads.list.lock().unwrap().push((download, cancel.clone()));
        let download_core = Arc::clone(&core);
        std::thread::spawn(move || {
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(10));
            }
            download_core.downloads.list.lock().unwrap().clear();
        });

        assert!(busy(&core));
        stop_and_wait(&core);
        assert!(!busy(&core));
    }

    #[test]
    fn a_failed_link_names_the_game_unless_it_is_gone_or_removed() {
        let game = |removed: bool| {
            format!(
                r#"{{"id":"{ID}","folder":"/nonexistent/Moon Road","root":"/nonexistent/Moon Road","name":"Moon Road","tags":[],"artwork":null,"runtime":null,"flags":[],"addedAt":"2026-01-01T00:00:00.000Z","lastPlayed":null,"removed":{removed}}}"#
            )
        };
        let error = anyhow::anyhow!("The game's files are missing.");

        let (_dir, core) = open(&game(false));
        let named = ("Moon Road could not start.".to_string(), Some("The game's files are missing.".to_string()));
        assert_eq!(link_failure(&core, ID, &error), named);

        let gone = ("That game is no longer in Aperto.".to_string(), None);
        let (_dir, core) = open(&game(true));
        assert_eq!(link_failure(&core, ID, &error), gone);
        let (_dir, core) = open("");
        assert_eq!(link_failure(&core, ID, &error), gone);
    }
}
