//! The header (banner or glow, artwork tile, name, favorite, tags, path) and the action bar
//! (Play, facts, Finder, terminal and agents, Delete). Spec: ui-main.md §4.2, §4.3.

use super::{DeleteMode, GamePage, playable};
use crate::theme::{Type as _, palette};
use crate::ui::common::{self, Button, Hugeicon, Side};
use aperto_core::launch::Via;
use aperto_core::model::{self, Game, Kind, Launch, Place, Slot};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{prelude::*, *};
use std::time::Duration;

/// "Today", "Yesterday", "3 days ago": calendar days in local time, so a game played this
/// morning never reads "Yesterday" (Electron rounded the hours between).
pub fn last_played(game: &Game) -> String {
    let Some(played) = game.last_played.as_deref().and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
    else {
        return "Never".into();
    };
    let played = played.with_timezone(&chrono::Local).date_naive();
    let days = (played - chrono::Local::now().date_naive()).num_days();
    match days {
        0 => "Today".into(),
        -1 => "Yesterday".into(),
        1 => "Tomorrow".into(),
        days if days < 0 => format!("{} days ago", -days),
        days => format!("In {days} days"),
    }
}

/// What starts the game, as shown beside Play.
pub fn runs_with(game: &Game, launches: &[&Launch], place: Option<&Place>) -> String {
    if let Some(steam) = &game.steam {
        return format!("Steam · {}", steam.bottle);
    }
    if model::steam_app(game).is_some() {
        return "Steam · macOS".into();
    }
    match game.kind() {
        Kind::Mac => "macOS".into(),
        Kind::Rgss => "mkxp-z".into(),
        // The release a Ren'Py game needs is only known once it has launched.
        Kind::Renpy => launches
            .iter()
            .find(|launch| launch.runtime.starts_with("Ren'Py"))
            .map_or("Ren'Py".into(), |launch| launch.runtime.clone()),
        Kind::Windows => place.map_or("CrossOver or Sikarugir".into(), Place::label),
        Kind::Nwjs => game.runtime.as_ref().map_or("No runtime".into(), |runtime| format!("NW.js {runtime}")),
    }
}

