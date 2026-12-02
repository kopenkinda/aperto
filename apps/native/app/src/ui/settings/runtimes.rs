//! Settings > Runtimes: NW.js versions, the downloads Aperto keeps for Ren'Py, RPG Maker and
//! Epic games (spec: ui-settings.md §2.5).

use super::common;
use super::widgets::{self, count};
use super::{Choice, Settings};
use aperto_core::launch::components::{Component, ComponentKind};
use aperto_core::launch::nwjs;
use aperto_core::model::{self, Kind};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::Select;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::{prelude::*, *};

impl Settings {
    pub(super) fn runtimes_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let busy = self.task.read(cx).busy;
        let snapshot = self.state.read(cx).snapshot.clone();
        let mut installed = snapshot.library.runtimes.clone();
        installed.sort_by(|a, b| model::compare_versions(&b.version, &a.version));
        let newest = installed.first().map(|runtime| runtime.version.clone());
        let mut rows: Vec<AnyElement> = Vec::new();

        for (index, runtime) in installed.iter().enumerate() {
            let users =
                snapshot.library.games.iter().filter(|game| game.runtime.as_deref() == Some(&runtime.version)).count();
            let newest = newest.clone().unwrap_or_default();
            let outdated = users > 0 && model::compare_versions(&newest, &runtime.version).is_gt();
            let version = runtime.version.clone();
            let update = outdated.then(|| {
                let (from, to) = (version.clone(), newest.clone());
                let whom = if users == 1 { "its game".to_string() } else { format!("its {users} games") };
                Button::new(("update-runtime", index))
                    .outline()
                    .small()
                    .icon(IconName::ArrowUp)
                    .label(format!("Update {} to {newest}", if users == 1 { "game" } else { "games" }))
                    .tooltip(format!(
                        "Switch {whom} to NW.js {newest}. This version stays installed, so a game can go back to it."
                    ))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (from, to) = (from.clone(), to.clone());
                        widgets::run(&this.task, cx, move |core| nwjs::update_runtime(core, &from, &to), |_, _| {})
                    }))
            });
            let remove = Button::new(("remove-runtime", index))
                .ghost()
                .small()
                .label("Remove")
                .disabled(busy || users > 0)
                .when(users > 0, |button| button.tooltip("Assign another runtime to its games first"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let version = version.clone();
                    widgets::run(&this.task, cx, move |core| nwjs::remove_runtime(core, &version), |_, _| {})
                }));
            rows.push(
                row()
                    .child(
                        div()
                            .flex_1()
                            .child(format!("NW.js {}", runtime.version))
                            .child(div().ml_2().text_color(cx.theme().muted_foreground).child(if users > 0 {
                                count(users, "game", "games")
                            } else {
                                "unused".into()
                            }))
                            .flex(),
                    )
                    .children(update)
                    .child(remove)
                    .into_any_element(),
            );
        }

        for (index, download) in snapshot.runtime_downloads.iter().enumerate() {
            let version = download.version.clone();
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py(px(6.))
                    .pr_2()
                    .pl_4()
                    .child(Spinner::new().small())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("NW.js {} · {}", download.version, download.detail)),
                    )
                    .child(Button::new(("cancel-runtime", index)).ghost().small().label("Cancel").on_click(
                        cx.listener(move |this, _, _, cx| {
                            // Errors are ignored, as in Electron.
                            if let Some(core) = &this.state.read(cx).core {
                                core.runtime_downloads.cancel(&version);
                            }
                        }),
                    ))
                    .into_any_element(),
            );
        }

        let chosen = self.release.read(cx).selected_value().cloned();
        let already =
            chosen.as_ref().is_some_and(|version| installed.iter().any(|runtime| runtime.version == version.as_str()));
        let install = if self.releases.is_empty() {
            Button::new("load-releases")
                .outline()
                .icon(IconName::Download)
                .loading(self.loading_releases)
                .label(if installed.is_empty() { "Install NW.js" } else { "Install another version" })
                .disabled(busy)
                .on_click(cx.listener(|this, _, window, cx| this.load_releases(window, cx)))
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Select::new(&self.release).id("release").w(px(192.)))
                .child(
                    Button::new("install-runtime")
                        .primary()
                        .icon(IconName::Download)
                        .label("Install")
                        .disabled(busy || chosen.is_none() || already)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(version) = chosen.clone() else { return };
                            widgets::run(&this.task, cx, move |core| nwjs::install_runtime(core, &version), |_, _| {})
                        })),
                )
                .into_any_element()
        };
        rows.push(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_3()
                .child(div().flex().items_center().gap_2().child(install))
                .child(widgets::hint(
                    "Official macOS ARM64 builds, verified before installing. New games use the newest one.",
                ))
                .text_xs()
                .into_any_element(),
        );
        let components = self.components.clone();
        let of = |kind: ComponentKind| {
            components.as_ref().map(|list| list.iter().filter(|item| item.kind == kind).cloned().collect::<Vec<_>>())
        };
        let cheat_menu = of(ComponentKind::Game(Kind::Nwjs)).filter(|list| !list.is_empty());
        if let Some(list) = cheat_menu {
            rows.extend(self.downloads("nwjs", Some(list), None, cx));
        }

        let renpy = self.downloads(
            "renpy",
            of(ComponentKind::Game(Kind::Renpy)),
            Some("Games without their own Mac build run with the Ren'Py release they were made with. Each release is downloaded from renpy.org the first time a game needs it."),
            cx,
        );
        let rgss = self.downloads(
            "rgss",
            of(ComponentKind::Game(Kind::Rgss)),
            Some("These games run with mkxp-z and Kawariki's compatibility scripts, plus the RTP a game names. All are downloaded the first time a game needs them."),
            cx,
        );
        let epic = self.downloads(
            "epic",
            of(ComponentKind::Epic),
            Some("Epic games install through Legendary, the open-source Epic client. Its macOS build is downloaded from GitHub and verified the first time you sign in to Epic."),
            cx,
        );
        vec![
            common::section("NW.js", rows, cx).into_any_element(),
            common::section("Ren'Py", renpy, cx).into_any_element(),
            common::section("RPG Maker XP–VX Ace", rgss, cx).into_any_element(),
            common::section("Epic Games", epic, cx).into_any_element(),
        ]
    }

    /// Electron's `Downloads` list: each removable, then the hint (`None` items: still reading).
    fn downloads(
        &mut self,
        key: &'static str,
        items: Option<Vec<Component>>,
        hint: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let busy = self.task.read(cx).busy;
        let muted = cx.theme().muted_foreground;
        let mut rows: Vec<AnyElement> = items
            .iter()
            .flatten()
            .enumerate()
            .map(|(index, item)| {
                let id = item.id.clone();
                row()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .child(item.name.clone())
                            .child(div().ml_2().text_color(muted).child(model::format_size(item.size))),
                    )
                    .child(
                        Button::new((SharedString::from(format!("remove-{key}")), index))
                            .ghost()
                            .small()
                            .label("Remove")
                            .tooltip("Downloaded again the next time a game needs it")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_component(id.clone(), cx))),
                    )
                    .into_any_element()
            })
            .collect();
        if let Some(hint) = hint {
            let text = match &items {
                None => "Reading downloads…".to_string(),
                Some(list) if list.is_empty() => format!("Nothing downloaded yet. {hint}"),
                Some(_) => hint.to_string(),
            };
            rows.push(div().px_4().py_3().text_xs().text_color(muted).child(widgets::hint(text)).into_any_element());
        }
        rows
    }

    /// Fetches the release list; only this button spins meanwhile (Electron spun it for any
    /// Settings task, SUSPECT).
    fn load_releases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading_releases = true;
        let job = self.state.update(cx, |state, cx| state.command(cx, |_| nwjs::releases()));
        self.task.update(cx, |task, cx| {
            task.busy = true;
            task.error = None;
            cx.notify();
        });
        let window = window.window_handle();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            window
                .update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.loading_releases = false;
                        this.task.update(cx, |task, cx| {
                            task.busy = false;
                            task.error = result.as_ref().err().and_then(widgets::shown_error);
                            cx.notify();
                        });
                        let Ok(releases) = result else { return };
                        let items: Vec<Choice> = releases
                            .iter()
                            .enumerate()
                            .map(|(index, release)| {
                                let label = if index == 0 {
                                    format!("{} (latest)", release.version)
                                } else {
                                    release.version.clone()
                                };
                                Choice::new(release.version.clone(), label)
                            })
                            .collect();
                        let first = items.first().map(|item| item.value.clone());
                        this.release.update(cx, |select, cx| {
                            select.set_items(items, window, cx);
                            if let Some(first) = &first {
                                select.set_selected_value(first, window, cx);
                            }
                        });
                        this.releases = releases;
                        cx.notify();
                    })
                    .ok();
                })
                .ok();
        })
        .detach();
    }
}

fn row() -> Div {
    div().flex().items_center().gap_3().py(px(6.)).pr_2().pl_4()
}
