//! Screenshots of the main window's states, to compare with the Electron app's
//! (`.scratch/visual/electron-shots.mjs`, same state names). Never touches the screen: GPUI's
//! headless app renders the real main window offscreen with Metal, and all input is simulated
//! inside the app. Run with:
//!
//! ```sh
//! cargo test -p aperto --test visual -- --ignored
//! ```
//!
//! `VISUAL_STATES=main-nwjs,agent-menu` captures only those states.
//!
//! Each state opens a fresh copy of the fixture library (`.scratch/visual/fixture/make-run.sh`) as
//! `APERTO_DATA_DIR`, with `HOME` at an empty folder so the startup scan cannot reach the owner's
//! CrossOver bottles or Steam. PNGs go to `$VISUAL_OUT` (default `.scratch/visual/shots/native`);
//! a state the app cannot reach gets a one-line `<state>.txt` instead.
//!
//! Why not `VisualTestAppContext`: it needs GPUI's Mac platform, which must be created on the main
//! thread and opens real (off-screen) windows, and libtest runs every test on another thread.
//! `HeadlessAppContext` renders through the same Metal renderer with no window at all; only its
//! CoreText text system comes from the Mac platform, built before `main` below.

use aperto_app::state::AppState;
use aperto_app::ui::game_page::DeleteMode;
use aperto_app::ui::main_window::{MainWindow, Tab};
use aperto_app::ui::settings::Page;
use aperto_app::window::{self, Windows};
use aperto_core::accounts::AccountState;
use gpui_kit::base::Root;
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, HeadlessAppContext, InputEvent as _, MouseButton,
    PlatformTextSystem, Point, ScrollDelta, ScrollEvent, Window, point, px,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const LANTERN: &str = "a1000000-0000-4000-8000-000000000001";

static TEXT_SYSTEM: OnceLock<Arc<dyn PlatformTextSystem>> = OnceLock::new();

/// Builds the Mac platform's text system on the main thread, before libtest takes it.
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static MAKE_TEXT_SYSTEM: extern "C" fn() = {
    extern "C" fn make() {
        let platform = gpui_kit::platform::current_platform(true);
        TEXT_SYSTEM.set(platform.text_system()).ok();
        // The platform holds main-thread objects; it is never dropped.
        std::mem::forget(platform);
    }
    make
};