impl GamePage {
    pub(super) fn render_header(&self, game: &Game, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let data_dir = self.data_dir(cx);
        let banner = common::image_file(game, Slot::Banner, data_dir.as_deref());
        let background = theme.background;
        let busy = self.busy();
        let has_banner = banner.is_some();
        let backdrop = match (&banner, &self.artwork) {
            (Some(banner), _) => Some(
                img(banner.clone()).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).into_any_element(),
            ),
            (None, Some(artwork)) => Some(
                img(artwork.glow.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .opacity(0.4)
                    .into_any_element(),
            ),
            _ => None,
        };
        // `from-background/10 via-background/40 to-background` over a banner, else from transparent.
        // GPUI gradients take two stops, so the banner's is two halves.
        let fade = |from: f32, to: f32| {
            linear_gradient(
                180.,
                linear_color_stop(background.opacity(from), 0.),
                linear_color_stop(background.opacity(to), 1.),
            )
        };
        let gradient = if has_banner {
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .child(div().flex_1().bg(fade(0.1, 0.4)))
                .child(div().flex_1().bg(fade(0.4, 1.)))
        } else {
            div().absolute().inset_0().bg(fade(0., 1.))
        };
        let controls = div()
            .absolute()
            .top_4()
            .right(px(32.))
            .flex()
            .gap_2()
            .opacity(0.)
            .group_hover("hero", |style| style.opacity(1.))
            // Electron's `bg-background/50` loses to the outline's `dark:bg-input/30`, the kit's own.
            .children([Slot::Icon, Slot::Banner].map(|slot| {
                Button::new(if slot == Slot::Icon { "change-icon" } else { "change-banner" })
                    .outline()
                    .small()
                    .icon(Hugeicon::Image01)
                    .label(if slot == Slot::Icon { "Change icon" } else { "Change banner" })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_artwork(slot, window, cx)))
            }))
            .when(has_banner, |this| {
                this.child(
                    Button::new("remove-banner")
                        .outline()
                        .small()
                        .icon(Hugeicon::Cancel01)
                        .tooltip("Remove banner")
                        .accessibility_label("Remove banner")
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let Some(id) = this.game_id.clone() else { return };
                            this.act(window, cx, move |core| aperto_core::meta::artwork::clear_banner(core, &id));
                        })),
                )
            });
        let favorite = game.is_favorite();
        let root: SharedString = game.root.clone().into();
        div()
            .id("hero")
            .group("hero")
            .relative()
            .h(px(256.))
            .flex_shrink_0()
            .overflow_hidden()
            .children(backdrop)
            .child(gradient)
            .child(
                div()
                    .relative()
                    .h_full()
                    .flex()
                    .items_end()
                    .gap_5()
                    .px_8()
                    .pb_6()
                    .child(self.render_tile(game, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pb_1()
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(common::width_probe(self.title_width.clone(), cx.entity().downgrade()))
                                    // The star (32) and its gap (8) share the row.
                                    .child(title(&game.name, self.title_width.get() - px(40.), window, cx))
                                    .child(
                                        div()
                                            .id("favorite")
                                            .size_8()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(8.))
                                            .cursor_pointer()
                                            .map(|this| {
                                                let hover_bg = background.opacity(0.5);
                                                if favorite {
                                                    this.hover(move |style| style.bg(hover_bg)).child(
                                                        common::icon(Hugeicon::StarFilled, 20.)
                                                            .text_color(palette::amber_400()),
                                                    )
                                                } else {
                                                    let (rest, hover) =
                                                        (theme.foreground.opacity(0.5), theme.foreground);
                                                    this.text_color(rest)
                                                        .hover(move |style| style.bg(hover_bg).text_color(hover))
                                                        .child(common::icon(Hugeicon::Star, 20.))
                                                }
                                            })
                                            .tooltip(move |window, cx| {
                                                Tooltip::new(if favorite {
                                                    "Remove from favorites"
                                                } else {
                                                    "Add to favorites"
                                                })
                                                .build(window, cx)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                let Some(id) = this.game_id.clone() else { return };
                                                this.act(window, cx, move |core| {
                                                    aperto_core::settings::set_favorite(core, &id, !favorite)
                                                });
                                            })),
                                    ),
                            )
                            .when(!game.tags.is_empty(), |this| this.child(self.render_tag_line(game, window, cx)))
                            .child(
                                div()
                                    .id("game-root")
                                    .mt_1()
                                    .truncate()
                                    .type_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(root.clone())
                                    .tooltip(move |window, cx| Tooltip::new(root.clone()).build(window, cx)),
                            ),
                    ),
            )
            .child(controls)
            .into_any_element()
    }

    /// 112px tile: the icon whole over a blurred copy ("Most NW.js games only ship a small square
    /// icon"), else the name's first letter.
    fn render_tile(&self, game: &Game, cx: &App) -> AnyElement {
        let theme = cx.theme();
        // `ring-1` sits outside the 112px box: a 114px bordered box with -1px margins.
        let tile = div()
            .relative()
            .size(px(114.))
            .m(px(-1.))
            .flex_shrink_0()
            .rounded(px(18.))
            .overflow_hidden()
            .bg(theme.muted)
            .border_1()
            .border_color(theme.foreground.opacity(0.1));
        match &self.artwork {
            // Images are not clipped by their parent's corners, so the cover copy has its own.
            Some(artwork) => tile
                .child(
                    img(artwork.tile.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(px(17.))
                        .object_fit(ObjectFit::Cover)
                        .opacity(0.5),
                )
                .child(
                    // `p-[8%]` of 112.
                    div()
                        .absolute()
                        .inset_0()
                        .p(px(9.))
                        .child(img(artwork.file.clone()).size_full().object_fit(ObjectFit::Contain)),
                )
                .into_any_element(),
            None => tile
                .flex()
                .items_center()
                .justify_center()
                .type_4xl()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground.opacity(0.6))
                .child(crate::ui::sidebar::first_letter(&game.name))
                .into_any_element(),
        }
    }

    /// Tags on one line; those that do not fit are counted in a "+N" chip whose hover card lists them.
    fn render_tag_line(&self, game: &Game, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let library = &self.state.read(cx).snapshot.library;
        let tags = &game.tags;
        // Chips are text + 16px padding (+14px for a color dot); their ring sits outside.
        let width = |tag: &str| {
            let dot = if library.tag_color(tag).is_some() { px(14.) } else { px(0.) };
            common::text_width(tag, px(12.), FontWeight::NORMAL, window, cx) + px(16.) + dot
        };
        let available = self.tag_line_width.get();
        let more = common::text_width(&format!("+{}", tags.len()), px(12.), FontWeight::NORMAL, window, cx) + px(16.);
        let mut used = px(0.);
        let mut shown = 0;
        for (index, tag) in tags.iter().enumerate() {
            let chip = width(tag) + if index > 0 { px(6.) } else { px(0.) };
            // The last tag fits without the "+N" chip; earlier ones must leave room for it.
            let room = if index == tags.len() - 1 { available } else { available - more - px(6.) };
            if available > px(0.) && used + chip > room {
                break;
            }
            used += chip;
            shown += 1;
        }
        let page = cx.entity().downgrade();
        let chip = |index: usize, tag: &String, listed: bool| {
            tag_chip(index, tag, library.tag_color(tag), listed, page.clone(), cx)
        };
        let visible: Vec<_> = tags[..shown].iter().enumerate().map(|(index, tag)| chip(index, tag, false)).collect();
        let hidden: Vec<(String, Option<model::TagColor>)> =
            tags[shown..].iter().map(|tag| (tag.clone(), library.tag_color(tag))).collect();
        let label: SharedString = format!("{} more tags: {}", hidden.len(), tags[shown..].join(", ")).into();
        // 1px of room above and below for the chips' rings, which the clip would cut.
        div()
            .relative()
            .mt(px(7.))
            .mb(px(-1.))
            .py(px(1.))
            .flex()
            .min_w_0()
            .gap(px(6.))
            .overflow_hidden()
            .child(common::width_probe(self.tag_line_width.clone(), cx.entity().downgrade()))
            .children(visible)
            .when(!hidden.is_empty(), |this| {
                let count = hidden.len();
                this.child(
                    HoverCard::new("more-tags")
                        .anchor(Anchor::TopLeft)
                        .open_delay(Duration::from_millis(150))
                        // The card lists the tags; Electron gives the chip only an accessible name.
                        .trigger(
                            chip_frame(div().id("more-tags-trigger").aria_label(label), false, cx)
                                .child(format!("+{count}")),
                        )
                        .p_2()
                        .content(move |_, _, cx| {
                            div().max_w(px(384.)).flex().flex_wrap().gap(px(6.)).children(
                                hidden.iter().enumerate().map(|(index, (tag, color))| {
                                    tag_chip(shown + index, tag, *color, true, page.clone(), cx)
                                }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_actions(&self, game: &Game, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let _ = window;
        let theme = cx.theme();
        let state = self.state.read(cx);
        let snapshot = &state.snapshot;
        let running = snapshot.is_active(&game.id);
        let can_play = playable(game, snapshot);
        let steam = model::steam_app(game).is_some();
        // A preparing launch keeps the page busy, but Stop must stay reachable to cancel it.
        let busy = self.busy() && !running;
        let agents = model::shown_agents(&snapshot.agents, &snapshot.library);
        let terminal = aperto_core::launch::terminals::chosen(&snapshot.library, &snapshot.terminals);
        let launches: Vec<&Launch> =
            snapshot.library.launches.iter().filter(|launch| launch.game_id == game.id).collect();
        let place = model::runs_in(Some(game), &snapshot.library);
        let plays = model::play_count(game, &snapshot.library.launches);
        let played_for = if game.last_played.is_some() {
            model::format_seconds(model::playtime(game, &snapshot.library.launches))
        } else {
            "—".into()
        };
        let plays_tip: SharedString = format!("Played {plays} {}", if plays == 1 { "time" } else { "times" }).into();
        let runs = runs_with(game, &launches, place.as_ref());
        let crossover = game.steam.is_some() || game.kind() == Kind::Windows;

        // Electron's `disabled:opacity-50` fades the button as one layer, over the bar's color.
        // GPUI fades each fill and glyph on its own, so the label would show the gray fill through
        // it; the disabled colors are mixed here instead.
        let play_disabled = busy || (!running && !can_play);
        let bar = theme.background.blend(crate::theme::tokens::card().opacity(0.4));
        let faded = |color: Hsla| bar.blend(color.opacity(0.5));
        let (faded_bg, faded_fg) = (faded(theme.primary), faded(theme.primary_foreground));
        // `h-11 min-w-36`, filled inside a transparent 1px border (`bg-clip-padding`): 142 x 42
        // inside the 1px padding of the group.
        let play = Button::new("play")
            .primary()
            .large()
            .h(px(42.))
            .min_w(px(142.))
            .text_base()
            .child(if running {
                common::icon(Hugeicon::StopFilled, 16.)
            } else {
                common::icon(Hugeicon::PlayFilled, 16.)
            })
            .child(if running { "Stop" } else { "Play" })
            .disabled(play_disabled)
            .when(play_disabled, |button| button.opacity(1.).bg(faded_bg).text_color(faded_fg))
            .when(!running && steam, |button| button.joined(Side::Left).tooltip("Play through Steam"))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_play(Via::Steam, window, cx)));
        let weak = cx.entity().downgrade();
        let how = (!running && steam).then(|| {
            let weak = weak.clone();
            Popover::new("how-to-play")
                .anchor(Anchor::TopLeft)
                .p_1()
                .trigger(
                    Button::new("how-to-play-trigger")
                        .primary()
                        .large()
                        .joined(Side::Right)
                        .h(px(42.))
                        .w(px(31.))
                        .icon(Hugeicon::ArrowDown01)
                        .disabled(busy || !can_play)
                        .when(busy || !can_play, |button| button.opacity(1.).bg(faded_bg).text_color(faded_fg))
                        .accessibility_label("Choose how to play")
                        .tooltip("Choose how to play"),
                )
                .content(move |_, _, cx| {
                    let options = [
                        (
                            Via::Steam,
                            common::site_logo("steam", true).into_any_element(),
                            "Play via Steam",
                            "Keeps Steam's updates, achievements, and DRM.",
                        ),
                        (
                            Via::Aperto,
                            common::aperto_mark(16.).into_any_element(),
                            "Play via Aperto",
                            "Runs the game directly, without Steam.",
                        ),
                    ];
                    let popover = cx.entity().downgrade();
                    div()
                        .w(px(248.))
                        .flex()
                        .flex_col()
                        .children(options.into_iter().enumerate().map(|(index, (via, icon, label, hint))| {
                            let (weak, popover) = (weak.clone(), popover.clone());
                            menu_option(("play-via", index), icon, label, hint, cx).on_click(move |_, window, cx| {
                                popover.update(cx, |popover, cx| popover.dismiss(window, cx)).ok();
                                weak.update(cx, |this, cx| this.toggle_play(via, window, cx)).ok();
                            })
                        }))
                        .into_any_element()
                })
        });
        let fact = |label: &'static str, value: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().type_xs().text_color(theme.muted_foreground).child(label))
                .child(value)
        };
        let shown = cx.try_global::<crate::theme::Look>().copied().unwrap_or_default().ratings;
        let stars = self.rating.clone().filter(|_| crossover && shown).map(|rating| {
            let name = game.name.clone();
            let tip: SharedString = format!(
                "CodeWeavers rates {} {} of 5 in CrossOver on Mac.\nClick to open its page.",
                rating.title, rating.stars
            )
            .into();
            div()
                .id("crossover-stars")
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(|style| style.opacity(0.8))
                .children((1..=5).map(|star| {
                    if star <= rating.stars {
                        common::icon(Hugeicon::StarFilled, 12.).text_color(palette::amber_400())
                    } else {
                        common::icon(Hugeicon::Star, 12.).text_color(theme.muted_foreground.opacity(0.5))
                    }
                }))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let name = name.clone();
                    let task = this.state.update(cx, |state, cx| {
                        state.command(cx, move |core| aperto_core::windows::rating::rating(core, &name))
                    });
                    cx.spawn(async move |_, cx| {
                        if let Ok(Some(rating)) = task.await {
                            cx.update(|cx| cx.open_url(&rating.url));
                        }
                    })
                    .detach();
                }))
        });
        let facts = div()
            .flex()
            .gap_8()
            .text_sm()
            .child(fact(
                "Last played",
                div().child(if running { "Now".to_string() } else { last_played(game) }).into_any_element(),
            ))
            .child(fact(
                "Played for",
                div()
                    .id("played-for")
                    .child(played_for)
                    .tooltip(move |window, cx| Tooltip::new(plays_tip.clone()).build(window, cx))
                    .into_any_element(),
            ))
            .child(fact(
                "Runs with",
                div().flex().items_center().gap_2().child(runs).children(stars).into_any_element(),
            ));

        let root = std::path::PathBuf::from(&game.root);
        let finder = Button::new("show-in-finder")
            .outline()
            .large()
            .icon(Hugeicon::FolderOpen)
            .accessibility_label("Show in Finder")
            .tooltip("Show in Finder")
            .on_click(move |_, _, cx| cx.reveal_path(&root));
        let terminal_buttons = terminal.map(|terminal| {
            let label: SharedString = format!("Open in {}", terminal.name).into();
            let open = Button::new("open-terminal")
                .outline()
                .large()
                .icon(Hugeicon::ComputerTerminal01)
                .accessibility_label(label.clone())
                .tooltip(label)
                .when(!agents.is_empty(), |button| button.joined(Side::Left))
                .on_click(cx.listener(|this, _, window, cx| {
                    let Some(id) = this.game_id.clone() else { return };
                    this.act(window, cx, move |core| aperto_core::launch::terminals::open_terminal(core, &id));
                }));
            let weak = weak.clone();
            let agents = agents.clone();
            let name = terminal.name.clone();
            div().flex().child(open).when(!agents.is_empty(), move |this| {
                this.child(
                    Popover::new("agents")
                        .anchor(Anchor::TopRight)
                        .p_1()
                        .trigger(
                            Button::new("agents-trigger")
                                .outline()
                                .large()
                                .joined(Side::Right)
                                .w_6()
                                .icon(Hugeicon::ArrowDown01)
                                .accessibility_label("Open a coding agent")
                                .tooltip("Open a coding agent in the game's folder"),
                        )
                        .content(move |_, _, cx| {
                            let popover = cx.entity().downgrade();
                            div()
                                .w(px(232.))
                                .flex()
                                .flex_col()
                                .child(common::menu_note(format!("Open in {name} with"), cx))
                                .children(agents.iter().enumerate().map(|(index, agent)| {
                                    let (weak, popover, agent_id) = (weak.clone(), popover.clone(), agent.id.clone());
                                    common::menu_row(("agent", index), cx)
                                        .child(common::agent_logo(&agent.id, 16.))
                                        .child(agent.name.clone())
                                        .on_click(move |_, window, cx| {
                                            popover.update(cx, |popover, cx| popover.dismiss(window, cx)).ok();
                                            let agent = agent_id.clone();
                                            weak.update(cx, |this, cx| {
                                                let Some(id) = this.game_id.clone() else { return };
                                                this.act(window, cx, move |core| {
                                                    aperto_core::launch::agents::open_agent(core, &id, &agent, None)
                                                });
                                            })
                                            .ok();
                                        })
                                }))
                                .child(
                                    common::menu_note(
                                        "The agent is told where the game is and how Aperto runs it.",
                                        cx,
                                    )
                                    .pb_1(),
                                )
                                .into_any_element()
                        }),
                )
            })
        });
        let delete = {
            let steam_hint = if steam { "Uninstalls it through Steam." } else { "Moves the folder to the Trash." };
            let (open, close) = (weak.clone(), weak.clone());
            let pick = weak.clone();
            Popover::new("delete")
                .anchor(Anchor::TopRight)
                .p_1()
                .open(self.delete_menu)
                .on_open_change(move |open_now, window, cx| {
                    // A shift-click deletes from disk at once (below), so the menu stays shut.
                    if *open_now && window.modifiers().shift {
                        return;
                    }
                    open.update(cx, |this, cx| {
                        this.delete_menu = *open_now;
                        cx.notify();
                    })
                    .ok();
                })
                .trigger(
                    super::destructive(Button::new("delete-trigger"), cx)
                        // `icon-lg`, filled inside a transparent 1px border: 34 inside 36.
                        .size(px(34.))
                        .m(px(1.))
                        .icon(Hugeicon::Delete02)
                        .accessibility_label("Delete")
                        .tooltip("Delete\nShift-click to delete from disk")
                        .disabled(busy || running)
                        // Shift skips the menu and goes straight to deleting from disk.
                        .on_click(move |event, window, cx| {
                            if event.modifiers().shift {
                                close.update(cx, |this, cx| this.start_delete(DeleteMode::Trash, window, cx)).ok();
                            }
                        }),
                )
                .content(move |_, _, cx| {
                    let options = [
                        (
                            DeleteMode::Remove,
                            Hugeicon::Cancel01,
                            "Remove from library",
                            "Keeps the folder. Restore it later in Settings.",
                        ),
                        (DeleteMode::Trash, Hugeicon::Delete02, "Delete from disk", steam_hint),
                    ];
                    div()
                        .w(px(248.))
                        .flex()
                        .flex_col()
                        .children(options.into_iter().enumerate().map(|(index, (mode, icon, label, hint))| {
                            let pick = pick.clone();
                            menu_option(
                                ("delete-option", index),
                                common::icon(icon, 16.).into_any_element(),
                                label,
                                hint,
                                cx,
                            )
                            .on_click(move |_, window, cx| {
                                pick.update(cx, |this, cx| this.start_delete(mode, window, cx)).ok();
                            })
                        }))
                        .into_any_element()
                })
        };
        div()
            .flex()
            .items_center()
            .gap_8()
            .border_y_1()
            .border_color(theme.border)
            .bg(crate::theme::tokens::card().opacity(0.4))
            .px_8()
            .py_4()
            .child(div().flex().p(px(1.)).child(play).children(how))
            .child(facts)
            .child(div().ml_auto().flex().gap_2().child(finder).children(terminal_buttons).child(delete))
            .into_any_element()
    }
}

/// The name, `text-3xl font-semibold tracking-tight`. GPUI has no letter spacing, so the title
/// paints its shaped glyphs itself, each moved left by 0.025em for every character before it (as
/// CSS tracks). A name that would not fit on one line wraps as plain, untracked text.
fn title(name: &str, available: Pixels, window: &Window, cx: &App) -> AnyElement {
    let size = px(30.);
    let color = cx.theme().foreground;
    let font = Font { weight: FontWeight::SEMIBOLD, ..font(cx.theme().font_family.clone()) };
    let run = TextRun { len: name.len(), font, color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(SharedString::from(name.to_string()), size, &[run], None);
    let tracking = size * -0.025;
    let width = line.width + tracking * name.chars().count() as f32;
    if available <= px(0.) || width > available {
        return div().min_w_0().type_3xl().font_weight(FontWeight::SEMIBOLD).child(name.to_string()).into_any_element();
    }
    let height = px(36.);
    div()
        .id("game-title")
        .aria_label(SharedString::from(name.to_string()))
        .flex_shrink_0()
        .w(width)
        .h(height)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let baseline = (height - line.ascent - line.descent) / 2. + line.ascent;
                    for run in &line.runs {
                        for glyph in &run.glyphs {
                            let before = line.text[..glyph.index].chars().count() as f32;
                            let origin = bounds.origin
                                + point(glyph.position.x + tracking * before, baseline + glyph.position.y);
                            let _ = if glyph.is_emoji {
                                window.paint_emoji(origin, run.font_id, glyph.id, size)
                            } else {
                                window.paint_glyph(origin, run.font_id, glyph.id, size, color)
                            };
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// A tag of the header line (or, `listed`, of its "+N" card): click shows the games with it.
fn tag_chip(
    index: usize,
    tag: &str,
    color: Option<model::TagColor>,
    listed: bool,
    page: WeakEntity<GamePage>,
    cx: &App,
) -> Stateful<Div> {
    let tag_name = tag.to_string();
    let tip: SharedString = format!("Show games tagged {tag}").into();
    chip_frame(div().id(("tag-chip", index)), listed, cx)
        .cursor_pointer()
        .when(color.is_some(), |this| this.child(common::tag_dot(color, cx)))
        .child(tag.to_string())
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_click(move |_, _, cx| {
            page.update(cx, |this, cx| this.show_tag(tag_name.clone(), cx)).ok();
        })
}

/// TagLine's chip: 24px, `rounded-md`, px 8, `text-xs`. On the header it is `background/50` with a
/// `foreground/10` ring outside its box (a 26px bordered box with -1px margins); in the "+N" card
/// (`listed`) it is plain `secondary`.
fn chip_frame(chip: Stateful<Div>, listed: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let chip =
        chip.flex_shrink_0().flex().items_center().gap(px(6.)).rounded(px(8.)).px_2().type_xs().whitespace_nowrap();
    if listed {
        let hover = theme.secondary.opacity(0.7);
        chip.h_6().bg(theme.secondary).text_color(theme.secondary_foreground).hover(move |style| style.bg(hover))
    } else {
        let (bg, hover, fg) = (theme.background.opacity(0.5), theme.background.opacity(0.8), theme.foreground);
        chip.h(px(26.))
            .m(px(-1.))
            .bg(bg)
            .text_color(fg.opacity(0.8))
            .border_1()
            .border_color(fg.opacity(0.1))
            .hover(move |style| style.bg(hover).text_color(fg))
    }
}

/// A popover row with a hint under its label (Play via, Delete): `items-start gap-2.5`, the
/// 16px icon nudged down 2px to sit on the label's line.
fn menu_option(id: impl Into<ElementId>, icon: AnyElement, label: &str, hint: &str, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .flex()
        .items_start()
        .gap(px(10.))
        .rounded(px(8.))
        .px_2()
        .py(px(6.))
        .cursor_pointer()
        .hover(|style| style.bg(theme.accent))
        .child(div().mt(px(2.)).flex_shrink_0().child(icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(label.to_string())
                .child(div().type_xs().text_color(theme.muted_foreground).child(hint.to_string())),
        )
}

#[cfg(test)]
mod tests {
    use super::last_played;
    use aperto_core::model::Game;

    #[test]
    fn last_played_counts_calendar_days() {
        let mut game = Game::default();
        assert_eq!(last_played(&game), "Never");
        game.last_played = Some(chrono::Local::now().to_rfc3339());
        assert_eq!(last_played(&game), "Today");
        game.last_played = Some((chrono::Local::now() - chrono::Duration::days(3)).to_rfc3339());
        assert_eq!(last_played(&game), "3 days ago");
    }
}
