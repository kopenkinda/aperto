//! The link dialog: search a site, pick the match, choose tags and banner (spec: ui-settings.md
//! §8, metadata.md §5). F95zone also takes a pasted thread link, and searches only while its
//! account is signed in. Owner: ui-settings.

use super::settings::widgets::{self, TaskState, count};
use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::meta::linking::{self, ApplyMetadata, MetadataMatch};
use aperto_core::model::{self, Game, Site, StoreSite};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use gpui_kit::{prelude::*, *};

/// Opens "Link <game> on <Site>" in `window`.
pub fn open(game_id: String, site: Site, window: &mut Window, cx: &mut App) {
    let Some(game) = AppState::global(cx).read(cx).snapshot.game(&game_id).cloned() else { return };
    let view = cx.new(|cx| LinkDialog::new(game, site, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        // 576 inside a 1px border: Electron's edge is a ring outside its 576px box.
        dialog
            .centered()
            .close_button(false)
            // Return searches again; the kit's default would also close the dialog.
            .on_ok(|_, _, _| false)
            .w(px(578.))
            .p_0()
            .rounded(px(14.))
            .bg(cx.theme().popover)
            .child(view.clone())
    });
}

struct LinkDialog {
    state: Entity<AppState>,
    /// The game as it was when the dialog opened; `game()` reads the current one.
    opened: Game,
    site: Site,
    task: Entity<TaskState>,
    query: Entity<InputState>,
    /// `None` while searching.
    matches: Option<Vec<MetadataMatch>>,
    selected: Option<MetadataMatch>,
    /// The match's tags without blocked ones; `None` while reading them.
    tags: Option<Vec<String>>,
    chosen: Vec<String>,
    banner: Option<String>,
    use_banner: bool,
    /// Each search and each pick bumps these, so a late answer cannot replace a newer one
    /// (Electron had no such guard, SUSPECT).
    searches: usize,
    picks: usize,
    _subscriptions: Vec<Subscription>,
}

