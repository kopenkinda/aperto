//! Headless UI tests (gpui-cookbook.md §16). Each test gets its own temp data folder.

use aperto_app::state::AppState;
use aperto_app::window::{self, Windows};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

const LIBRARY: &str = r#"{
  "version": 1,
  "games": [
    {"id":"0c7b4a4e-7d2b-4e43-9c41-3f1f2a6b9d10","folder":"GAMES/Moon Road","root":"GAMES/Moon Road","name":"Moon Road","tags":[],"artwork":null,"runtime":null,"flags":[],"addedAt":"2026-01-01T00:00:00.000Z","lastPlayed":null,"removed":false},
    {"id":"6a1f0d3e-58a4-4d8f-9a55-2b8f8f2b7c11","folder":"GAMES/Ember","root":"GAMES/Ember","name":"Ember","tags":[],"artwork":null,"runtime":null,"flags":[],"addedAt":"2026-02-01T00:00:00.000Z","lastPlayed":null,"removed":false}
  ],
  "runtimes": [], "launches": [], "backups": []
}"#;

/// Opens the real main window over a temp library holding `library`. `GAMES` in it stands for a
/// temp folder where each game gets a real folder, so the startup clean-up keeps them.
fn open(cx: &mut TestAppContext, library: &str) -> (tempfile::TempDir, Entity<AppState>, AnyWindowHandle) {
    let dir = tempfile::tempdir().unwrap();
    let games = dir.path().join("games");
    for name in ["Moon Road", "Ember"] {
        std::fs::create_dir_all(games.join(name)).unwrap();
        std::fs::write(games.join(name).join("package.json"), r#"{"main":"index.html"}"#).unwrap();
    }
    let library = library.replace("GAMES", &games.to_string_lossy());
    std::fs::write(dir.path().join("library.json"), library).unwrap();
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

#[gpui_kit::test]
async fn opens_the_library_and_shows_the_first_game_by_name_until_one_is_picked(cx: &mut TestAppContext) {
    let (_dir, state, window) = open(cx, LIBRARY);
    state.read_with(cx, |state, _| {
        assert!(state.loaded && state.load_error.is_none());
        assert_eq!(state.shown_game().unwrap().name, "Ember");
    });
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(("game-row", 1usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    state.read_with(cx, |state, _| assert_eq!(state.shown_game().unwrap().name, "Moon Road"));
}

#[gpui_kit::test]
async fn an_unreadable_library_opens_the_window_with_the_error_and_no_core(cx: &mut TestAppContext) {
    let (dir, state, window) = open(cx, "{ not json");
    state.read_with(cx, |state, _| {
        assert!(state.core.is_none());
        assert!(state.load_error.as_deref().unwrap().contains("It has not been replaced."));
    });
    cx.update_window(window, |_, window, cx| window.render_frame(cx)).unwrap();
    assert_eq!(std::fs::read_to_string(dir.path().join("library.json")).unwrap(), "{ not json");
}
