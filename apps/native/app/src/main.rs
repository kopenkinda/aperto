//! Bootstrap: app menu and keys, `aperto://` and `f95zone-library://` links, notifications, stepping aside while games
//! run, and quitting (cookbook §2-4, §12-14; Electron `main.ts`). Owner: platform.
//!
//! Single instance comes from LaunchServices: a bundled app runs once, and opening it again
//! (Finder, Dock, Spotlight, a link) reaches `on_reopen`/`on_open_urls` here.

use aperto_app::state::AppState;
use aperto_app::ui::f95_link;
use aperto_app::window::{self, Windows};
use aperto_app::{platform, theme};
use aperto_core::Aperto;
use aperto_core::launch::{self, Via, shortcuts};
use aperto_core::model::Site;
use aperto_core::stores;
use futures::StreamExt as _;
use gpui_kit::*;
use std::sync::atomic::{AtomicBool, Ordering};

actions!(aperto, [About, Quit, OpenSettings, CloseWindow, Minimize, Zoom, Hide, HideOthers, ShowAll]);

/// Set once quitting is decided, so a second Cmd-Q quits without asking again.
static QUITTING: AtomicBool = AtomicBool::new(false);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // Links arrive before `run` has an App. The channel holds them until the library is open
    // (Electron's pendingLinks).
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    let app = gpui_kit::application().with_assets(aperto_app::ui::common::Assets);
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
        // Every quit ends here, including Dock Quit, logout and shutdown, which skip the Quit
        // action and its prompt. Games get the time to record their playtime (up to 5 s; Electron
        // waited a fixed second, which could lose it), then the appQuit hook starts.
        cx.on_app_quit(|cx| {
            QUITTING.store(true, Ordering::Relaxed);
            if let Some(core) = AppState::global(cx).read(cx).core.clone() {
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
                    .update(
                        cx,
                        |_, window, _| if running { window.minimize_window() } else { window.activate_window() },
                    )
                    .ok();
            }
            if !running {
                cx.activate(true);
            }
        });
    })
    .detach();
}

/// Our Quit asks first while games run, anything downloads (runtimes and store games) or an
/// archive is being unarchived.
fn quit(cx: &mut App) {
    match AppState::global(cx).read(cx).core.clone() {
        Some(core) if !QUITTING.load(Ordering::Relaxed) && core.busy() => {
            window::with_main_window(cx, move |window, cx| {
                let answer = window.prompt(
                    PromptLevel::Info,
                    "Quit Aperto?",
                    Some("Running games will be stopped, and downloads and unarchiving will be cancelled."),
                    &["Keep open", "Stop and quit"],
                    cx,
                );
                cx.spawn(async move |cx| {
                    if answer.await == Ok(1) {
                        cx.update(|cx| cx.quit());
                    }
                })
                .detach();
            });
        }
        _ => cx.quit(),
    }
}

/// Links Aperto answers; others are ignored. Every link is ignored when the library failed to
/// load (`command` then fails without running anything).
fn open_links(urls: Vec<String>, cx: &mut App) {
    for url in urls {
        if let Some(id) = shortcuts::parse_link(&url) {
            play(id, cx);
        } else if let Some(thread) = shortcuts::parse_f95_link(&url) {
            show_thread(thread, cx);
        }
    }
}

/// `aperto://play/<id>` from shortcuts and Spotlight starts the game (through Steam when Steam
/// installed it, like Play).
fn play(id: String, cx: &mut App) {
    let state = AppState::global(cx);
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

/// `f95zone-library://thread/<id>` from F95zone's "Open in F95zone Library" buttons shows the
/// library game linked to that thread, else asks which game to link it to.
fn show_thread(thread: String, cx: &mut App) {
    window::open_main(cx);
    cx.activate(true);
    let state = AppState::global(cx);
    let task = state.update(cx, |state, cx| {
        state.command(cx, move |core| {
            let library = core.library();
            let linked = library.listed().find(|game| game.link(Site::F95).is_some_and(|link| link.id == thread));
            let linked = linked.map(|game| game.id.clone());
            // What F95zone says names the game in the question; it isn't asked for a linked game.
            let details = linked.is_none().then(|| {
                stores::f95::details(core, &thread)
                    .inspect_err(|error| log::warn!("Could not read F95zone thread {thread}: {error:#}"))
                    .ok()
            });
            Ok((thread, linked, details.flatten()))
        })
    });
    cx.spawn(async move |cx| {
        let Ok((thread, linked, details)) = task.await else { return };
        cx.update(|cx| match linked {
            Some(id) => state.update(cx, |state, cx| state.select(Some(id), cx)),
            None => f95_link::ask(thread, details, cx),
        });
    })
    .detach();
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
    use super::{Aperto, link_failure};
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