#[test]
#[ignore = "writes screenshots; run explicitly"]
fn capture_every_state() {
    let visual = visual_dir();
    let out = std::env::var_os("VISUAL_OUT").map_or_else(|| visual.join("shots/native"), PathBuf::from);
    std::fs::create_dir_all(&out).unwrap();
    let home = visual.join("runs/native-home");
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    // SAFETY: set before any app or core thread of this test exists.
    unsafe { std::env::set_var("HOME", &home) };

    let only = std::env::var("VISUAL_STATES").unwrap_or_default();
    let only: Vec<&str> = only.split(',').map(str::trim).filter(|name| !name.is_empty()).collect();
    let mut failed = Vec::new();
    let mut shoot = |name: &str, steps: &dyn Fn(&mut Session) -> Option<String>| {
        if !only.is_empty() && !only.contains(&name) {
            return;
        }
        if let Err(error) = shot(&visual, &out, name, steps) {
            failed.push(format!("{name}: {error}"));
        }
    };

    shoot("main-empty", &|s| {
        // The startup scan always adds the Mac games in /Applications; they are removed (folders
        // kept) to show the empty state, as the Electron harness does.
        let ids: Vec<String> =
            s.read(|state| state.snapshot.library.games.iter().map(|game| game.id.clone()).collect());
        s.command(move |core| ids.iter().try_for_each(|id| aperto_core::library::remove(core, id, false, false)));
        s.wait("no games", 10, |s| s.read(|state| state.snapshot.library.games.is_empty()));
        None
    });
    shoot("main-nwjs", &|s| {
        s.select("Lantern Story");
        None
    });
    shoot("main-nwjs-scrolled", &|s| {
        s.select("Lantern Story");
        s.with(|window, cx| {
            let at = window.find("play").bounds().center();
            scroll(window, at, px(-5000.), cx);
        });
        None
    });
    shoot("disk-usage", &|s| {
        let main = s.main.clone();
        s.with(|window, cx| main.update(cx, |main, cx| main.show_tab(Tab::DiskUsage, window, cx)));
        s.wait("disk usage", 20, |s| s.read(|state| state.disk_usage.is_some() && !state.measuring_disk()));
        None
    });
    shoot("translucent", &|s| {
        s.with(|window, cx| {
            aperto_app::theme::set_look(aperto_app::theme::Look { opacity: 0.5, ..Default::default() }, window, cx)
        });
        s.select("Lantern Story");
        None
    });
    for (name, open) in [("status-bar", false), ("downloads", true)] {
        shoot(name, &|s| {
            s.command(|core| {
                use aperto_core::stores::downloads::StoreDownload;
                let download = |game_id: &str, title: &str, detail: &str, progress| StoreDownload {
                    site: aperto_core::model::StoreSite::Itch,
                    game_id: game_id.into(),
                    title: title.into(),
                    detail: detail.into(),
                    progress,
                };
                let mut list = core.downloads.list.lock().unwrap();
                list.push((
                    download("1", "Lantern Story", "Downloading · 412 MB of 1.2 GB", Some(0.34)),
                    Default::default(),
                ));
                list.push((download("2", "Moonlit Garden", "Waiting…", None), Default::default()));
                drop(list);
                core.changed();
                Ok(())
            });
            s.select("Lantern Story");
            if open {
                let main = s.main.clone();
                s.with(|window, cx| main.update(cx, |main, cx| main.show_tab(Tab::Downloads, window, cx)));
            }
            None
        });
    }
    for (name, menu) in [("collections", false), ("collections-menu", true)] {
        shoot(name, &|s| {
            s.command(|core| {
                use aperto_core::settings::create_collection;
                let id = |name: &str| core.library().listed().find(|game| game.name == name).unwrap().id.clone();
                create_collection(core, "Weekend", vec![id("Moonlit Garden"), id("Ashen Road")], None)?;
                let horror = aperto_core::model::Filters { tags: vec!["horror".into()], ..Default::default() };
                create_collection(core, "Horror", Vec::new(), Some(horror)).map(drop)
            });
            let row = s.select("Moonlit Garden");
            if menu {
                s.with(|window, cx| window.right_click(("game-row", row), cx));
            }
            None
        });
    }
    // Private collections in sight: the chip beside Settings, and the heading's menu.
    for (name, menu) in [("collections-private", false), ("collections-private-menu", true)] {
        shoot(name, &|s| {
            s.command(|core| {
                use aperto_core::settings::{create_collection, set_collection_private};
                let id = |name: &str| core.library().listed().find(|game| game.name == name).unwrap().id.clone();
                let weekend = create_collection(core, "Weekend", vec![id("Moonlit Garden"), id("Ashen Road")], None)?;
                set_collection_private(core, &weekend, true)
            });
            let state = s.state.clone();
            s.with(|_, cx| state.update(cx, |state, cx| state.show_private(true, cx)));
            if menu {
                let weekend = s.read(|state| state.snapshot.library.collections[0].id.clone());
                s.with(|window, cx| window.right_click(gpui_kit::ElementId::Name(weekend.into()), cx));
            }
            None
        });
    }
    shoot("mods-plugins", &|s| {
        s.select("Lantern Story");
        s.with(|window, cx| window.click("Mods", cx));
        None
    });
    for (name, tab) in [("mods-overview", None), ("mods-bepinex", Some("Mods"))] {
        shoot(name, &|s| {
            let plugins = "BepInEx/plugins/";
            let files =
                ["XUnity.AutoTranslator/Core.dll", "XUnity.AutoTranslator/ExIni.dll", "Cheats.dll", "Old.dll.old"];
            let mut files: Vec<String> = files.iter().map(|file| format!("{plugins}{file}")).collect();
            files.extend(["BepInEx/core/".into(), "doorstop_config.ini".into()]);
            ashen_road_copy(s, &files);
            if let Some(tab) = tab {
                s.with(|window, cx| window.click(tab, cx));
            }
            None
        });
    }
    // A Unity game without BepInEx: Mono, then IL2CPP (`GameAssembly.dll`).
    for (name, extra) in [("mods-install", None), ("mods-install-il2cpp", Some("GameAssembly.dll"))] {
        shoot(name, &|s| {
            let files = ["UnityPlayer.dll", "AshenRoad_Data/"].into_iter().chain(extra).map(String::from);
            ashen_road_copy(s, &files.collect::<Vec<_>>());
            s.with(|window, cx| window.click("Mods", cx));
            None
        });
    }
    shoot("main-renpy", &|s| {
        s.select("Moonlit Garden");
        None
    });
    shoot("main-windows", &|s| {
        s.select("Ashen Road");
        None
    });
    shoot("main-mac", &|s| {
        s.select("Tidewater");
        None
    });
    shoot("row-context-menu", &|s| {
        let row = s.select("Lantern Story");
        s.with(|window, cx| window.right_click(("game-row", row), cx));
        None
    });
    shoot("play-menu", &|s| {
        s.select("Lantern Story");
        if !s.has("how-to-play-trigger") {
            return Some("The arrow beside Play shows only for Steam games, and the fixture has no Steam game.".into());
        }
        s.with(|window, cx| window.click("how-to-play-trigger", cx));
        None
    });
    shoot("agent-menu", &|s| {
        s.select("Lantern Story");
        // Coding agents are found by a login shell after startup.
        let found = s.try_wait(20, |s| s.has("agents-trigger"));
        if !found {
            return Some("No coding agent was found on PATH, so there is no arrow beside the terminal button.".into());
        }
        s.with(|window, cx| window.click("agents-trigger", cx));
        None
    });
    shoot("tag-filter", &|s| {
        s.with(|window, cx| window.click("tag-filter-trigger", cx));
        None
    });
    shoot("sort-filter", &|s| {
        s.with(|window, cx| window.click("sort-filter-trigger", cx));
        None
    });
    shoot("search-tag", &|s| {
        s.with(|window, cx| {
            window.click("search", cx);
            window.input("tag:horror", cx);
        });
        None
    });
    for (name, page) in [
        ("settings-library", Page::Library),
        ("settings-appearance", Page::Appearance),
        ("settings-links", Page::Links),
        ("settings-accounts", Page::Accounts),
        ("settings-apps", Page::Apps),
        ("settings-runtimes", Page::Runtimes),
        ("settings-hooks", Page::Hooks),
    ] {
        shoot(name, &|s| {
            s.settings(page);
            if page == Page::Accounts {
                // The fixture has adult content on, so F95zone's row is last, below the fold.
                s.with(|window, cx| {
                    let at = window.find(("sign-in", 0usize)).bounds().center();
                    scroll(window, at, px(-5000.), cx);
                });
            }
            None
        });
    }
    shoot("discover", &|s| {
        s.cx.update(|cx| window::open_discover(None, cx));
        s.settle();
        None
    });
    shoot("discover-games", &|s| {
        // A signed-in itch.io account whose list was read before: Discover shows it at once.
        s.command(|core| {
            use aperto_core::model::StoreSite;
            use aperto_core::stores::{OwnedGame, Platform};
            let games = [
                ("Amber Tides", "Lowfield", vec![Platform::Mac, Platform::Windows]),
                ("Bramble Post", "Kettle & Co", vec![Platform::Windows]),
                ("Cinder Market", "Small Hours", vec![Platform::Windows, Platform::Linux]),
                ("Driftwood Diaries", "Moth Lantern", vec![Platform::Mac]),
                ("Echoes of the Orchard", "Pale Finch Games", vec![Platform::Windows]),
                ("Fernway Express", "Lowfield", vec![Platform::Web]),
                ("Glasshouse", "Tin Roof", vec![Platform::Mac, Platform::Windows, Platform::Linux]),
                ("Harbor Lights at Midnight, Director's Cut", "Small Hours", vec![Platform::Windows]),
                ("Inkwell Society", "Moth Lantern", vec![Platform::Windows]),
                ("Juniper Run", "Kettle & Co", vec![Platform::Mac, Platform::Windows]),
                ("Kite Season", "Pale Finch Games", vec![Platform::Windows]),
                ("Lumen Gardens", "Tin Roof", vec![Platform::Windows]),
            ];
            let games = games
                .into_iter()
                .enumerate()
                .map(|(index, (title, author, platforms))| OwnedGame {
                    site: StoreSite::Itch,
                    id: format!("key-{index}"),
                    game_id: index.to_string(),
                    title: title.into(),
                    page: format!("example.itch.io/game-{index}"),
                    // Placeholder art at itch.io's cover size.
                    cover: Some(format!("https://picsum.photos/seed/aperto-{index}/630/500")),
                    author: author.into(),
                    platforms,
                })
                .collect();
            core.stores.owned.lock().unwrap().insert(StoreSite::Itch, games);
            core.accounts.set(StoreSite::Itch, AccountState::SignedIn { name: "tester".into() });
            Ok(())
        });
        s.settle();
        s.cx.update(|cx| window::open_discover(Some(aperto_core::model::StoreSite::Itch), cx));
        // Covers download in the background.
        s.try_wait(15, |_| false);
        s.settle();
        None
    });
    shoot("remove-dialog", &|s| {
        s.select("Lantern Story");
        // The trash button's menu, then its "Remove from library" (an unregistered row, so its
        // handler's public entry point is called, which also closes the menu).
        s.with(|window, cx| window.click("delete-trigger", cx));
        s.settle();
        let main = s.main.clone();
        s.with(|window, cx| {
            let page = main.read(cx).page.clone();
            page.update(cx, |page, cx| page.request_delete(LANTERN.into(), DeleteMode::Remove, window, cx));
        });
        None
    });
    shoot("links-plus", &|s| {
        s.select("Lantern Story");
        // "+" beside the F95zone chip lists the other shown sites.
        s.with(|window, cx| window.click("link-add", cx));
        s.animate();
        None
    });
    shoot("link-dialog", &|s| {
        s.select("Lantern Story");
        // A site from the "+" menu opens the search-and-link dialog.
        s.with(|window, cx| window.click("link-add", cx));
        s.animate();
        s.with(|window, cx| window.click("link-add-steam", cx));
        None
    });
    // Not its own view: the tag manager is the Tags section of Settings > Links & tags.
    shoot("tag-manager", &|s| {
        s.settings(Page::Links);
        // The Tags section sits below the fold of the Settings pane (right of the window's centre).
        s.with(|window, cx| {
            let edit = window.find_by_label("Edit horror").bounds();
            let view = window.viewport_size();
            if edit.bottom() > view.height * 0.8 {
                let pane = point(view.width / 2. + px(120.), view.height / 2.);
                scroll(window, pane, pane.y - edit.center().y, cx);
            }
        });
        s.settle();
        s.with(|window, cx| click_at(window, window.find_by_label("Edit horror").bounds().center(), cx));
        None
    });
    shoot("lookalike-dialog", &|s| {
        s.select("Lantern Story");
        let look = aperto_core::library::LookAlike {
            folder: "/Games/Lantern_Story-1.2".into(),
            game_id: LANTERN.into(),
            game_name: "Lantern Story".into(),
            source_archive: None,
        };
        s.cx.update(|cx| aperto_app::ui::look_alike::ask(look, cx));
        s.animate();
        None
    });
    shoot("f95-link-dialog", &|s| {
        // As an F95zone Library link for a thread no game is linked to asks, with the best name
        // match chosen.
        let details = aperto_core::stores::f95::Details {
            name: "Lantern Story".into(),
            version: Some("v0.9.2".into()),
            developer: Some("Lamplight Games".into()),
            ..Default::default()
        };
        s.cx.update(|cx| aperto_app::ui::f95_link::ask("234261".into(), Some(details), cx));
        s.animate();
        None
    });
    shoot("hover-header", &|s| {
        s.select("Lantern Story");
        // Over the game's name: inside the header, above the action bar.
        s.with(|window, cx| {
            let play = window.find("play").bounds();
            window.pointer_move(point(play.center().x + px(120.), play.top() - px(90.)), None, cx);
        });
        None
    });

    assert!(failed.is_empty(), "states that could not be reached:\n{}", failed.join("\n"));
}

