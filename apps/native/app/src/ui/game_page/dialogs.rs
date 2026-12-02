//! Dialogs on the game page: change icon/banner, remove/delete, restore plugins (spec:
//! ui-main.md §4.8, §4.4.3). Builders re-run on every render and read the page, so busy and
//! errors show live; none closes while its task runs.

use super::{DeleteMode, GamePage, Plugins};
use crate::theme::tokens;
use crate::ui::common;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::meta::artwork::ArtworkSource;
use aperto_core::model::{self, Kind, Slot};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{prelude::*, *};

fn description(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_sm().text_color(cx.theme().muted_foreground).child(text.into())
}

impl GamePage {
    pub(super) fn open_artwork(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        self.artwork_slot = slot;
        self.error = None;
        self.artwork_url.update(cx, |input, cx| input.set_value("", window, cx));
        self.artwork_url.read(cx).focus_handle(cx).focus(window, cx);
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(this) = page.upgrade() else { return dialog };
            let this_ref = this.read(cx);
            let Some(game) = this_ref.game(cx) else { return dialog };
            let slot = this_ref.artwork_slot;
            let busy = this_ref.busy();
            let url = this_ref.artwork_url.read(cx).value().trim().to_string();
            let custom = match slot {
                Slot::Banner => game.banner.is_some(),
                Slot::Icon => game.custom_icon == Some(true),
            };
            let error = this_ref.error.clone();
            let (choose, download, reset) = (page.clone(), page.clone(), page.clone());
            dialog
                .w(px(384.))
                .overlay_closable(!busy)
                .keyboard(!busy)
                .title(if slot == Slot::Banner { "Change banner" } else { "Change icon" })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(description("Paste an image address or choose a file. Aperto keeps a copy in the game’s .aperto folder.", cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child("Image address"))
                                .child(Input::new(&this_ref.artwork_url).id("artwork-url").disabled(busy)),
                        )
                        .when(custom, |this| {
                            let (text, link) = match slot {
                                Slot::Banner => ("This game has a banner. ", "Remove it"),
                                Slot::Icon => ("This game uses an icon you chose. ", "Use the original icon"),
                            };
                            this.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(text)
                                    .child(div().text_color(cx.theme().foreground).child(common::text_link("artwork-reset", link, move |_, window, cx| {
                                        reset.update(cx, |this, cx| this.reset_artwork(slot, window, cx)).ok();
                                    }))),
                            )
                        })
                        .when_some(error, |this, error| this.child(div().text_sm().text_color(tokens::destructive()).child(error))),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("artwork-file")
                                .outline()
                                .mr_auto()
                                .icon(Hugeicon::FolderOpen)
                                .label("Choose file…")
                                .disabled(busy)
                                .on_click(move |_, window, cx| {
                                    choose.update(cx, |this, cx| this.choose_artwork(slot, window, cx)).ok();
                                }),
                        )
                        .child(Button::new("artwork-download").primary().label("Download").loading(busy).disabled(busy || url.is_empty()).on_click(
                            move |_, window, cx| {
                                download.update(cx, |this, cx| this.download_artwork(slot, window, cx)).ok();
                            },
                        )),
                )
        });
    }

    fn set_artwork(&mut self, slot: Slot, source: ArtworkSource, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        self.run(
            window,
            cx,
            move |core| aperto_core::meta::artwork::set_artwork(core, &id, slot, source),
            |_, (), window, cx| window.close_dialog(cx),
        );
    }

    pub(super) fn download_artwork(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.artwork_url.read(cx).value().trim().to_string();
        if !url.is_empty() {
            self.set_artwork(slot, ArtworkSource::Url(url), window, cx);
        }
    }

    /// "Choose file…": the native picker, then the same command (core checks the file type).
    fn choose_artwork(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(file) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.set_artwork(slot, ArtworkSource::File(file), window, cx)).ok();
        })
        .detach();
    }

    fn reset_artwork(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        self.run(
            window,
            cx,
            move |core| match slot {
                Slot::Banner => aperto_core::meta::artwork::clear_banner(core, &id),
                Slot::Icon => aperto_core::meta::artwork::reset_icon(core, &id),
            },
            |_, (), window, cx| window.close_dialog(cx),
        );
    }

    /// The Remove / Delete confirmation. The browser-data box starts unticked every time and only
    /// applies to Remove.
    pub(super) fn open_confirm(&mut self, mode: DeleteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm = mode;
        self.delete_data = false;
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let Some(this) = page.upgrade() else { return dialog };
            let this_ref = this.read(cx);
            let Some(game) = this_ref.game(cx) else { return dialog };
            let busy = this_ref.busy();
            let mode = this_ref.confirm;
            let steam = model::steam_app(game).is_some();
            let trash = mode == DeleteMode::Trash;
            let text = match (trash, steam) {
                (true, true) => "Steam uninstalls the game, after asking you to confirm. Aperto then forgets the game, its icon, and its history, so installing it again adds it as new.",
                (true, false) => "Aperto moves the game's folder to the Trash, with any saves inside it, and its browser data too for NW.js games. Aperto then forgets the game, its icon, and its history, so downloading it again adds it as new.",
                (false, _) => "The game folder stays where it is, and later scans will not add it back. Restore it in Settings, under Library.",
            };
            let folder = this_ref.trash_folder.clone().filter(|_| trash);
            let nwjs_remove = game.kind() == Kind::Nwjs && !trash;
            let delete_data = this_ref.delete_data;
            let (tick, confirm) = (page.clone(), page.clone());
            let theme = cx.theme();
            dialog
                .w(px(384.))
                .overlay_closable(!busy)
                .keyboard(!busy)
                .title(SharedString::from(if trash { format!("Delete {}?", game.name) } else { format!("Remove {}?", game.name) }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(description(text, cx))
                        .when_some(folder, |this, folder| {
                            this.child(
                                div()
                                    .rounded(px(8.))
                                    .bg(theme.muted)
                                    .px_2()
                                    .py(px(6.))
                                    .font_family(crate::theme::MONO)
                                    .text_xs()
                                    .child(folder.to_string_lossy().into_owned()),
                            )
                        })
                        .when(nwjs_remove, |this| {
                            this.child(
                                gpui_kit::component::checkbox::Checkbox::new("delete-data")
                                    .checked(delete_data)
                                    .label("Also delete Aperto's browser data for this game. This can include saves.")
                                    .on_click(move |checked, _, cx| {
                                        tick.update(cx, |this, cx| {
                                            this.delete_data = *checked;
                                            cx.notify();
                                        })
                                        .ok();
                                    }),
                            )
                        }),
                )
                .footer(
                    DialogFooter::new()
                        .child(Button::new("confirm-cancel").outline().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(
                            Button::new("confirm-delete")
                                .danger()
                                .label(match (trash, steam) {
                                    (false, _) => "Remove",
                                    (true, true) => "Uninstall in Steam",
                                    (true, false) => "Move to Trash",
                                })
                                .disabled(busy)
                                .on_click(move |_, window, cx| {
                                    confirm.update(cx, |this, cx| this.remove(window, cx)).ok();
                                }),
                        ),
                )
        });
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        let trash = self.confirm == DeleteMode::Trash;
        let delete_data = self.delete_data && !trash;
        self.run(
            window,
            cx,
            move |core| aperto_core::library::remove(core, &id, delete_data, trash),
            |_, (), window, cx| window.close_dialog(cx),
        );
    }

    pub(super) fn open_restore_plugins(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let busy = page.upgrade().is_some_and(|this| this.read(cx).busy());
            let restore = page.clone();
            dialog
                .w(px(384.))
                .overlay_closable(!busy)
                .keyboard(!busy)
                .title("Restore original plugins?")
                .child(description("This puts back the plugin list from before Aperto first changed it.", cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("restore-cancel")
                                .outline()
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("restore-confirm").danger().label("Restore").disabled(busy).on_click(
                            move |_, window, cx| {
                                restore
                                    .update(cx, |this, cx| {
                                        let (Some(id), Plugins::Loaded(list)) = (this.game_id.clone(), &this.plugins)
                                        else {
                                            return;
                                        };
                                        let hash = list.hash.clone();
                                        this.run(
                                            window,
                                            cx,
                                            move |core| aperto_core::meta::plugins::restore_plugins(core, &id, &hash),
                                            |this, list, window, cx| {
                                                this.plugins = Plugins::Loaded(list);
                                                window.close_dialog(cx);
                                            },
                                        );
                                    })
                                    .ok();
                            },
                        )),
                )
        });
    }
}