impl LinkDialog {
    fn new(game: Game, site: Site, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let task = cx.new(|_| TaskState::default());
        let name = model::search_name(&game.name);
        let query = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let _subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&task, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |this, query, event: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let text = query.read(cx).value().to_string();
                    this.search(Some(text), cx);
                }
            }),
        ];
        let mut this = Self {
            state,
            opened: game,
            site,
            task,
            query,
            matches: None,
            selected: None,
            tags: None,
            chosen: Vec::new(),
            banner: None,
            use_banner: false,
            searches: 0,
            picks: 0,
            _subscriptions,
        };
        this.search(None, cx);
        this
    }

    fn game(&self, cx: &App) -> Game {
        self.state.read(cx).snapshot.game(&self.opened.id).cloned().unwrap_or_else(|| self.opened.clone())
    }

    fn set_error(&self, error: Option<String>, cx: &mut Context<Self>) {
        self.task.update(cx, |task, cx| {
            task.error = error;
            cx.notify();
        });
    }

    fn search(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        self.searches += 1;
        self.picks += 1;
        let generation = self.searches;
        self.matches = None;
        self.selected = None;
        self.tags = None;
        self.set_error(None, cx);
        let (id, site) = (self.opened.id.clone(), self.site);
        // A pasted F95zone thread link finds that one thread: it is picked.
        let pasted = text.as_deref().and_then(aperto_core::stores::f95::thread_from_link);
        if site == Site::F95 && pasted.is_none() && !self.f95_signed_in(cx) {
            // Only a thread link works signed out; the list says how to search.
            self.matches = Some(Vec::new());
            cx.notify();
            return;
        }
        let job = widgets::read(cx, move |core| linking::find_metadata(core, &id, text.as_deref(), Some(site)));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.searches != generation {
                    return;
                }
                let found = match result {
                    Ok(found) => found,
                    Err(error) => {
                        this.set_error(widgets::shown_error(&error), cx);
                        Vec::new()
                    }
                };
                let game = this.game(cx);
                let linked = game.link(this.site).map(|link| link.id.clone());
                let likely = found
                    .iter()
                    .find(|item| Some(&item.id) == linked.as_ref() || Some(&item.id) == pasted.as_ref())
                    .or_else(|| found.iter().find(|item| model::title_matches(&game.name, &item.title)))
                    .cloned();
                this.matches = Some(found);
                if let Some(likely) = likely {
                    this.pick(likely, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn f95_signed_in(&self, cx: &App) -> bool {
        self.state.read(cx).snapshot.account(StoreSite::F95).is_signed_in()
    }

    fn pick(&mut self, choice: MetadataMatch, cx: &mut Context<Self>) {
        self.picks += 1;
        let generation = self.picks;
        self.tags = None;
        self.banner = None;
        self.set_error(None, cx);
        let (site, id) = (choice.site, choice.id.clone());
        self.selected = Some(choice);
        let job = widgets::read(cx, move |core| linking::details(core, site, &id));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.picks != generation {
                    return;
                }
                match result {
                    Ok(details) => {
                        let game = this.game(cx);
                        let blocked = this.state.read(cx).snapshot.library.blocked().to_vec();
                        let found: Vec<String> =
                            details.tags.into_iter().filter(|tag| !blocked.contains(tag)).collect();
                        this.banner =
                            details.banner.or_else(|| this.selected.as_ref().and_then(|choice| choice.banner.clone()));
                        // Ticked only for games without a banner, so a chosen one is not replaced by accident.
                        this.use_banner = game.banner.is_none();
                        this.chosen = found.iter().filter(|tag| !game.tags.contains(tag)).cloned().collect();
                        this.tags = Some(found);
                    }
                    Err(error) => {
                        this.tags = Some(Vec::new());
                        this.set_error(widgets::shown_error(&error), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn added(&self, game: &Game) -> Vec<String> {
        self.chosen.iter().filter(|tag| !game.tags.contains(tag)).cloned().collect()
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(choice) = self.selected.clone() else { return };
        let game = self.game(cx);
        let apply = ApplyMetadata {
            id: game.id.clone(),
            site: choice.site,
            match_id: choice.id,
            title: choice.title,
            tags: self.added(&game),
            banner: self.banner.clone().filter(|_| self.use_banner),
            version: choice.version,
        };
        let handle = window.window_handle();
        widgets::run(
            &self.task,
            cx,
            move |core| linking::apply_metadata(core, apply),
            move |(), cx| {
                handle.update(cx, |_, window, cx| window.close_dialog(cx)).ok();
            },
        );
    }

    fn match_row(&self, index: usize, item: &MetadataMatch, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected.as_ref().is_some_and(|choice| choice.site == item.site && choice.id == item.id);
        let cover = cover(item.cover.as_deref(), 64., 40., cx);
        // Steam's detail is only "Steam"; F95zone's hits also say their latest version.
        let detail = [(item.site != Site::Steam).then_some(item.detail.as_str()), item.version.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let choice = item.clone();
        div()
            .id(("match", index))
            .flex()
            .items_center()
            .gap_3()
            .p(px(6.))
            .rounded(px(10.))
            .border_1()
            .cursor_pointer()
            .border_color(if selected { theme.primary } else { theme.border })
            .when(selected, |row| row.bg(theme.primary.opacity(0.05)))
            .hover(|style| style.bg(theme.accent))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(item.title.clone()))
                    .when(!detail.is_empty(), |column| {
                        column.child(div().truncate().type_xs().text_color(theme.muted_foreground).child(detail))
                    }),
            )
            .when(selected, |row| row.child(Icon::new(Hugeicon::Tick02).size(px(16.)).mr_1().text_color(theme.primary)))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(choice.clone(), cx)))
            .into_any_element()
    }
}

impl Render for LinkDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let game = self.game(cx);
        let site = self.site.label();
        let busy = self.task.read(cx).busy;
        let error = self.task.read(cx).error.clone();
        let added = self.added(&game);

        let matches: Vec<AnyElement> = match self.matches.clone() {
            None => vec![widgets::loading("Searching…", cx)],
            // A failed search says why in the alert above.
            Some(found) if found.is_empty() && error.is_none() && self.site == Site::F95 && !self.f95_signed_in(cx) => {
                vec![sign_in_to_search(cx)]
            }
            Some(found) if found.is_empty() && error.is_none() => {
                let hint = if self.site == Site::F95 {
                    "Nothing found. Try a shorter name, or paste the game's thread link.".to_string()
                } else {
                    format!("Nothing found. Try a shorter name, or the title the game uses on {site}.")
                };
                vec![widgets::muted(hint, cx).into_any_element()]
            }
            Some(found) => found.iter().enumerate().map(|(index, item)| self.match_row(index, item, cx)).collect(),
        };

        let tags = self.selected.as_ref().map(|choice| {
            let header = div()
                .flex()
                .items_baseline()
                .justify_between()
                .type_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.muted_foreground)
                .child(format!("Tags on {}", choice.site.label()))
                .when(self.tags.as_ref().is_some_and(|tags| !tags.is_empty()), |header| {
                    let none = !added.is_empty();
                    header.child(
                        div()
                            .id("select-tags")
                            .font_weight(FontWeight::NORMAL)
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .child(if none { "Select none" } else { "Select all" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let game = this.game(cx);
                                this.chosen = if none {
                                    Vec::new()
                                } else {
                                    this.tags.iter().flatten().filter(|tag| !game.tags.contains(tag)).cloned().collect()
                                };
                                cx.notify();
                            })),
                    )
                });
            let list = match &self.tags {
                None => widgets::loading("Reading tags…", cx),
                Some(tags) if tags.is_empty() => widgets::muted("This game has no tags there.", cx).into_any_element(),
                Some(tags) => div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(tags.iter().enumerate().map(|(index, tag)| {
                        let has = game.tags.contains(tag);
                        let on = has || self.chosen.contains(tag);
                        let toggled = tag.clone();
                        div()
                            .id(("tag-toggle", index))
                            .h_6()
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .text_xs()
                            .border_1()
                            .map(|chip| {
                                if on {
                                    chip.bg(theme.primary.opacity(0.15))
                                        .border_color(theme.primary.opacity(0.4))
                                        .text_color(theme.foreground)
                                } else {
                                    chip.border_color(theme.foreground.opacity(0.1)).text_color(theme.muted_foreground)
                                }
                            })
                            .child(tag.clone())
                            .when(has, |chip| {
                                chip.opacity(0.6).tooltip(|window, cx| {
                                    gpui_kit::component::tooltip::Tooltip::new("Already on this game").build(window, cx)
                                })
                            })
                            .when(!has, |chip| {
                                chip.cursor_pointer().hover(|style| style.text_color(theme.foreground)).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(at) = this.chosen.iter().position(|item| *item == toggled) {
                                            this.chosen.remove(at);
                                        } else {
                                            this.chosen.push(toggled.clone());
                                        }
                                        cx.notify();
                                    }),
                                )
                            })
                    }))
                    .into_any_element(),
            };
            div().flex().flex_col().gap_2().child(header).child(list)
        });

        let banner = self.selected.as_ref().and(self.banner.clone()).map(|url| {
            let image = widgets::cover(Some(&url), px(544.), px(181.), cx);
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .type_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(Checkbox::new("use-banner").checked(self.use_banner).on_click(cx.listener(
                            |this, on: &bool, _, cx| {
                                this.use_banner = *on;
                                cx.notify();
                            },
                        )))
                        .child(if game.banner.is_some() {
                            "Replace the banner with this one"
                        } else {
                            "Use as banner"
                        }),
                )
                .child(
                    div()
                        .rounded(px(10.))
                        .overflow_hidden()
                        .when(!self.use_banner, |image| image.opacity(0.4))
                        .child(image),
                )
        });

        let label = if !added.is_empty() {
            format!("Link and add {}", count(added.len(), "tag", "tags"))
        } else if self.banner.is_some() && self.use_banner {
            "Link and use banner".into()
        } else {
            "Link".into()
        };
        let footer_bg = theme.popover.blend(theme.muted.opacity(0.5));
        let disabled = busy || self.selected.is_none() || self.tags.is_none();
        let footer = div()
            .flex()
            .justify_end()
            .gap_2()
            .p_4()
            .border_t_1()
            .border_color(theme.border)
            .bg(footer_bg)
            .rounded_b(px(14.))
            .child(framed(
                Button::new("link-cancel").ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)),
            ))
            .child(framed(
                Button::new("link-apply")
                    .primary()
                    .label(label)
                    .disabled(disabled)
                    // Electron fades the whole button, so the label mixes with the footer, not with
                    // the faded fill as GPUI's per-layer opacity would; these are its blended colors.
                    .when(disabled, |button| {
                        button
                            .opacity(1.)
                            .bg(footer_bg.blend(theme.primary.opacity(0.5)))
                            .text_color(footer_bg.blend(theme.primary_foreground.opacity(0.5)))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
            ));

        let description =
            format!("Pick the game on {site}, then choose which of its tags to add and whether to use its banner.");
        div()
            .id("link-dialog")
            .relative()
            .flex()
            .flex_col()
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_base()
                                    .line_height(relative(1.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("Link {} on {site}", game.name)),
                            )
                            // GPUI wraps when a line's trailing space passes the edge, where the
                            // browser lets it hang; one space of slack wraps at the same word.
                            .child(widgets::muted(description, cx).mr(px(-4.))),
                    )
                    .children(widgets::error_alert("link-error", &error, cx))
                    .child(
                        Input::new(&self.query)
                            .id("link-search")
                            .aria_label(format!("Search {site}"))
                            .prefix(Icon::new(Hugeicon::Search01).text_color(theme.muted_foreground)),
                    )
                    .child(div().flex().flex_col().gap_1().children(matches))
                    .children(tags)
                    .children(banner),
            )
            .child(footer)
            .child(close_button())
    }
}

