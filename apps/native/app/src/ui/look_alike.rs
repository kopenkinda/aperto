//! The question when a folder the user brought in (From a folder…, Unarchive, a store download)
//! looks like a game already in the library (CONTRACT "Look-alike folders"): update that game,
//! add the folder as a separate game, or leave both as they are. Nothing is ever deleted.

use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::{self, Button};
use aperto_core::library::{self, LookAlike};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{prelude::*, *};

/// Asks about `look` in the main window (opening it if needed), over any dialog already open.
pub fn ask(look: LookAlike, cx: &mut App) {
    crate::window::with_main_window(cx, move |window, cx| {
        window.open_dialog(cx, move |dialog, _, cx| {
            let (update, separate) = (look.clone(), look.clone());
            common::dialog(dialog, "Already in your library", cx)
                // Three buttons and a game's name do not fit the usual 386.
                .w(px(512.))
                .child(div().type_sm().text_color(cx.theme().muted_foreground).child(look.to_string()))
                .footer(
                    common::dialog_footer(cx)
                        .child(
                            Button::new("look-alike-cancel")
                                .outline()
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("look-alike-separate").outline().label("Add as a separate game").on_click(
                            move |_, window, cx| choose(separate.clone(), library::add_separately, window, cx),
                        ))
                        .child(
                            Button::new("look-alike-update")
                                .primary()
                                .min_w_0()
                                .flex_shrink(1.)
                                .label(format!("Update {}", look.game_name))
                                .on_click(move |_, window, cx| {
                                    choose(update.clone(), library::update_from, window, cx)
                                }),
                        ),
                )
        });
    });
}

/// Runs the chosen answer, then shows the game that has the folder; a failure shows as a toast.
fn choose(
    look: LookAlike,
    answer: fn(&aperto_core::Aperto, &LookAlike) -> aperto_core::Result<String>,
    window: &mut Window,
    cx: &mut App,
) {
    window.close_dialog(cx);
    let state = AppState::global(cx);
    let job = state.update(cx, |state, cx| state.command(cx, move |core| answer(core, &look)));
    let handle = window.window_handle();
    cx.spawn(async move |cx| match job.await {
        Ok(id) => state.update(cx, |state, cx| state.select(Some(id), cx)),
        Err(error) => {
            handle.update(cx, |_, window, cx| window.push_notification(error.to_string(), cx)).ok();
        }
    })
    .detach();
}
