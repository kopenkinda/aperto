//! The page of an archived entry (Press installed): name, file, size, "Unarchive" with progress
//! and Stop, "Show in Finder", and the password dialog 7zz asks for (owner decision).

use super::GamePage;
use crate::theme::Type as _;
use crate::ui::common::{self, Button, Hugeicon};
use aperto_core::Cancel;
use aperto_core::model;
use aperto_core::scan::archives::{ArchivedEntry, PasswordNeeded};
use aperto_core::task::Progress;
use futures::StreamExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::{prelude::*, *};
use std::path::{Path, PathBuf};

/// The unarchive in progress (one at a time); it goes on when another entry is shown.
#[derive(Default)]
pub(super) struct ArchiveJob {
    archive: Option<PathBuf>,
    cancel: Cancel,
    progress: Option<Progress>,
    error: Option<(PathBuf, String)>,
    /// The password field while 7zz asks, and its Return handler.
    password: Option<(Entity<InputState>, Subscription)>,
}

/// The size shown on an archive's page, read once per archive rather than on every frame.
#[derive(Default)]
pub(super) struct ArchiveSize(Option<(PathBuf, u64)>);

impl ArchiveSize {
    fn of(&mut self, path: &Path) -> u64 {
        match &self.0 {
            Some((known, size)) if known == path => *size,
            _ => {
                let size = std::fs::metadata(path).map_or(0, |meta| meta.len());
                self.0 = Some((path.to_path_buf(), size));
                size
            }
        }
    }
}