/// A list cover `w` by `h` that fills its tile, as Electron's `object-cover`. `widgets::cover`
/// crops its thumbnail to a square first, which zooms into a wide tile.
pub(super) fn cover(url: Option<&str>, w: f32, h: f32, cx: &mut App) -> AnyElement {
    let tile = div().w(px(w)).h(px(h)).flex_shrink_0().rounded(px(4.)).overflow_hidden().bg(cx.theme().muted);
    let (Some(url), Some(file)) = (url, url.and_then(|url| widgets::remote_image(url, cx))) else {
        return tile.into_any_element();
    };
    // A Retina-sized copy, since GPUI keeps every decoded image and store art can be 2560 px wide.
    let (width, height) = (2. * w, 2. * h);
    let href = file.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><!-- {} --><image href="{href}" width="{width}" height="{height}" preserveAspectRatio="xMidYMid slice"/></svg>"#,
        url.replace("--", "")
    );
    tile.child(img(std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))).size_full())
        .into_any_element()
}

/// Signed out of F95zone: what works instead of search, and the way to Settings › Accounts.
fn sign_in_to_search(cx: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .child(widgets::muted(aperto_core::stores::f95::SIGN_IN_TO_SEARCH, cx))
        .child(Button::new("f95-sign-in").outline().label("Open Accounts").on_click(|_, window, cx| {
            window.close_dialog(cx);
            crate::window::open_settings(Some(super::settings::Page::Accounts), cx);
        }))
        .into_any_element()
}

/// shadcn's buttons have a transparent 1px border that their fill stops inside (`bg-clip-padding`),
/// so a 32px button shows a 30px fill and is 2px wider than its padding. The kit's ghost and primary
/// buttons have no border, so this keeps that ring as space around a 30px button.
fn framed(button: Button) -> Div {
    div().p(px(1.)).child(button.h(px(30.)).rounded(px(9.)))
}

/// shadcn's dialog close: a 28px ghost square with a 16px cross, 8px from the corner. The kit's is
/// 24 with a 14px cross, so the dialog opens with `close_button(false)` and draws this.
fn close_button() -> Button {
    Button::new("close")
        .ghost()
        .accessibility_label("Close")
        .absolute()
        .top_2()
        .right_2()
        .size(px(28.))
        .px_0()
        .child(crate::ui::common::icon(Hugeicon::Cancel01, 16.))
        .on_click(|_, window, cx| window.close_dialog(cx))
}
