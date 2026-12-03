//! Headless tests for the store account rows (Settings > Accounts, Add games): each
//! `AccountState` shows its own copy and controls.

use aperto_app::state::AppState;
use aperto_app::ui::settings::accounts::AccountRow;
use aperto_core::accounts::AccountState;
use aperto_core::model::StoreSite;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, TestAppContext, Window,
    div,
};
use std::time::{Duration, Instant};

struct Rows(Vec<Entity<AccountRow>>);

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.0.clone())
    }
}

/// A window with one account row per store over an empty temp library, once startup has
/// settled every account (so it cannot overwrite the states a test sets).
fn open(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<AppState>, AnyWindowHandle) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("library.json"),
        r#"{"version":1,"games":[],"runtimes":[],"launches":[],"backups":[]}"#,
    )
    .unwrap();
    let state = cx.update(|cx| {
        gpui_kit::init(cx);
        aperto_app::theme::init(cx);
        AppState::init(dir.path(), |_, _, _| {}, cx)
    });
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    let started = Instant::now();
    while core.accounts.all().iter().any(|(_, state)| *state == AccountState::Checking)
        && started.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let window = cx.update(|cx| {
        let options = gpui_kit::WindowOptions::default();
        let (handle, _) = gpui_kit::open_window(options, cx, |window, cx| {
            let rows =
                StoreSite::ALL.into_iter().map(|store| cx.new(|cx| AccountRow::new(store, true, window, cx))).collect();
            cx.new(|_| Rows(rows))
        })
        .unwrap();
        handle
    });
    cx.run_until_parked();
    (dir, state, window)
}

fn shows_text(window: &Window, text: &str) -> bool {
    gpui_kit::base::test_support::texts(window).iter().any(|shown| shown.text() == text)
}

#[gpui_kit::test]
async fn each_account_state_shows_its_copy_and_controls(cx: &mut TestAppContext) {
    let (_dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    core.accounts.set(StoreSite::Steam, AccountState::Checking);
    core.accounts.set(StoreSite::Epic, AccountState::Expired { name: "Ann".into() });
    core.accounts.set(StoreSite::Gog, AccountState::SignedIn { name: "Bea".into() });
    cx.run_until_parked();

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        // Checking: the sign-in button waits, disabled, under muted "Checking…".
        let steam = window.find(("sign-in", StoreSite::Steam as usize));
        assert_eq!(steam.disabled(), Some(true));
        assert!(shows_text(window, "Checking…"));

        // Expired: signing in again is offered, with the expired copy.
        let epic = window.find(("sign-in", StoreSite::Epic as usize));
        assert_ne!(epic.disabled(), Some(true));
        assert_eq!(epic.label(), Some("Sign in to Epic Games"));
        assert!(shows_text(window, "Session expired. Sign in again."));
        assert!(window.try_find(("sign-out", StoreSite::Epic as usize)).is_none());

        // Signed in: the name, "Your games" and "Sign out".
        assert!(shows_text(window, "Signed in as Bea"));
        assert!(window.try_find(("your-games", StoreSite::Gog as usize)).is_some());
        assert_eq!(window.find(("sign-out", StoreSite::Gog as usize)).label(), Some("Sign out"));
        assert!(window.try_find(("sign-in", StoreSite::Gog as usize)).is_none());

        // Signed out: Steam-style stores offer their page, itch.io its key form.
        assert!(window.try_find(("sign-in", StoreSite::Dlsite as usize)).is_some());
        assert_eq!(window.find("itch-sign-in").disabled(), Some(true), "a blank key cannot be sent");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn an_account_that_expires_while_shown_asks_to_sign_in_again(cx: &mut TestAppContext) {
    let (_dir, state, window) = open(cx);
    let core = state.read_with(cx, |state, _| state.core.clone().unwrap());
    core.accounts.set(StoreSite::Steam, AccountState::SignedIn { name: "Cid".into() });
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("sign-out", StoreSite::Steam as usize)).is_some());
    })
    .unwrap();

    // A store refused the credential (401/403).
    core.accounts.expire(StoreSite::Steam);
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("sign-out", StoreSite::Steam as usize)).is_none());
        assert_eq!(window.find(("sign-in", StoreSite::Steam as usize)).label(), Some("Sign in to Steam"));
        assert!(shows_text(window, "Session expired. Sign in again."));
    })
    .unwrap();
}
