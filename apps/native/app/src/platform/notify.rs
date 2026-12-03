//! System notifications (cookbook §13). Owner: platform. macOS delivers them only from the
//! bundled app, after the user allows them; clicking one brings the main window back (main.rs).

use gpui_kit::*;

/// Shows a notification only when no Aperto window is focused: in front of the user it would
/// be noise (Electron's rule).
pub fn notify_if_background(title: &str, body: &str, cx: &mut App) {
    let focused = cx
        .windows()
        .into_iter()
        .any(|handle| handle.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false));
    if focused {
        return;
    }
    // One tag per title, so "<A> is ready" and "<B> is ready" both stay in Notification Center.
    cx.show_system_notification(SystemNotification {
        tag: title.to_string().into(),
        title: title.to_string().into(),
        body: body.to_string().into(),
        actions: vec![],
    });
}
