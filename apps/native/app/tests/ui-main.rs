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
