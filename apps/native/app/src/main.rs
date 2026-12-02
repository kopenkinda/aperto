//! Bootstrap: app menu and keys, `aperto://` links, notifications, quit (cookbook §2-4, §12-14).
//! Owner: platform.

use aperto_app::state::AppState;
use aperto_app::window::{self, Windows};
use aperto_app::{platform, theme};
use futures::StreamExt as _;
use gpui_kit::*;

actions!(aperto, [Quit, OpenSettings, CloseWindow, Minimize, Hide, HideOthers, ShowAll]);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // Links arrive before `run` has an App; the channel buffers them until the library loads.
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
        let data_dir = aperto_core::store::data_dir();
        AppState::init(&data_dir, platform::notify::notify_if_background, cx);

        cx.bind_keys([
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
        ]);
        cx.on_action(|_: &Quit, cx| quit(cx));
        cx.on_action(|_: &OpenSettings, cx| window::open_settings(None, cx));
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &CloseWindow, cx| window::with_active_window(cx, |window| window.remove_window()));
        cx.on_action(|_: &Minimize, cx| window::with_active_window(cx, |window| window.minimize_window()));
        // Dock Quit, logout and shutdown skip the Quit action; this gets ~200 ms.
        cx.on_app_quit(|cx| {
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
        cx.spawn(async move |cx| {
            while let Some(urls) = url_rx.next().await {
                cx.update(|cx| handle_links(urls, cx));
            }
        })
        .detach();

        window::open_main(cx);
        cx.activate(true);
    });
}

fn set_menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Aperto").items([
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
            MenuItem::os_action("Cut", component::input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", component::input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", component::input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", component::input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize), MenuItem::action("Close", CloseWindow)]),
    ]);
}

/// Our Quit asks first while games run or runtimes download (Electron copy).
fn quit(cx: &mut App) {
    let snapshot = &AppState::global(cx).read(cx).snapshot;
    let busy = !snapshot.running.is_empty() || !snapshot.runtime_downloads.is_empty();
    let target = cx.active_window().or(cx.global::<Windows>().main).filter(|h| cx.windows().contains(h));
    match target {
        Some(handle) if busy => cx.defer(move |cx| {
            handle
                .update(cx, |_, window, cx| {
                    let answer = window.prompt(
                        PromptLevel::Warning,
                        "Quit Aperto?",
                        Some("Running games will be stopped and runtime downloads will be cancelled."),
                        &["Keep open", "Stop and quit"],
                        cx,
                    );
                    cx.spawn(async move |cx| {
                        if answer.await == Ok(1) {
                            cx.update(|cx| cx.quit());
                        }
                    })
                    .detach();
                })
                .ok();
        }),
        _ => cx.quit(),
    }
}

/// `aperto://play/<id>` from shortcuts and Spotlight. TODO(platform): queue until loaded, parse
/// with `launch::shortcuts::parse_link`, launch, and show the failure alert (launch.md §10).
fn handle_links(urls: Vec<String>, _cx: &mut App) {
    for url in urls {
        log::info!("link: {url}");
    }
}
