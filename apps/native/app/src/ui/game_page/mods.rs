//! The game page's tabs when a game has mods or is a Unity game (Overview, Mods), and its BepInEx:
//! adding it, switching it off, and its mods. The RPG Maker plugin list (`body::render_plugins`)
//! shows in the same tab.

use super::{GamePage, Plugins};
use crate::theme::{Type as _, tokens};
use crate::ui::common::{self, Button, Hugeicon};
use aperto_core::meta::bepinex::{self, Build, Mods, State};
use aperto_core::model::{Game, Kind, MANAGED_PLUGINS};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::{prelude::*, *};

/// The page's tabs; kept when another game is shown, which falls back to Overview without mods.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    Overview,
    Mods,
}

impl GamePage {
    /// `(on, total)` when the game has a Mods tab: RPG Maker plugins, BepInEx mods, or a Unity
    /// game that BepInEx can be added to.
    pub(super) fn mod_count(&self, game: &Game) -> Option<(usize, usize)> {
        match &self.mods {
            Some(State::Installed(mods)) => {
                // With Load mods off, none of them loads.
                let on =
                    if mods.loader == Some(false) { 0 } else { mods.mods.iter().filter(|found| found.enabled).count() };
                return Some((on, mods.mods.len()));
            }
            Some(State::Missing(_)) => return Some((0, 0)),
            None => {}
        }
        if game.kind() != Kind::Nwjs {
            return None;
        }
        match &self.plugins {
            Plugins::Absent => None,
            Plugins::Loaded(list) => {
                let plugins = list.plugins.iter().filter(|plugin| !MANAGED_PLUGINS.contains(&plugin.name.as_str()));
                let (on, total) = plugins.fold((0, 0), |(on, total), plugin| (on + plugin.enabled as usize, total + 1));
                Some((on, total))
            }
            // Not known yet: the tabs show once the list is read, so other NW.js games never get them.
            Plugins::Loading => None,
            Plugins::Failed(_) => Some((0, 0)),
        }
    }

    pub(super) fn load_mods(&mut self, game: &Game, cx: &mut Context<Self>) {
        self.mods = None;
        if game.kind() == Kind::Nwjs {
            return;
        }
        let id = game.id.clone();
        let task = self.state.update(cx, |state, cx| state.command(cx, move |core| bepinex::mods(core, &id)));
        self.follow(task, cx, |this, mods| this.mods = mods.ok().flatten());
    }

