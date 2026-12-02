//! The store sign-in window: a WKWebView in its own 480x720 window titled "Sign in", child of
//! the main window, Escape closes it, `target=_blank` https links open in the browser
//! (spec: stores.md §2; cookbook §17 NativeView). Owner: stores-a. STUB.

use aperto_core::accounts::{SignInPage, SignInResult};
use gpui_kit::*;

/// Opens the sign-in window for `page`. Resolves with the redirect (or poll) result and the
/// cookies of its data store; `None` when the user closed the window.
pub fn sign_in(page: SignInPage, cx: &mut App) -> Task<Option<SignInResult>> {
    let _ = (page, cx);
    log::warn!("The sign-in window is not built yet");
    Task::ready(None)
}

/// Deletes a store's web data store (sign-out).
pub fn clear_data(data_store: &str, cx: &mut App) {
    let _ = (data_store, cx);
}
