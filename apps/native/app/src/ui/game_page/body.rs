//! The page body: alerts, Settings, Plugins, Links and Activity (spec: ui-main.md §4.4).

use super::{GamePage, Plugins, Toggle, playable};
use crate::state::AppState;
use crate::theme::{Type as _, tokens};
use crate::ui::common::{self, Button, Hugeicon, Side};
use aperto_core::model::{self, Game, Kind, Launch, Outcome, Site};
use aperto_core::stores::downloads::Updated;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Escape, Input, Textarea};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::select::Select;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::{prelude::*, *};
use std::rc::Rc;
use std::time::Duration;

/// Electron's `WindowsHelp`, with the brew command in `<code>`.
fn windows_help() -> Vec<Part> {
    vec![
        Part::Text("Windows games run through CrossOver in /Applications or a Sikarugir wrapper in ~/Applications/Sikarugir. Install Sikarugir Creator with ".into()),
        Part::Code("brew install --cask Sikarugir-App/sikarugir/sikarugir"),
        Part::Text(" and make a wrapper with it; sikarugir.com is not the project’s site.".into()),
    ]
}

/// A piece of a [`paragraph`].
enum Part {
    Text(String),
    /// `<code>`: the mono font at the paragraph's size.
    Code(&'static str),
    /// An underlined inline button.
    Link(String, Action),
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// A paragraph whose links and code sit inside the sentence and wrap with it, as Electron's
/// inline `<button>` and `<code>` do.
fn paragraph(id: impl Into<ElementId>, parts: Vec<Part>) -> InteractiveText {
    let (mut text, mut underlined, mut mono, mut links, mut actions) =
        (String::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for part in parts {
        let start = text.len();
        match part {
            Part::Text(part) => text.push_str(&part),
            Part::Code(code) => {
                text.push_str(code);
                mono.push((start..text.len(), SharedString::from(crate::theme::MONO)));
            }
            Part::Link(label, action) => {
                text.push_str(&label);
                let underline = UnderlineStyle { thickness: px(1.), ..Default::default() };
                underlined
                    .push((start..text.len(), HighlightStyle { underline: Some(underline), ..Default::default() }));
                links.push(start..text.len());
                actions.push(action);
            }
        }
    }
    let styled = StyledText::new(text).with_highlights(underlined).with_font_family_overrides(mono);
    InteractiveText::new(id, styled).on_click(links, move |index, window, cx| actions[index](window, cx))
}

/// "Updated <game> to <version>. The old version is still in <folder>." with Show in Finder and
/// "Move the old version to the Trash", until dismissed.
fn updated_toast(updated: Updated, window: &mut Window, cx: &mut App) {
    let folder = updated.old_folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let message = format!("Updated {} to {}. The old version is still in {folder}.", updated.name, updated.version);
    let old = updated.old_folder;
    let note = Notification::new().message(message).autohide(false).content(move |_, _, cx| {
        let reveal = old.clone();
        let trash = old.clone();
        div()
            .mt_2()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("updated-show")
                    .outline()
                    .small()
                    .label("Show in Finder")
                    .on_click(move |_, _, cx| cx.reveal_path(&reveal)),
            )
            .child(Button::new("updated-trash").outline().small().label("Move the old version to the Trash").on_click(
                cx.listener(move |note: &mut Notification, _, window, cx| {
                    note.dismiss(window, cx);
                    let folder = trash.clone();
                    let job = AppState::global(cx).update(cx, |state, cx| {
                        state.command(cx, move |core| aperto_core::library::trash_old_copy(core, &folder))
                    });
                    let handle = window.window_handle();
                    cx.spawn(async move |_, cx| {
                        if let Err(error) = job.await {
                            handle.update(cx, |_, window, cx| window.push_notification(error.to_string(), cx)).ok();
                        }
                    })
                    .detach();
                }),
            ))
            .into_any_element()
    });
    window.push_notification(note, cx);
}

/// A section title (`h2 font-medium`, 16/24) with an optional muted `text-xs` note at the right,
/// on the title's baseline.
fn heading(title: &'static str, aside: Option<String>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().flex().items_end().justify_between().type_base().font_weight(FontWeight::MEDIUM).child(title).when_some(
        aside,
        |this, aside| {
            // `items-baseline`: GPUI has no text baselines, so the note sits on the bottom, raised
            // by the difference between the two lines' descents.
            this.child(div().pb(px(3.)).type_xs().font_weight(FontWeight::NORMAL).text_color(muted).child(aside))
        },
    )
}

/// What the flags field's grip drags.
struct FlagsGrip;

/// A `<textarea>`'s resize grip (two diagonal strokes in the bottom-right corner); dragging it
/// makes the field taller, as in Electron.
fn resize_grip(color: Hsla) -> impl IntoElement {
    let grip = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
            let mut path = PathBuilder::stroke(px(1.));
            path.move_to(at(8., 2.));
            path.line_to(at(2., 8.));
            path.move_to(at(8., 6.));
            path.line_to(at(6., 8.));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full();
    div()
        .id("game-flags-grip")
        .absolute()
        .right(px(1.))
        .bottom(px(1.))
        .size(px(10.))
        .cursor(CursorStyle::ResizeUpDown)
        .on_drag(FlagsGrip, |_, _, _, cx| cx.new(|_| EmptyView))
        .child(grip)
}

impl GamePage {
    pub(super) fn render_body(&self, game: &Game, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let count = self.mod_count(game);
        let tabs = count.map(|count| self.render_sections(count, cx));
        if count.is_some() && self.section == super::mods::Section::Mods {
            let plugins = self.render_plugins(game, cx);
            let bepinex = self.render_bepinex(game, cx);
            // Mod changes report here; the Overview's alerts are not shown on this tab.
            let error = self
                .error
                .as_ref()
                .map(|error| common::alert(true, None, None, Some(div().child(error.clone()).into_any_element()), cx));
            let mods =
                div().px_8().py_6().flex().flex_col().gap_8().children(error).children(plugins).children(bepinex);
            return div().children(tabs).child(mods).into_any_element();
        }
        let wide = window.viewport_size().width >= px(1024.);
        let alerts = self.render_alerts(game, cx);
        let settings = self.render_settings(game, cx);
        let aside = self.render_aside(game, cx);
        let overview = div()
            .px_8()
            .py_6()
            .flex()
            .gap_8()
            .when(!wide, |this| this.flex_col())
            .child(div().flex_1().min_w_0().flex().flex_col().gap_8().children(alerts).child(settings))
            .child(div().when(wide, |this| this.w(px(288.)).flex_shrink_0()).child(aside));
        div().children(tabs).child(overview).into_any_element()
    }