/// `.scratch/visual`, found above this crate (worktrees live inside the repository).
fn visual_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .map(|dir| dir.join(".scratch/visual"))
        .find(|dir| dir.join("fixture/make-run.sh").exists())
        .expect(".scratch/visual/fixture/make-run.sh above the crate")
}

/// Opens the app on a fresh run of the fixture (the empty library for `main-empty`), runs
/// `steps`, and saves the window, or the note `steps` returns. Every outcome leaves a file; an
/// error means the harness could not drive the app there.
fn shot(visual: &Path, out: &Path, name: &str, steps: &dyn Fn(&mut Session) -> Option<String>) -> Result<(), String> {
    let png = out.join(format!("{name}.png"));
    let txt = out.join(format!("{name}.txt"));
    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&txt);
    let run = if name.starts_with("main-empty") { "empty-native".to_string() } else { format!("native-{name}") };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut session = Session::open(&make_run(visual, &run));
        let note = steps(&mut session);
        if note.is_none() {
            session.settle();
            session.animate();
            let image = session.cx.capture_screenshot(session.window).expect("offscreen rendering");
            let colors: std::collections::HashSet<_> = image.pixels().step_by(97).map(|pixel| pixel.0).collect();
            assert!(colors.len() > 8, "the image is blank ({} colors)", colors.len());
            image.save(&png).unwrap();
        }
        note
    }));
    let (note, reached) = match result {
        Ok(None) => {
            println!("{name}.png");
            return Ok(());
        }
        Ok(Some(note)) => (note, true),
        Err(panic) => {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default();
            (format!("could not reach the state: {}", message.lines().next().unwrap_or_default()), false)
        }
    };
    println!("{name}: {note}");
    std::fs::write(&txt, format!("{note}\n")).unwrap();
    if reached { Ok(()) } else { Err(note) }
}

