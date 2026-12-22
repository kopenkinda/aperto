//! Headless tests of the main window: search, selection, archived entries.

use aperto_app::state::AppState;
use aperto_app::window::{self, Windows};
use aperto_core::scan::archives::ArchivedEntry;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

// `GAMES` stands for a temp folder holding each game, so the startup clean-up keeps them.
const LIBRARY: &str = r#"{
  "version": 1,
  "games": [
    {"id":"0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10","folder":"GAMES/Moon Road","root":"GAMES/Moon Road","name":"Moon Road","tags":["rpg"],"artwork":null,"runtime":null,"flags":[],"addedAt":"2026-01-01T00:00:00.000Z","lastPlayed":null,"removed":false},
    {"id":"6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11","folder":"GAMES/Ember","root":"GAMES/Ember","name":"Ember","tags":["horror","short"],"artwork":null,"runtime":null,"flags":[],"addedAt":"2026-02-01T00:00:00.000Z","lastPlayed":null,"removed":false}
  ],
  "runtimes": [], "launches": [], "backups": []
}"#;

fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<AppState>, AnyWindowHandle) {
    // Core's startup threads (account checks) report changes from their own threads, which the
    // test scheduler would flag as nondeterminism at random.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    let games = dir.path().join("games");
    for name in ["Moon Road", "Ember"] {
        std::fs::create_dir_all(games.join(name)).unwrap();
        std::fs::write(games.join(name).join("package.json"), r#"{"main":"index.html"}"#).unwrap();
    }
    std::fs::write(dir.path().join("library.json"), LIBRARY.replace("GAMES", &games.to_string_lossy())).unwrap();
    let state = cx.update(|cx| {
        gpui_kit::init(cx);
        aperto_app::theme::init(cx);
        cx.set_global(Windows::default());
        let state = AppState::init(dir.path(), |_, _, _| {}, cx);
        window::open_main(cx);
        state
    });
    cx.run_until_parked();
    let handle = cx.update(|cx| cx.global::<Windows>().main.unwrap());
    (dir, state, handle)
}

fn shown(state: &Entity<AppState>, cx: &mut TestAppContext) -> String {
    state.read_with(cx, |state, _| state.shown_game().unwrap().name.clone())
}

#[gpui_kit::test]
async fn search_narrows_the_list_by_name_or_tag_prefix_and_a_click_opens_the_match(cx: &mut TestAppContext) {
    let (_dir, state, window) = open(cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("search", cx);
        window.input("moon", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("game-row", 1usize)).is_none());
        window.click(("game-row", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(shown(&state, cx), "Moon Road");

    // `tag:` terms match the start of a tag, and a search never changes what is selected.
    state.update(cx, |state, cx| {
        state.search = "tag:hor".into();
        cx.notify();
    });
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        let names: Vec<&str> = state.visible_games().iter().map(|game| game.name.as_str()).collect();
        assert_eq!(names, ["Ember"]);
    });
    assert_eq!(shown(&state, cx), "Moon Road");
}

#[gpui_kit::test]
async fn an_archived_entry_lists_after_the_games_and_its_page_offers_unarchive(cx: &mut TestAppContext) {
    let (dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    let path = dir.path().join("Night Train v1.2.zip");
    core.scans.archives.lock().unwrap().push(ArchivedEntry { path, name: "Night Train".into() });
    core.changed();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("unarchive").is_none());
        window.click(("archive-row", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("unarchive").is_some());
        assert!(window.try_find("play").is_none());
        // Picking a game leaves the archive.
        window.click(("game-row", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("unarchive").is_none());
    })
    .unwrap();
    assert_eq!(shown(&state, cx), "Ember");
}

/// Types launch flags into Ember's field, then taps `target` with no frame between mouse down
/// and up (a trackpad tap), so the field's Blur comes after the page leaves Ember. Returns the
/// selection after the tap and Ember's saved flags.
fn type_flags_then_tap(target: gpui_kit::ElementId, cx: &mut TestAppContext) -> (String, Vec<String>) {
    use gpui_kit::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, ScrollDelta, point, px};
    let (dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    let path = dir.path().join("Night Train v1.2.zip");
    core.scans.archives.lock().unwrap().push(ArchivedEntry { path, name: "Night Train".into() });
    core.changed();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.scroll("game-name", ScrollDelta::Pixels(point(px(0.), px(-2000.))), cx);
        window.click("game-flags-field", cx);
        window.input("--disable-gpu", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        let position = window.find(target).bounds().center();
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false };
        window.dispatch_event(down.to_platform_input(), cx);
        window.dispatch_event(MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        let ember = state.snapshot.library.games.iter().find(|game| game.name == "Ember").unwrap();
        (state.selected.clone().unwrap(), ember.flags.clone())
    })
}

#[gpui_kit::test]
async fn unsaved_launch_flags_are_saved_to_their_game_when_a_click_switches_games(cx: &mut TestAppContext) {
    let (selected, flags) = type_flags_then_tap(("game-row", 1usize).into(), cx);
    assert_eq!(selected, "0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10");
    assert_eq!(flags, ["--disable-gpu"]);
}

