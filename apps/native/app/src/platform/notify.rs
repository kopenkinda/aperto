//! System notifications (cookbook §13). Owner: platform. Delivered only from the bundled app.

use gpui_kit::*;

/// Shows a notification only when no Aperto window is focused (Electron's rule).
pub fn notify_if_background(title: &str, body: &str, cx: &mut App) {
    if cx.active_window().is_some() {
        return;
    }
    cx.show_system_notification(SystemNotification {
        tag: "aperto".into(),
        title: title.to_string().into(),
        body: body.to_string().into(),
        actions: vec![],
    });
}