/// Points "Ashen Road" at a copy of its folder in the run with `files` added (a trailing `/`
/// makes a folder), then shows it, so the shared fixture keeps no mod files.
fn ashen_road_copy(s: &mut Session, files: &[String]) {
    let (id, folder) = s.read(|state| {
        let game = state.snapshot.library.games.iter().find(|game| game.name == "Ashen Road").unwrap();
        (game.id.clone(), PathBuf::from(&game.folder))
    });
    let copy = aperto_core::store::data_dir().join("games/Ashen Road");
    std::fs::create_dir_all(&copy).unwrap();
    for file in ["AshenRoad.exe", "readme.txt"] {
        std::fs::copy(folder.join(file), copy.join(file)).unwrap();
    }
    for file in files {
        let path = copy.join(file);
        if file.ends_with('/') {
            std::fs::create_dir_all(&path).unwrap();
        } else {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let data = if file == "doorstop_config.ini" { "[General]\nenabled = true\n" } else { "" };
            std::fs::write(&path, data).unwrap();
        }
    }
    s.command(move |core| aperto_core::library::relink(core, &id, &copy));
    s.select("Ashen Road");
    s.settle();
}

fn make_run(visual: &Path, name: &str) -> PathBuf {
    let output = std::process::Command::new(visual.join("fixture/make-run.sh")).arg(name).output().unwrap();
    assert!(output.status.success(), "make-run.sh {name} failed");
    PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
}