#[gpui_kit::test]
async fn unsaved_launch_flags_are_saved_when_a_click_opens_an_archived_entry(cx: &mut TestAppContext) {
    let (selected, flags) = type_flags_then_tap(("archive-row", 0usize).into(), cx);
    assert!(selected.ends_with("Night Train v1.2.zip"));
    assert_eq!(flags, ["--disable-gpu"]);
}

#[gpui_kit::test]
async fn opening_the_tag_filter_lets_you_type_a_search_at_once(cx: &mut TestAppContext) {
    let (_dir, _state, window) = open(cx);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("tag-filter-trigger", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("tag-filter-row", 0usize)).is_some());
        window.input("zzz", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("tag-filter-row", 0usize)).is_none());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_private_collection_and_its_games_stay_out_until_the_shortcut_shows_them(cx: &mut TestAppContext) {
    let (_dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    let ember = "6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11".to_string();
    let secret = aperto_core::settings::create_collection(&core, "Secret", vec![ember], None).unwrap();
    aperto_core::settings::set_collection_private(&core, &secret, true).unwrap();
    cx.run_until_parked();
    let listed = |cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| {
            let games = state.snapshot.library.games.iter().map(|game| game.name.clone()).collect::<Vec<_>>();
            (games, state.snapshot.library.collections.len())
        })
    };
    let chip = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("private-shown").is_some()
        })
        .unwrap()
    };
    assert_eq!(listed(cx), (vec!["Moon Road".to_string()], 0));
    assert!(!chip(cx));

    cx.simulate_keystrokes(window, "cmd-shift-p");
    cx.run_until_parked();
    assert_eq!(listed(cx), (vec!["Moon Road".to_string(), "Ember".to_string()], 1));
    assert!(chip(cx));

    // The chip hides them again at once, without waiting for the next snapshot.
    cx.update_window(window, |_, window, cx| {
        use gpui_kit::{InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};
        let position = window.find("private-shown").bounds().center();
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false };
        window.dispatch_event(down.to_platform_input(), cx);
        window.dispatch_event(MouseUpEvent { button, position, modifiers, click_count: 1 }.to_platform_input(), cx);
    })
    .unwrap();
    assert_eq!(listed(cx), (vec!["Moon Road".to_string()], 0));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("private-shown").is_none());
        assert!(window.try_find(("game-row", 1usize)).is_none());
    })
    .unwrap();

    // Hiding closes an open dialog, which may name a private game.
    cx.simulate_keystrokes(window, "cmd-shift-p");
    cx.update(|cx| aperto_app::ui::f95_link::ask("1".into(), None, cx));
    cx.run_until_parked();
    let dialog = |cx: &mut TestAppContext| {
        use gpui_kit::component::WindowExt as _;
        cx.update_window(window, |_, window, cx| window.has_active_dialog(cx)).unwrap()
    };
    assert!(dialog(cx));
    cx.simulate_keystrokes(window, "cmd-shift-p");
    assert!(!dialog(cx));
    assert_eq!(listed(cx), (vec!["Moon Road".to_string()], 0));
    cx.run_until_parked();

    // Settings assigns another shortcut: the keystroke typed there becomes it without acting.
    cx.update(|cx| window::open_settings(Some(aperto_app::ui::settings::Page::Library), cx));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("private-shortcut", cx);
    })
    .unwrap();
    for (keys, shown) in [("cmd-alt-k", false), ("cmd-shift-p", false), ("cmd-alt-k", true)] {
        cx.simulate_keystrokes(window, keys);
        cx.run_until_parked();
        assert_eq!(state.read_with(cx, |state, _| state.private_shown), shown, "after {keys}");
    }
}

#[gpui_kit::test]
async fn confirming_remove_takes_the_game_it_was_asked_about_out_of_the_library(cx: &mut TestAppContext) {
    use aperto_app::ui::{game_page::DeleteMode, main_window::MainWindow};
    let (_dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    cx.update_window(window, |_, window, cx| {
        let root = window.root::<gpui_kit::base::Root>().flatten().unwrap();
        let main = root.read(cx).view().clone().downcast::<MainWindow>().ok().unwrap();
        let (page, ember) = (main.read(cx).page.clone(), "6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11");
        page.update(cx, |page, cx| page.request_delete(ember.into(), DeleteMode::Remove, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("confirm-delete", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let names: Vec<String> = core.library().listed().map(|game| game.name.clone()).collect();
    assert_eq!(names, ["Moon Road"]);
}

#[gpui_kit::test]
async fn return_in_the_link_dialogs_search_keeps_the_dialog_open(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    let (_dir, _state, window) = open(cx);
    cx.update_window(window, |_, window, cx| {
        // Signed out of F95zone, so the search needs no network.
        let ember = "6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11";
        aperto_app::ui::metadata_dialog::open(ember.into(), aperto_core::model::Site::F95, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("link-search", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| assert!(window.has_active_dialog(cx))).unwrap();
}