    /// Overview and Mods, underlined like the window's tabs.
    pub(super) fn render_sections(&self, count: (usize, usize), cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let tab = |section: Section, label: &'static str, note: Option<String>| {
            let current = section == self.section;
            div()
                .id(label)
                .test_support()
                .flex()
                .items_center()
                .gap_2()
                .border_b_2()
                .border_color(if current { theme.foreground } else { transparent_black() })
                .font_weight(FontWeight::MEDIUM)
                .text_color(if current { theme.foreground } else { theme.muted_foreground })
                .when(!current, |this| this.cursor_pointer().hover(|style| style.text_color(theme.foreground)))
                .child(label)
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .type_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .font_features(common::tabular())
                            .child(note),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.section = section;
                    cx.notify();
                }))
        };
        let (on, total) = count;
        div()
            .h_11()
            .px_8()
            .flex()
            .items_stretch()
            .gap_6()
            .border_b_1()
            .border_color(theme.border)
            .child(tab(Section::Overview, "Overview", None))
            .child(tab(Section::Mods, "Mods", (total > 0).then(|| format!("{on} of {total} on"))))
    }

    pub(super) fn render_bepinex(&self, game: &Game, cx: &Context<Self>) -> Option<AnyElement> {
        let mods = match self.mods.as_ref()? {
            State::Installed(mods) => mods,
            State::Missing(build) => return Some(self.render_install(game, build, cx)),
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let running = self.state.read(cx).snapshot.is_running(&game.id);
        let busy = self.busy();
        let query = self.plugin_search.read(cx).value().trim().to_lowercase();
        let shown: Vec<_> =
            mods.mods.iter().filter(|found| query.is_empty() || found.name.to_lowercase().contains(&query)).collect();
        let rows = shown.iter().enumerate().map(|(index, found)| {
            let (entry, enabled) = (found.entry.clone(), found.enabled);
            let detail = if found.folder {
                format!("Folder · {} {}", found.files, if found.files == 1 { "file" } else { "files" })
            } else {
                found.entry.clone()
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .when(index > 0, |row| row.border_t_1().border_color(theme.border))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().type_base().font_weight(FontWeight::MEDIUM).child(found.name.clone()))
                        .child(div().truncate().type_xs().text_color(muted).child(detail)),
                )
                .child(
                    common::switch(
                        ("bepinex-mod", index),
                        enabled,
                        busy || running,
                        theme.background,
                        cx.listener(move |this, on: &bool, window, cx| {
                            let Some(id) = this.game_id.clone() else { return };
                            let (entry, on) = (entry.clone(), *on);
                            this.run(
                                window,
                                cx,
                                move |core| bepinex::set_mod(core, &id, &entry, on),
                                |this, mods: Mods, _, _| this.mods = Some(State::Installed(mods)),
                            );
                        }),
                        cx,
                    )
                    .accessibility_label(format!("Enable {}", found.name)),
                )
        });
        let on = mods.mods.iter().filter(|found| found.enabled).count();
        let plugins = mods.plugins.clone();
        let typed = self.plugin_search.read(cx).value().trim().to_string();
        let loader = mods.loader.map(|on| {
            let switch = common::switch(
                "bepinex-loader",
                on,
                busy || running,
                tokens::card(),
                cx.listener(|this, on: &bool, window, cx| {
                    let Some(id) = this.game_id.clone() else { return };
                    let on = *on;
                    this.run(
                        window,
                        cx,
                        move |core| bepinex::set_loader(core, &id, on),
                        |this, mods: Mods, _, _| this.mods = Some(State::Installed(mods)),
                    );
                }),
                cx,
            );
            let hint = "Off starts the game without BepInEx, so no mod loads. Your mods stay as they are.";
            common::card(vec![common::field("Load mods", common::switch_row(switch), Some(hint.into()), cx)], cx)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(loader)
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_2()
                        .child(div().flex_1().type_base().font_weight(FontWeight::MEDIUM).child("BepInEx mods"))
                        .when(!mods.mods.is_empty() && mods.loader != Some(false), |this| {
                            this.child(
                                div()
                                    .pb(px(3.))
                                    .type_xs()
                                    .text_color(muted)
                                    .child(format!("{on} of {} on", mods.mods.len())),
                            )
                        }),
                )
                .child(div().type_xs().text_color(muted).child(
                    "Each folder or .dll in BepInEx/plugins. Turning one off renames its files to .dll.disabled, \
                     so BepInEx skips it from the next launch.",
                ))
                .when(running, |this| {
                    this.child(div().type_xs().text_color(muted).child("Close the game to change mods."))
                })
                .when(mods.mods.is_empty(), |this| {
                    this.child(div().type_base().text_color(muted).child("BepInEx is installed, but no mods are."))
                })
                .when(mods.mods.len() > 8, |this| {
                    this.child(
                        Input::new(&self.plugin_search)
                            .id("mod-search")
                            .prefix(common::icon(Hugeicon::Search01, 16.).text_color(muted)),
                    )
                })
                .when(!mods.mods.is_empty() && shown.is_empty(), |this| {
                    this.child(div().type_base().text_color(muted).child(format!("No mods match “{typed}”.")))
                })
                .when(!shown.is_empty(), |this| {
                    this.child(div().rounded(px(10.)).border_1().border_color(theme.border).children(rows))
                })
                .child(
                    div().flex().child(
                        Button::new("show-mods")
                            .outline()
                            .icon(Hugeicon::FolderOpen)
                            .label("Show in Finder")
                            .on_click(move |_, _, cx| cx.reveal_path(&plugins)),
                    ),
                )
                .into_any_element(),
        )
    }
}

impl GamePage {
    /// A Unity game without BepInEx: what Install adds, or why Aperto cannot add it.
    fn render_install(&self, game: &Game, build: &Result<Build, String>, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let running = self.state.read(cx).snapshot.is_running(&game.id);
        let busy = self.busy();
        let text = |text: String| div().type_xs().text_color(muted).child(text);
        let intro = "BepInEx loads mods into Unity games.";
        let about = match build {
            Ok(build) => format!(
                "{intro} Aperto adds the {} {} to the game folder.",
                if build.x64 { "64-bit" } else { "32-bit" },
                build.name
            ),
            Err(reason) => format!("{intro} {reason}"),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().type_base().font_weight(FontWeight::MEDIUM).child("BepInEx"))
            .child(text(about))
            .when(build.as_ref().is_ok_and(|build| build.il2cpp), |this| {
                this.child(text(
                    "The first launch after that takes longer and needs an internet connection while BepInEx \
                     prepares the game."
                        .into(),
                ))
            })
            .when(build.is_ok() && running, |this| this.child(text("Close the game to install BepInEx.".into())))
            .when(build.is_ok(), |this| {
                this.child(
                    div().flex().child(
                        Button::new("install-bepinex")
                            .primary()
                            .label("Install BepInEx")
                            .loading(busy)
                            .disabled(busy || running)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let Some(id) = this.game_id.clone() else { return };
                                this.run(
                                    window,
                                    cx,
                                    move |core| bepinex::install(core, &id),
                                    |this, mods: Mods, _, _| this.mods = Some(State::Installed(mods)),
                                );
                            })),
                    ),
                )
            })
            .into_any_element()
    }
}