fn click_at(window: &mut Window, at: Point<gpui_kit::Pixels>, cx: &mut App) {
    window.pointer_move(at, None, cx);
    window.pointer_down(at, MouseButton::Left, cx);
    window.pointer_up(at, MouseButton::Left, cx);
}

fn scroll(window: &mut Window, at: Point<gpui_kit::Pixels>, dy: gpui_kit::Pixels, cx: &mut App) {
    window.pointer_move(at, None, cx);
    let event = ScrollEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), dy)), ..Default::default() };
    window.dispatch_event(event.to_platform_input(), cx);
    window.render_frame(cx);
}

/// The app with its main window open on one data folder.
struct Session {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    state: Entity<AppState>,
    main: Entity<MainWindow>,
}

impl Session {
    /// As `main.rs` starts the app, then waits for startup: the library, the startup scan, the
    /// update check and the account checks. The scan summary toast is dismissed (it reflects the
    /// owner's /Applications, not the fixture).
    fn open(run: &Path) -> Session {
        // SAFETY: Rust's own environment access is locked; core reads this through `data_dir`.
        unsafe { std::env::set_var("APERTO_DATA_DIR", run) };
        let text_system = TEXT_SYSTEM.get().expect("the Mac text system").clone();
        let mut cx = HeadlessAppContext::with_platform(
            text_system,
            Arc::new(aperto_app::ui::common::Assets),
            gpui_kit::platform::current_headless_renderer,
        );
        let state = cx.update(|cx| {
            gpui_kit::init(cx);
            aperto_app::theme::init(cx);
            cx.set_global(Windows::default());
            let state = AppState::init(&aperto_core::store::data_dir(), |_, _, _| {}, cx);
            window::open_main(cx);
            state
        });
        cx.run_until_parked();
        let window = cx.update(|cx| cx.global::<Windows>().main.expect("the main window"));
        let main = cx
            .update_window(window, |_, window, cx| {
                window.activate_window();
                let root = window.root::<Root>().flatten().expect("a kit root");
                root.read(cx).view().clone().downcast::<MainWindow>().unwrap_or_else(|_| panic!("the main window view"))
            })
            .unwrap();
        let mut session = Session { cx, window, state, main };
        session.wait("startup", 120, |s| {
            s.read(|state| {
                let Some(core) = &state.core else { return state.loaded || state.load_error.is_some() };
                state.loaded
                    && core.scans.last().is_some()
                    && !core.scans.scanning()
                    && !state.snapshot.scanning
                    && state.snapshot.checking_updates.is_none()
                    && core.accounts.all().iter().all(|(_, account)| *account != AccountState::Checking)
            })
        });
        session.settle();
        if session.has("dismiss-scan") {
            session.with(|window, cx| window.click("dismiss-scan", cx));
        }
        session.settle();
        session
    }