impl GamePage {
    pub(super) fn render_archive(
        &mut self,
        entry: &ArchivedEntry,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = self.archive_size.of(&entry.path);
        let theme = cx.theme();
        let running = self.archive.archive.as_deref() == Some(entry.path.as_path());
        let other = self.archive.archive.is_some() && !running;
        let progress = self.archive.progress.clone().filter(|_| running);
        let error = self.archive.error.clone().filter(|(path, _)| *path == entry.path).map(|(_, error)| error);
        let path = entry.path.clone();
        let file: SharedString = entry.path.to_string_lossy().into_owned().into();
        let fact = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(div().type_xs().text_color(theme.muted_foreground).child(label))
                .child(div().truncate().child(value))
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(256.))
                    .flex()
                    .items_end()
                    .gap_5()
                    .px_8()
                    .pb_6()
                    .child(
                        div()
                            .size(px(112.))
                            .flex_shrink_0()
                            .rounded(px(18.))
                            .bg(theme.muted)
                            .border_1()
                            .border_color(theme.foreground.opacity(0.1))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(common::icon(Hugeicon::Archive, 40.).text_color(theme.muted_foreground)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().type_3xl().font_weight(FontWeight::SEMIBOLD).child(entry.name.clone()))
                                    .child(
                                        div()
                                            .rounded(px(6.))
                                            .bg(theme.secondary)
                                            .px_2()
                                            .py(px(2.))
                                            .type_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child("Archived"),
                                    ),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .truncate()
                                    .type_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(file.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_8()
                    .border_y_1()
                    .border_color(theme.border)
                    .bg(crate::theme::tokens::card().opacity(0.4))
                    .px_8()
                    .py_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                // Play's size and its 1px inset (see `render_actions`).
                                Button::new("unarchive")
                                    .primary()
                                    .large()
                                    .m(px(1.))
                                    .h(px(42.))
                                    .min_w(px(142.))
                                    .text_base()
                                    .font_weight(FontWeight::MEDIUM)
                                    .icon(Hugeicon::Archive)
                                    .label("Unarchive")
                                    .loading(running)
                                    .disabled(other)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.unarchive(path.clone(), None, window, cx)
                                    })),
                            )
                            .when(running, |this| {
                                this.child(
                                    Button::new("stop-unarchive")
                                        .outline()
                                        .large()
                                        .h(px(44.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .label("Stop")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.archive.cancel.cancel();
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_8()
                            .text_sm()
                            .min_w_0()
                            .child(fact("Size", model::format_size(size)))
                            .when_some(progress, |this, progress| {
                                let percent = progress
                                    .fraction
                                    .map(|fraction| format!(" {}%", (fraction * 100.).round()))
                                    .unwrap_or_default();
                                this.child(fact("Progress", format!("{}{percent}", progress.detail)))
                            }),
                    )
                    .child({
                        let path = entry.path.clone();
                        div().ml_auto().child(
                            Button::new("archive-finder")
                                .outline()
                                .large()
                                .icon(Hugeicon::FolderOpen)
                                .accessibility_label("Show in Finder")
                                .tooltip("Show in Finder")
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                        )
                    }),
            )
            .when_some(error, |this, error| {
                this.child(div().px_8().py_6().child(common::alert(
                    true,
                    None,
                    None,
                    Some(div().child(error).into_any_element()),
                    cx,
                )))
            })
            .into_any_element()
    }

    /// Extracts beside the archive with Press, then shows the game it became.
    fn unarchive(&mut self, archive: PathBuf, password: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.archive.archive.is_some() {
            return;
        }
        let cancel = Cancel::new();
        self.archive = ArchiveJob { archive: Some(archive.clone()), cancel: cancel.clone(), ..Default::default() };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Progress>();
        let path = archive.clone();
        let task = self.state.update(cx, |state, cx| {
            state.command(cx, move |core| {
                let folder = aperto_core::scan::archives::unarchive(
                    core,
                    &path,
                    password.as_deref(),
                    &cancel,
                    &move |progress| {
                        let _ = tx.unbounded_send(progress);
                    },
                )?;
                Ok(game_in(core, &folder))
            })
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(progress) = rx.next().await {
                if this
                    .update(cx, |this, cx| {
                        this.archive.progress = Some(progress);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.archive = ArchiveJob::default();
                match result {
                    Ok(game) => {
                        if let Some(id) = game {
                            this.state.update(cx, |state, cx| state.select(Some(id), cx));
                        }
                    }
                    Err(error) if error.is::<PasswordNeeded>() => this.ask_password(archive, window, cx),
                    Err(error) if !aperto_core::error::is_cancelled(&error) => {
                        this.archive.error = Some((archive, error.to_string()))
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 7zz needs a password: ask for it (never stored), then try again with it. Return submits.
    fn ask_password(&mut self, archive: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).masked(true));
        input.read(cx).focus_handle(cx).focus(window, cx);
        let submit_on_return = {
            let archive = archive.clone();
            cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit_password(archive.clone(), window, cx);
                }
            })
        };
        self.archive.password = Some((input.clone(), submit_on_return));
        let page = cx.entity().downgrade();
        let state = self.state.read(cx);
        let name = state.snapshot.archives.iter().find(|entry| entry.path == archive).map(|entry| entry.name.clone());
        let title = format!("Unarchive {}", name.unwrap_or_default());
        window.open_dialog(cx, move |dialog, _, cx| {
            let (submit, archive) = (page.clone(), archive.clone());
            common::dialog(dialog, title.clone(), cx)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .type_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("This archive needs a password."),
                        )
                        .child(Input::new(&input).id("archive-password")),
                )
                .footer(
                    common::dialog_footer(cx)
                        .child(
                            Button::new("password-cancel")
                                .outline()
                                .font_weight(FontWeight::MEDIUM)
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("password-unarchive")
                                .primary()
                                .font_weight(FontWeight::MEDIUM)
                                .label("Unarchive")
                                .on_click(move |_, window, cx| {
                                    let archive = archive.clone();
                                    submit.update(cx, |this, cx| this.submit_password(archive, window, cx)).ok();
                                }),
                        ),
                )
        });
    }

    fn submit_password(&mut self, archive: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some((input, _)) = self.archive.password.take() else { return };
        let password = input.read(cx).value().to_string();
        window.close_dialog(cx);
        self.unarchive(archive, Some(password).filter(|password| !password.is_empty()), window, cx);
    }
}

/// The library game whose folder is `folder` (the unarchived copy), to show it next.
fn game_in(core: &aperto_core::Aperto, folder: &Path) -> Option<String> {
    let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    core.library()
        .listed()
        .find(|game| Path::new(&game.folder) == folder || Path::new(&game.root).starts_with(&folder))
        .map(|game| game.id.clone())
}
