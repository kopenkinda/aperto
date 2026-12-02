//! Headless tests for the macOS glue (platform builder).

use aperto_app::platform::notify::notify_if_background;
use gpui_kit::{AppContext as _, Render, TestAppContext, VisualTestContext, Window, div};

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        div()
    }
}

#[gpui_kit::test]
async fn notifies_only_while_no_aperto_window_is_focused(cx: &mut TestAppContext) {
    let window = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_app_identity("com.aperto.desktop", "Aperto");
        gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Blank)).unwrap().0
    });
    let cx = &mut VisualTestContext::from_window(window, cx);
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    // Core events reach the app outside any window's event, so no window is leased here.
    cx.cx.update(|cx| notify_if_background("Moon Road is ready", "Downloaded from GOG and added to your library.", cx));
    assert!(cx.shown_system_notifications().is_empty());

    cx.deactivate_window();
    cx.cx.update(|cx| notify_if_background("Moon Road is ready", "Downloaded from GOG and added to your library.", cx));
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title.as_ref(), "Moon Road is ready");
}