    fn read<R>(&self, f: impl FnOnce(&AppState) -> R) -> R {
        self.cx.read_entity(&self.state, |state, _| f(state))
    }

    /// Runs `f` in the main window, then lets deferred work run.
    fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        self.cx.run_until_parked();
        result
    }

    fn has(&mut self, id: &'static str) -> bool {
        self.with(|window, _| window.try_find(id).is_some_and(|found| found.visible()))
    }

    /// Core work through the app's command path, waited for.
    fn command(&mut self, work: impl FnOnce(&Arc<aperto_core::Aperto>) -> aperto_core::Result<()> + Send + 'static) {
        let task = self.cx.update(|cx| self.state.update(cx, |state, cx| state.command(cx, work)));
        task.detach();
        self.settle();
    }

    /// Clicks the game's sidebar row and returns its position.
    /// Clicks the game's first sidebar row and returns its position. Rows are tried in order: a
    /// game can show in several sections, so its place in the list is not its row's.
    fn select(&mut self, name: &str) -> usize {
        let mut row = 0;
        loop {
            assert!(self.has_row(row), "{name} is not listed");
            self.with(|window, cx| window.click(("game-row", row), cx));
            if self.read(|state| state.shown_game().is_some_and(|game| game.name == name)) {
                break;
            }
            row += 1;
        }
        self.settle();
        row
    }

    fn has_row(&mut self, row: usize) -> bool {
        self.with(|window, _| window.try_find(("game-row", row)).is_some())
    }

    /// The Settings tab on `page`.
    fn settings(&mut self, page: Page) {
        self.cx.update(|cx| window::open_settings(Some(page), cx));
        self.animate();
    }

    /// Lets tasks and image loads finish, drawing frames in real time.
    fn settle(&mut self) {
        for _ in 0..6 {
            self.with(|_, _| ());
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    /// Plays open transitions, which run on GPUI's test clock. 300 ms is enough for dialogs and
    /// popovers and stays under the 500 ms tooltip delay, so no tooltip shows.
    fn animate(&mut self) {
        for _ in 0..6 {
            self.cx.advance_clock(Duration::from_millis(50));
            self.with(|_, _| ());
        }
    }

    fn try_wait(&mut self, seconds: u64, mut done: impl FnMut(&mut Session) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            self.cx.run_until_parked();
            if done(self) {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn wait(&mut self, what: &str, seconds: u64, done: impl FnMut(&mut Session) -> bool) {
        assert!(self.try_wait(seconds, done), "timed out waiting for {what}");
    }
}