    /// An inline link that runs `action` on the page.
    fn link(
        &self,
        label: impl Into<String>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Part {
        let page = cx.entity().downgrade();
        Part::Link(
            label.into(),
            Rc::new(move |window, cx| {
                page.update(cx, |this, cx| action(this, window, cx)).ok();
            }),
        )
    }

    fn render_alerts(&self, game: &Game, cx: &Context<Self>) -> Option<Div> {
        let state = self.state.read(cx);
        let snapshot = &state.snapshot;
        let running = snapshot.is_running(&game.id);
        let missing = snapshot.is_missing(&game.id);
        let nwjs = game.kind() == Kind::Nwjs;
        let agents = model::shown_agents(&snapshot.agents, &snapshot.library);
        let launch = snapshot.library.launches.iter().find(|launch| launch.game_id == game.id);
        let runtimes = |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| GamePage::open_runtimes(cx);
        let mut alerts: Vec<AnyElement> = Vec::new();
        let mut alert = |id: &'static str, title: Option<&'static str>, icon, parts: Vec<Part>, destructive| {
            let text = (!parts.is_empty()).then(|| paragraph(id, parts).into_any_element());
            alerts.push(common::alert(destructive, icon, title, text, cx).into_any_element());
        };
        if let Some(error) = &self.error {
            alert("page-error", None, None, vec![Part::Text(error.clone())], true);
        }
        if missing {
            let locate = self.link("Locate it", |this, window, cx| this.relink(window, cx), cx);
            alert("missing", Some("The game folder is missing"), None, vec![locate], true);
        }
        if nwjs && game.runtime.is_none() {
            let install = self.link("Install one in Settings", runtimes, cx);
            alert("no-runtime", Some("No NW.js runtime installed"), None, vec![install], false);
        }
        if game.kind() == Kind::Windows && !playable(game, snapshot) && !missing {
            let place = model::runs_in(Some(game), &snapshot.library);
            let nothing = snapshot.bottles.is_none() && snapshot.wrappers.is_empty();
            let title = if place.is_some() {
                "CrossOver is not installed"
            } else if nothing {
                "Install CrossOver or Sikarugir"
            } else {
                "Choose where Windows games run"
            };
            let parts = if place.is_some() || nothing {
                windows_help()
            } else {
                vec![self.link("Pick a bottle or wrapper in Settings", runtimes, cx)]
            };
            alert("windows", Some(title), None, parts, false);
        }
        if let Some(update) = game.update.as_ref().filter(|_| model::update_available(game)) {
            let installed = update.installed.clone().unwrap_or_default();
            if update.site() == Site::Itch {
                let text = format!("{} is out on itch.io; this copy is {installed}.", update.latest);
                let button = Button::new("update-from-itch")
                    .primary()
                    .small()
                    .label("Update")
                    .disabled(self.updating.contains(&game.id))
                    .on_click(cx.listener(|this, _, window, cx| this.update_from_itch(window, cx)));
                let description = div().child(text).child(div().mt_2().flex().child(button));
                alerts.push(
                    common::alert(
                        false,
                        Some(Hugeicon::CircleArrowUp01),
                        Some("Update available"),
                        Some(description.into_any_element()),
                        cx,
                    )
                    .into_any_element(),
                );
            } else {
                let text = format!("{} is out on F95zone; this copy is {installed}. ", update.latest);
                let open = self.link("Open the thread", |this, window, cx| this.open_source(Site::F95, window, cx), cx);
                alert(
                    "update",
                    Some("Update available"),
                    Some(Hugeicon::CircleArrowUp01),
                    vec![Part::Text(text), open],
                    false,
                );
            }
        }
        if let Some(launch) = launch.filter(|launch| launch.outcome == Outcome::Failed && !running) {
            let mut text = format!("{} Check Activity for the log.", launch.detail);
            if launch.sandboxed == Some(true) {
                text.push_str(" If the game needs internet or saves outside its folder, turn off Protection.");
            }
            // A space before the link, which Electron's markup left out.
            text.push(' ');
            let fallback = game.runtime.as_ref().and_then(|current| {
                let mut older: Vec<&str> = snapshot
                    .library
                    .runtimes
                    .iter()
                    .map(|runtime| runtime.version.as_str())
                    .filter(|version| model::compare_versions(version, current).is_lt())
                    .collect();
                older.sort_by(|a, b| model::compare_versions(b, a));
                older.first().map(|version| version.to_string())
            });
            let mut parts = vec![Part::Text(text)];
            if nwjs {
                parts.push(match fallback {
                    Some(version) => self.link(
                        format!("Try NW.js {version}"),
                        move |this, window, cx| this.change_runtime(version.clone(), window, cx),
                        cx,
                    ),
                    None => self.link("Install an older runtime", runtimes, cx),
                });
            }
            let ask = (!agents.is_empty()).then(|| self.ask_agent(&agents, launch.id.clone(), "alert", cx));
            let description =
                div().child(paragraph("failed", parts)).when_some(ask, |this, ask| this.child(div().mt_2().child(ask)));
            alerts.push(
                common::alert(false, None, Some("The last launch failed"), Some(description.into_any_element()), cx)
                    .into_any_element(),
            );
        }
        (!alerts.is_empty()).then(|| div().flex().flex_col().gap_2().children(alerts))
    }

    /// "Ask <agent> to fix" with the other agents behind a chevron (failed launches).
    fn ask_agent(
        &self,
        agents: &[model::Agent],
        launch_id: String,
        key: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let first = agents[0].clone();
        let others: Vec<model::Agent> = agents[1..].to_vec();
        let weak = cx.entity().downgrade();
        let ask = {
            let (launch_id, agent) = (launch_id.clone(), first.id.clone());
            cx.listener(move |this, _, window, cx| this.open_agent(agent.clone(), Some(launch_id.clone()), window, cx))
        };
        div()
            .flex()
            .self_start()
            .child(
                Button::new(SharedString::from(format!("ask-{key}-{launch_id}")))
                    .outline()
                    .small()
                    .child(common::agent_logo(&first.id, 14.))
                    .label(format!("Ask {} to fix", first.name))
                    .when(!others.is_empty(), |button| button.joined(Side::Left))
                    .on_click(ask),
            )
            .when(!others.is_empty(), |this| {
                this.child(
                    Popover::new(SharedString::from(format!("ask-more-{key}-{launch_id}")))
                        .anchor(Anchor::TopLeft)
                        .p_1()
                        .trigger(
                            Button::new(SharedString::from(format!("ask-more-trigger-{key}-{launch_id}")))
                                .outline()
                                .small()
                                .joined(Side::Right)
                                .w_6()
                                .icon(Hugeicon::ArrowDown01)
                                .accessibility_label("Ask another coding agent")
                                .tooltip("Ask another coding agent"),
                        )
                        .content(move |_, _, cx| {
                            let popover = cx.entity().downgrade();
                            div()
                                .w(px(200.))
                                .flex()
                                .flex_col()
                                .children(others.iter().enumerate().map(|(index, agent)| {
                                    let (weak, popover, agent_id, launch_id) =
                                        (weak.clone(), popover.clone(), agent.id.clone(), launch_id.clone());
                                    common::menu_row(("ask-agent", index), cx)
                                        .child(common::agent_logo(&agent.id, 16.))
                                        .child(format!("Ask {}", agent.name))
                                        .on_click(move |_, window, cx| {
                                            popover.update(cx, |popover, cx| popover.dismiss(window, cx)).ok();
                                            weak.update(cx, |this, cx| {
                                                this.open_agent(agent_id.clone(), Some(launch_id.clone()), window, cx)
                                            })
                                            .ok();
                                        })
                                }))
                                .into_any_element()
                        }),
                )
            })
            .into_any_element()
    }

    fn open_agent(&mut self, agent: String, launch_id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        self.act(window, cx, move |core| {
            aperto_core::launch::agents::open_agent(core, &id, &agent, launch_id.as_deref())
        });
    }

    /// "Update": downloads the itch.io build (progress shows in the status bar), then says
    /// where the old copy is, with Show in Finder and Move to the Trash.
    fn update_from_itch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        if !self.updating.insert(id.clone()) {
            return;
        }
        let task = self.state.update(cx, |state, cx| {
            let id = id.clone();
            state.command(cx, move |core| aperto_core::stores::downloads::update_from_itch(core, &id))
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.updating.remove(&id);
                match result {
                    Ok(updated) => updated_toast(updated, window, cx),
                    Err(error) if !aperto_core::error::is_cancelled(&error) => {
                        window.push_notification(error.to_string(), cx)
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_source(&mut self, site: Site, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        self.run(
            window,
            cx,
            move |core| aperto_core::meta::linking::open_source(core, &id, site),
            |_, url, _, cx| cx.open_url(&url),
        );
    }

    /// "Locate it": pick the moved folder.
    fn relink(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id.clone() else { return };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| {
                this.act(window, cx, move |core| aperto_core::library::relink(core, &id, &folder))
            })
            .ok();
        })
        .detach();
    }

    fn render_settings(&self, game: &Game, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let snapshot = &state.snapshot;
        let running = snapshot.is_running(&game.id);
        let busy = self.busy();
        let kind = game.kind();
        let nwjs = kind == Kind::Nwjs;
        let mut rows: Vec<AnyElement> = Vec::new();
        // The surface under the switches, which fade over it when disabled.
        let card = tokens::card();

        let renamed = self.name.read(cx).value().trim() != game.name;
        rows.push(common::field(
            "Name",
            div()
                .flex()
                .gap_2()
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    this.revert_name(window, cx);
                    cx.stop_propagation();
                }))
                .child(div().flex_1().min_w_0().child(Input::new(&self.name).id("game-name")))
                .when(renamed, |this| {
                    this.child(
                        Button::new("save-name")
                            .primary()
                            .label("Save")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save_name(window, cx))),
                    )
                }),
            None,
            cx,
        ));
        rows.push(common::field("Tags", self.tags.clone(), Some("Saved as you edit them.".into()), cx));

        let place = self.pending.place.clone().unwrap_or_else(|| model::runs_in(Some(game), &snapshot.library));
        match kind {
            Kind::Windows => {
                if let Some(steam) = &game.steam {
                    rows.push(common::note(
                        "Runs through",
                        format!("Steam in the “{}” CrossOver bottle, which keeps the game’s updates and DRM working. Play via Aperto runs it in the bottle directly instead.", steam.bottle),
                        cx,
                    ));
                } else {
                    rows.push(common::field(
                        "Runs in",
                        Select::new(&self.place.select).id("game-place").pr_2().placeholder(super::default_place(snapshot)).disabled(running),
                        Some("Aperto runs the game's .exe directly, without installing anything in the bottle or wrapper.".into()),
                        cx,
                    ));
                }
                if place.as_ref().is_none_or(|place| place.app != model::PlaceApp::Sikarugir) {
                    let on = self.pending.high_resolution.unwrap_or(game.high_resolution == Some(true));
                    rows.push(common::field(
                        "High resolution",
                        common::switch_row(common::switch(
                            "game-high-resolution",
                            on,
                            running,
                            card,
                            cx.listener(|this, on: &bool, window, cx| this.change_switch(Toggle::HighResolution, *on, window, cx)),
                            cx,
                        )),
                        Some("Sharp on Retina displays, but slower in demanding games. CrossOver applies it to the whole bottle, so Aperto switches the bottle when this game starts.".into()),
                        cx,
                    ));
                }
            }
            Kind::Nwjs => {
                let hint = self.downgraded.then(|| "Aperto backed up this game's browser data first. Saves may not load in an older runtime.".into());
                rows.push(common::field("NW.js runtime", Select::new(&self.runtime.select).id("game-runtime").pr_2().placeholder("None").disabled(running), hint, cx));
            }
            Kind::Rgss => rows.push(common::note(
                "Runs with",
                "mkxp-z, natively on this Mac, with the RPG Maker RTP when the game needs it. Both are downloaded the first time.",
                cx,
            )),
            Kind::Renpy => rows.push(common::note(
                "Runs with",
                "The game's own Mac build if it has one, otherwise the Ren'Py release it was made with, downloaded from renpy.org the first time.",
                cx,
            )),
            Kind::Mac => rows.push(common::note("Opens with", "macOS, like double-clicking the app in Finder.", cx)),
        }
        if kind.sandboxable() {
            let on = self.pending.sandbox.unwrap_or(game.sandbox_on());
            rows.push(common::field(
                "Protection",
                common::switch_row(common::switch(
                    "game-sandbox",
                    on,
                    running,
                    card,
                    cx.listener(|this, on: &bool, window, cx| this.change_switch(Toggle::Sandbox, *on, window, cx)),
                    cx,
                )),
                Some("Runs the game in a macOS sandbox: no internet, no other programs, and no access to your personal files. It can only save inside its own folder. Turn this off if the game needs to go online or save elsewhere.".into()),
                cx,
            ));
        }
        let text = self.flags.read(cx).value().to_string();
        let custom = format!("Set to a custom value in the {} below.", if nwjs { "flags" } else { "arguments" });
        for option in model::launch_options(kind, self.engine) {
            let choice = model::chosen_option(option, &text);
            let hint: SharedString = if choice.is_none() { custom.clone().into() } else { option.hint.into() };
            let control = if option.id == model::NWJS_SOFTWARE.id {
                common::switch_row(common::switch(
                    "game-option-nwjs-software",
                    choice != Some(0),
                    running,
                    card,
                    cx.listener(|this, on: &bool, window, cx| this.set_software_rendering(*on, window, cx)),
                    cx,
                ))
                .into_any_element()
            } else {
                let index = usize::from(option.id == model::UNITY_GRAPHICS.id);
                Select::new(&self.options[index].select)
                    .id(SharedString::from(format!("game-option-{}", option.id)))
                    .pr_2()
                    .disabled(running)
                    .into_any_element()
            };
            rows.push(common::field(option.label, control, Some(hint), cx));
        }
        rows.push(common::field(
            if nwjs { "Launch flags" } else { "Launch arguments" },
            div()
                .id("game-flags-field")
                .test_support()
                .relative()
                .font_family(crate::theme::MONO)
                .type_xs()
                .on_drag_move(cx.listener(|this, event: &DragMoveEvent<FlagsGrip>, _, cx| {
                    this.flags_height = Some((event.event.position.y - event.bounds.top()).max(px(80.)));
                    cx.notify();
                }))
                .child(
                    Textarea::new(&self.flags)
                        .accessibility_id("game-flags")
                        .min_h(self.flags_height.unwrap_or(px(80.)))
                        .disabled(running),
                )
                .child(resize_grip(cx.theme().muted_foreground)),
            Some(
                if nwjs {
                    "Optional. One per line."
                } else {
                    "Optional. One per line; a value goes on the line after its switch."
                }
                .into(),
            ),
            cx,
        ));

        let aside = running.then(|| "Close the game to change how it launches.".to_string());
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(heading("Settings", aside, cx))
            .child(common::card(rows, cx))
            .into_any_element()
    }

    fn render_plugins(&self, game: &Game, cx: &Context<Self>) -> Option<AnyElement> {
        if game.kind() != Kind::Nwjs || matches!(self.plugins, Plugins::Absent) {
            return None;
        }
        let theme = cx.theme();
        let running = self.state.read(cx).snapshot.is_running(&game.id);
        let busy = self.busy();
        let list = match &self.plugins {
            Plugins::Loaded(list) => Some(list),
            _ => None,
        };
        let game_plugins: Vec<(usize, &aperto_core::meta::plugins::Plugin)> = list
            .map(|list| {
                list.plugins
                    .iter()
                    .enumerate()
                    .filter(|(_, plugin)| !model::MANAGED_PLUGINS.contains(&plugin.name.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let query = self.plugin_search.read(cx).value().trim().to_lowercase();
        let shown: Vec<&(usize, &aperto_core::meta::plugins::Plugin)> = game_plugins
            .iter()
            .filter(|(_, plugin)| {
                query.is_empty()
                    || plugin.name.to_lowercase().contains(&query)
                    || plugin.description.to_lowercase().contains(&query)
            })
            .collect();
        let on = game_plugins.iter().filter(|(_, plugin)| plugin.enabled).count();
        let conflict = list.is_some_and(|list| list.conflict);
        let muted = theme.muted_foreground;
        let pixel_fix = self.pending.pixel_fix.unwrap_or(game.pixel_fix_on());
        let card = tokens::card();
        let card = list.map(|list| {
            let hash = list.hash.clone();
            common::card(
                vec![
                    common::field(
                        "Cheat menu",
                        common::switch_row(common::switch("game-cheat-menu", list.cheat_menu, busy || running || conflict, card, cx.listener(
                            move |this, on: &bool, window, cx| {
                                let Some(id) = this.game_id.clone() else { return };
                                let (hash, on) = (hash.clone(), *on);
                                this.plugin_change(window, cx, move |core| aperto_core::meta::cheat_menu::set_cheat_menu(core, &id, &hash, on).map(Some));
                            },
                        ), cx)),
                        Some("Press 1 in the game to open it. Aperto downloads emerladCoder's RPG Maker Cheat Menu the first time.".into()),
                        cx,
                    ),
                    common::field(
                        "getPixel fix",
                        common::switch_row(common::switch("game-pixel-fix", pixel_fix, running || conflict, card, cx.listener(
                            |this, on: &bool, window, cx| {
                                let Some(id) = this.game_id.clone() else { return };
                                let on = *on;
                                this.pending.pixel_fix = Some(on);
                                this.plugin_change(window, cx, move |core| aperto_core::meta::plugins::set_pixel_fix(core, &id, on));
                            },
                        ), cx)),
                        Some("Prevents a crash in some games that read a pixel at an invalid position in newer NW.js. Added when the game launches.".into()),
                        cx,
                    ),
                ],
                cx,
            )
        });
        let rows: Vec<AnyElement> = shown
            .iter()
            .map(|(index, plugin)| {
                let (index, enabled) = (*index, plugin.enabled);
                let hash = list.map(|list| list.hash.clone()).unwrap_or_default();
                let name = if plugin.name.is_empty() { "Unnamed entry".to_string() } else { plugin.name.clone() };
                let label = if plugin.name.is_empty() {
                    "Enable unnamed plugin".to_string()
                } else {
                    format!("Enable {}", plugin.name)
                };
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().type_base().font_weight(FontWeight::MEDIUM).child(name))
                            .child(div().truncate().type_xs().text_color(muted).child(if plugin.missing {
                                "Plugin file is missing".to_string()
                            } else {
                                plugin.description.clone()
                            })),
                    )
                    .child(
                        common::switch(
                            ("plugin", index),
                            enabled,
                            busy || running || conflict || plugin.name.is_empty() || (plugin.missing && !enabled),
                            theme.background,
                            cx.listener(move |this, on: &bool, window, cx| {
                                let Some(id) = this.game_id.clone() else { return };
                                let (hash, on) = (hash.clone(), *on);
                                this.run(
                                    window,
                                    cx,
                                    move |core| aperto_core::meta::plugins::toggle_plugin(core, &id, &hash, index, on),
                                    |this, list, _, _| this.plugins = Plugins::Loaded(list),
                                );
                            }),
                            cx,
                        )
                        .accessibility_label(label),
                    )
                    .into_any_element()
            })
            .collect();
        let can_restore = list.is_some_and(|list| list.can_restore);
        let none = list.is_some() && game_plugins.is_empty();
        let no_match = !game_plugins.is_empty() && shown.is_empty();
        let typed = self.plugin_search.read(cx).value().trim().to_string();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(heading("Plugins", (!game_plugins.is_empty()).then(|| format!("{on} of {} on", game_plugins.len())), cx))
                .child(div().type_xs().text_color(muted).child("Changes edit the game's own plugin list and apply on the next launch, also outside Aperto."))
                .when(running, |this| this.child(div().type_xs().text_color(muted).child("Close the game to edit plugins.")))
                .when(conflict, |this| {
                    this.child(common::alert(
                        true,
                        None,
                        None,
                        Some(div().child("The plugin list was changed outside Aperto. Editing is paused so those changes are not overwritten.").into_any_element()),
                        cx,
                    ))
                })
                .map(|this| match &self.plugins {
                    Plugins::Failed(error) => this.child(div().type_base().text_color(muted).child(error.clone())),
                    Plugins::Loading => this.child(div().type_base().text_color(muted).child("Reading plugins…")),
                    _ => this,
                })
                .children(card)
                .when(none, |this| this.child(div().type_base().text_color(muted).child("This game has no plugins.")))
                .when(!game_plugins.is_empty(), |this| {
                    this.child(Input::new(&self.plugin_search).id("plugin-search").prefix(common::icon(Hugeicon::Search01, 16.).text_color(muted)))
                })
                .when(no_match, |this| this.child(div().type_base().text_color(muted).child(format!("No plugins match “{typed}”."))))
                .when(!rows.is_empty(), |this| {
                    this.child(
                        div().rounded(px(10.)).border_1().border_color(theme.border).children(
                            rows.into_iter().enumerate().map(|(index, row)| div().when(index > 0, |row| row.border_t_1().border_color(theme.border)).child(row)),
                        ),
                    )
                })
                .when(can_restore, |this| {
                    this.child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("restore-plugins")
                                    .outline()
                                    .icon(Hugeicon::Undo02)
                                    .label("Restore original")
                                    .disabled(busy || running)
                                    .on_click(cx.listener(|this, _, window, cx| this.open_restore_plugins(window, cx))),
                            )
                            .child(Button::new("show-backup").ghost().label("Show backup").on_click(cx.listener(|this, _, window, cx| {
                                let Some(id) = this.game_id.clone() else { return };
                                this.run(window, cx, move |core| aperto_core::meta::plugins::backup_file(core, &id), |_, file, _, cx| cx.reveal_path(&file));
                            }))),
                    )
                })
                .into_any_element(),
        )
    }

    /// A plugin change runs after the page's other saves and shows the list it returns.
    fn plugin_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(
            &std::sync::Arc<aperto_core::Aperto>,
        ) -> aperto_core::Result<Option<aperto_core::meta::plugins::PluginList>>
        + Send
        + 'static,
    ) {
        let page = cx.entity().downgrade();
        let id = self.game_id.clone();
        let (tx, rx) = futures::channel::oneshot::channel();
        self.save(window, cx, move |core| {
            let list = work(core)?;
            let _ = tx.send(list);
            Ok(())
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Some(list)) = rx.await {
                page.update(cx, |this, cx| {
                    if this.game_id == id {
                        this.plugins = Plugins::Loaded(list);
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn render_aside(&self, game: &Game, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let snapshot = &state.snapshot;
        let library = &snapshot.library;
        let (linked, unlinked): (Vec<Site>, Vec<Site>) =
            model::shown_sites(library).into_iter().partition(|site| game.link(*site).is_some());
        let launches: Vec<&Launch> = library.launches.iter().filter(|launch| launch.game_id == game.id).collect();
        let agents = model::shown_agents(&snapshot.agents, library);
        let mut links: Vec<AnyElement> = linked.iter().map(|site| self.link_chip(game, *site, cx)).collect();
        if !unlinked.is_empty() {
            links.push(link_menu(game.id.clone(), unlinked));
        }
        let traces: Vec<AnyElement> =
            launches.iter().take(10).map(|launch| self.trace(game, launch, &agents, cx).into_any_element()).collect();
        let has_links = !links.is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(has_links, |this| {
                this.child(heading("Links", None, cx))
                    .child(div().flex().flex_wrap().items_center().gap(px(6.)).children(links))
            })
            .child(
                heading("Activity", (launches.len() > 10).then(|| "Latest 10".to_string()), cx)
                    .when(has_links, |this| this.mt_3()),
            )
            .when(launches.is_empty(), |this| {
                this.child(div().type_base().text_color(theme.muted_foreground).child("Not launched yet."))
            })
            .child(div().flex().flex_col().gap_2().children(traces))
            .into_any_element()
    }

    /// A linked site: its chip opens Open, Change and Unlink.
    fn link_chip(&self, game: &Game, site: Site, cx: &Context<Self>) -> AnyElement {
        let label = site.label();
        let link = game.link(site).cloned().expect("a linked site");
        let weak = cx.entity().downgrade();
        let id = game.id.clone();
        let update = game.update.clone().filter(|update| update.site() == site);
        Popover::new(SharedString::from(format!("link-{}", site.as_str())))
            .anchor(Anchor::TopRight)
            .p(px(10.))
            .trigger(
                Button::new(SharedString::from(format!("linked-{}", site.as_str())))
                    .outline()
                    .xsmall()
                    .font_weight(FontWeight::NORMAL)
                    .child(common::site_logo(site.as_str(), true))
                    .child(label),
            )
            .content(move |_, _, cx| {
                let muted = cx.theme().muted_foreground;
                let popover = cx.entity().downgrade();
                let action = |work: fn(&mut GamePage, String, Site, &mut Window, &mut Context<GamePage>)| {
                    let (weak, popover, id) = (weak.clone(), popover.clone(), id.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx)).ok();
                        weak.update(cx, |this, cx| work(this, id.clone(), site, window, cx)).ok();
                    }
                };
                div()
                    .w(px(268.))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().type_xs().text_color(muted).child(format!("Linked on {label}")))
                            .child(div().font_weight(FontWeight::MEDIUM).child(if link.title.is_empty() {
                                format!("Thread {}", link.id)
                            } else {
                                link.title.clone()
                            }))
                            .when_some(update.clone(), |this, update| {
                                let installed = update
                                    .installed
                                    .map(|installed| format!("; this copy is {installed}"))
                                    .unwrap_or_default();
                                this.child(
                                    div()
                                        .type_xs()
                                        .text_color(muted)
                                        .child(format!("Latest version {}{installed}.", update.latest)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                Button::new("link-open")
                                    .outline()
                                    .small()
                                    .flex_1()
                                    .icon(Hugeicon::LinkSquare02)
                                    .label("Open")
                                    .on_click(action(|this, _, site, window, cx| this.open_source(site, window, cx))),
                            )
                            .child(Button::new("link-change").outline().small().flex_1().label("Change").on_click(
                                action(|_, id, site, window, cx| {
                                    crate::ui::metadata_dialog::open(id, site, window, cx)
                                }),
                            ))
                            .child(
                                Button::new("link-unlink")
                                    .ghost()
                                    .small()
                                    .flex_1()
                                    .text_color(tokens::destructive())
                                    .label("Unlink")
                                    .on_click(action(|this, id, site, window, cx| {
                                        this.act(window, cx, move |core| {
                                            aperto_core::meta::linking::unlink(core, &id, site)
                                        })
                                    })),
                            ),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    /// One launch: a line that opens its log.
    fn trace(&self, game: &Game, launch: &Launch, agents: &[model::Agent], cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let open = self.expanded.contains(&launch.id);
        let failed = launch.outcome == Outcome::Failed;
        let icon = match launch.outcome {
            Outcome::Running | Outcome::Ended => Hugeicon::Play,
            Outcome::Stopped => Hugeicon::Stop,
            Outcome::Interrupted => Hugeicon::AlertCircle,
            Outcome::Failed => Hugeicon::CancelCircle,
        };
        let color = if failed { tokens::destructive() } else { theme.muted_foreground };
        let hover = if failed { tokens::destructive() } else { theme.foreground };
        let started = chrono::DateTime::parse_from_rfc3339(&launch.started_at)
            .map(|time| time.with_timezone(&chrono::Local).format("%b %-d, %-I:%M %p").to_string())
            .unwrap_or_default();
        let id = launch.id.clone();
        // A running launch's title shimmers in Electron (a light band sweeping the muted text);
        // GPUI cannot fill text with a gradient, so it breathes instead.
        let title = div().min_w_0().truncate().child(launch_title(launch));
        let title = if launch.outcome == Outcome::Running {
            title
                .with_animation(
                    SharedString::from(format!("trace-title-{}", launch.id)),
                    Animation::new(Duration::from_secs(2)).repeat().with_easing(pulsating_between(0.4, 1.)),
                    |title, delta| title.opacity(delta),
                )
                .into_any_element()
        } else {
            title.into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .child(
                // TraceCollapsibleTrigger (gap 4): the TraceLine (gap 8), then the chevron.
                div()
                    .id(SharedString::from(format!("trace-{}", launch.id)))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap_1()
                    .type_sm()
                    .text_color(color)
                    .cursor_pointer()
                    .hover(move |style| style.text_color(hover))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(common::icon(icon, 16.))
                            .child(title)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(theme.muted_foreground.opacity(0.7))
                                    .font_features(common::tabular())
                                    .child(started),
                            ),
                    )
                    .child(
                        common::icon(Hugeicon::ArrowRight01, 16.)
                            .when(open, |icon| icon.rotate(radians(std::f32::consts::FRAC_PI_2))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&id) {
                            this.expanded.insert(id.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(open, |this| {
                let log = [
                    launch.flags.join("\n"),
                    String::new(),
                    if launch.log.is_empty() { "No output captured.".into() } else { launch.log.clone() },
                ]
                .join("\n");
                let log = if launch.flags.is_empty() { log.trim_start_matches('\n').to_string() } else { log };
                this.child(
                    div()
                        .mt_2()
                        .mb_1()
                        .ml(px(7.))
                        .border_l_1()
                        .border_color(theme.border)
                        .pl(px(15.))
                        .pr_1()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_xs()
                        .line_height(relative(1.625))
                        .text_color(theme.muted_foreground)
                        .child(format!("{}. {}", launch_runtime(game, launch), launch.detail))
                        .child(
                            div()
                                .id(SharedString::from(format!("log-{}", launch.id)))
                                .max_h(px(240.))
                                .overflow_y_scroll()
                                .rounded(px(8.))
                                .bg(theme.muted)
                                .p_2()
                                .text_size(px(11.))
                                .text_color(theme.foreground)
                                .child(log),
                        )
                        .when(failed && !agents.is_empty(), |this| {
                            this.child(self.ask_agent(agents, launch.id.clone(), "trace", cx))
                        }),
                )
            })
            .into_any_element()
    }
}

/// "+" beside the link chips: a menu of the sites shown in Settings that the game is not
/// linked to yet; each opens the link dialog.
fn link_menu(game_id: String, sites: Vec<Site>) -> AnyElement {
    Popover::new("link-add-menu")
        .anchor(Anchor::TopLeft)
        .p_1()
        .trigger(
            Button::new("link-add")
                .outline()
                .xsmall()
                .icon(Hugeicon::PlusSign)
                .accessibility_label("Link to a site")
                .tooltip("Link to a site"),
        )
        .content(move |_, _, cx| {
            let popover = cx.entity().downgrade();
            div()
                .w(px(160.))
                .flex()
                .flex_col()
                .children(sites.iter().map(|&site| {
                    let (popover, id) = (popover.clone(), game_id.clone());
                    common::menu_row(SharedString::from(format!("link-add-{}", site.as_str())), cx)
                        .test_support()
                        .child(common::site_logo(site.as_str(), true).size(px(16.)))
                        .child(site.label())
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx)).ok();
                            crate::ui::metadata_dialog::open(id.clone(), site, window, cx);
                        })
                }))
                .into_any_element()
        })
        .into_any_element()
}

/// One line per launch, in the past tense once it is over.
fn launch_title(launch: &Launch) -> String {
    let length = launch
        .ended_at
        .as_deref()
        .and_then(model::parse_iso)
        .zip(model::parse_iso(&launch.started_at))
        .map(|(end, start)| model::format_seconds((end - start) as f64 / 1000.));
    match (launch.outcome, length) {
        (Outcome::Running, _) => "Playing".into(),
        (Outcome::Ended, Some(length)) => format!("Played for {length}"),
        (Outcome::Ended, None) => "Played".into(),
        (Outcome::Stopped, Some(length)) => format!("Stopped after {length}"),
        (Outcome::Stopped, None) => "Stopped".into(),
        (Outcome::Failed, Some(length)) => format!("Failed after {length}"),
        (Outcome::Failed, None) => "Failed to start".into(),
        (Outcome::Interrupted, _) => "Tracking interrupted".into(),
    }
}

/// What ran a launch. Windows: Steam and Sikarugir launches name their app; older ones only
/// the bottle. Ren'Py and mkxp-z launches name their own runtime (Electron said "macOS").
fn launch_runtime(game: &Game, launch: &Launch) -> String {
    match game.kind() {
        Kind::Windows if launch.runtime.contains(" · ") => launch.runtime.clone(),
        Kind::Windows => format!("CrossOver bottle {}", launch.runtime),
        Kind::Nwjs => format!("NW.js {}", launch.runtime),
        _ if launch.runtime.is_empty() => "macOS".into(),
        _ => launch.runtime.clone(),
    }
}
