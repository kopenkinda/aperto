//! Settings > Links & tags > Tags: Find online, Blocked, the tag list with rename, color, block
//! and delete (spec: ui-settings.md §4). Owner: ui-settings.

use super::settings::widgets::{self, TaskState, count, field, hint};
use super::tag_editor::{TagEditor, TagsChanged};
use crate::state::AppState;
use crate::theme::Type as _;
use crate::ui::common::Button;
use crate::ui::common::{self, Hugeicon};
use aperto_core::meta::{linking, tags};
use aperto_core::model::{self, TagColor};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::{prelude::*, *};

/// Room a tag's menu needs below the pointer: the menu (195 in Electron), its 4px offset and the
/// window margin.
const MENU_HEIGHT: Pixels = px(210.);

pub struct TagManager {
    pub state: Entity<AppState>,
    /// Renames, colors, blocks and deletes. Their errors show above the tag list, beside what
    /// failed, rather than at the top of the Settings pane, which is scrolled out of view here.
    task: Entity<TaskState>,
    query: Entity<InputState>,
    blocked: Entity<TagEditor>,
    rename: Entity<InputState>,
    /// The tag whose menu is open, and whether it asks to confirm deleting.
    menu: Option<String>,
    confirming: bool,
    /// The menu opens above its row, for want of room below.
    menu_above: bool,
    /// Find tags or Re-add tags is running (`refilling` tells which).
    tagging: bool,
    refilling: bool,
    report: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl TagManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let task = cx.new(|_| TaskState::default());
        let library = &state.read(cx).snapshot.library;
        let blocked_tags = library.blocked().to_vec();
        let query = cx.new(|cx| InputState::new(window, cx));
        // Electron's `maxLength={40}`.
        let rename = cx.new(|cx| InputState::new(window, cx).validate(|name, _| name.chars().count() <= 40));
        let blocked = cx.new(|cx| TagEditor::new(blocked_tags, "Block a tag", window, cx));
        let _subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.sync(window, cx)),
            cx.observe(&task, |_, _, cx| cx.notify()),
            cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&rename, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.submit_rename(cx),
                _ => {}
            }),
            cx.subscribe(&blocked, |this, _, TagsChanged(list): &TagsChanged, cx| this.set_blocked(list.clone(), cx)),
        ];
        let mut this = Self {
            state,
            task,
            query,
            blocked,
            rename,
            menu: None,
            confirming: false,
            menu_above: false,
            tagging: false,
            refilling: false,
            report: None,
            _subscriptions,
        };
        this.sync(window, cx);
        this
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let library = &self.state.read(cx).snapshot.library;
        let blocked = library.blocked().to_vec();
        let placeholder = format!("Search {} tags", model::tag_counts(&library.games).len());
        if self.blocked.read(cx).tags != blocked {
            self.blocked.update(cx, |editor, cx| editor.set_tags(blocked, cx));
        }
        self.query.update(cx, |query, cx| query.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    fn set_blocked(&mut self, list: Vec<String>, cx: &mut Context<Self>) {
        widgets::run(&self.task, cx, move |core| tags::set_blocked_tags(core, &list), |_, _| {});
    }

    fn block(&mut self, more: Vec<String>, cx: &mut Context<Self>) {
        let mut list = self.state.read(cx).snapshot.library.blocked().to_vec();
        list.extend(more);
        self.set_blocked(list, cx);
    }

    fn open_menu(&mut self, tag: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let name = tag.clone().unwrap_or_default();
        self.rename.update(cx, |input, cx| input.set_value(name, window, cx));
        self.menu = tag;
        self.confirming = false;
        cx.notify();
    }

    /// The name the rename field holds, normalized (only its first comma-separated part, as in
    /// Electron).
    fn target(&self, cx: &App) -> String {
        model::normalize_tags(&[self.rename.read(cx).value()]).into_iter().next().unwrap_or_default()
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.menu.take() else { return };
        let to = self.target(cx);
        if !to.is_empty() && to != from {
            widgets::run(&self.task, cx, move |core| tags::rename_tag(core, &from, &to), |_, _| {});
        }
        cx.notify();
    }

    fn find_online(&mut self, refill: bool, cx: &mut Context<Self>) {
        self.tagging = true;
        self.refilling = refill;
        self.report = None;
        let job = self.state.update(cx, |state, cx| {
            state.command(cx, move |core| {
                if refill {
                    linking::refill_tags(core).map(|report| refill_report(&report))
                } else {
                    linking::auto_tag(core).map(|report| auto_tag_report(&report))
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.tagging = false;
                this.report = match result {
                    Ok(report) => Some(report),
                    Err(error) => widgets::shown_error(&error),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn tag_row(&self, index: usize, tag: &str, n: usize, color: Option<TagColor>, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let open = self.menu.as_deref() == Some(tag);
        let weak = cx.entity().downgrade();
        let menu = {
            let (tag, weak) = (tag.to_string(), weak.clone());
            Popover::new(("tag-menu", index))
                // The kit's popover clamps rather than flips, so a row near the bottom opens its
                // menu above, as Electron's does for want of room.
                .anchor(if self.menu_above { Anchor::BottomRight } else { Anchor::TopRight })
                .w(px(240.))
                .open(open)
                // Opening focuses the Tag name field, so typing a name and Return renames.
                .track_focus(&self.rename.read(cx).focus_handle(cx))
                .on_open_change({
                    let (tag, weak) = (tag.clone(), weak.clone());
                    move |open, window, cx| {
                        let tag = open.then(|| tag.clone());
                        weak.update(cx, |this, cx| this.open_menu(tag, window, cx)).ok();
                    }
                })
                .trigger(
                    Button::new(("edit-tag", index))
                        .ghost()
                        .xsmall()
                        .icon(Hugeicon::MoreHorizontal)
                        .accessibility_label(format!("Edit {tag}"))
                        .tooltip(format!("Rename, recolor, block, or delete {tag}"))
                        // Electron's open trigger is the hovered ghost fill, `muted/50`.
                        .when(open, |button| button.bg(theme.muted.opacity(0.5))),
                )
                .content(move |_, _, cx| {
                    weak.upgrade()
                        .map(|this| this.read(cx).menu_content(&weak, &tag, n, color, cx))
                        .unwrap_or_else(|| div().into_any_element())
                })
        };
        div()
            .id(("tag", index))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .px_2()
            .py_1()
            .hover(|style| style.bg(theme.accent.opacity(0.5)))
            // Where the menu will open is decided on the press, before the click opens it.
            // (in the capture phase: the trigger stops the press from bubbling).
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, _| {
                this.menu_above = event.position.y + MENU_HEIGHT > window.viewport_size().height;
            }))
            .child(common::tag_dot(color, cx).size(px(10.)))
            .child(div().flex_1().min_w_0().truncate().child(tag.to_string()))
            .child(div().type_xs().text_color(theme.muted_foreground).child(count(n, "game", "games")))
            .child(menu)
            .into_any_element()
    }

    fn menu_content(
        &self,
        weak: &WeakEntity<Self>,
        tag: &str,
        n: usize,
        color: Option<TagColor>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let target = self.target(cx);
        let library = &self.state.read(cx).snapshot.library;
        let merges = target != tag && library.games.iter().any(|game| game.tags.contains(&target));
        let helper = if merges {
            format!("Press Return to merge into “{target}”.")
        } else {
            "Press Return to rename it on every game.".into()
        };
        let colors =
            std::iter::once(None).chain(TagColor::ALL.into_iter().map(Some)).enumerate().map(|(index, option)| {
                let name = option.map_or("No color", |color| color.as_str());
                let (weak, tag) = (weak.clone(), tag.to_string());
                // Electron's `ring-2 ring-offset-2`: a 2px ring 2px outside the 24px swatch,
                // `foreground/60` when chosen and `foreground/20` on hover.
                let ring = div()
                    .absolute()
                    .top(px(-4.))
                    .left(px(-4.))
                    .size(px(32.))
                    .rounded_full()
                    .border_2()
                    .border_color(if option == color { theme.foreground.opacity(0.6) } else { theme.transparent })
                    .when(option != color, |ring| {
                        ring.group_hover("tag-color", |style| style.border_color(theme.foreground.opacity(0.2)))
                    });
                div()
                    .id(("tag-color", index))
                    .group("tag-color")
                    .relative()
                    .size_6()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(ring)
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(name).build(window, cx))
                    .child(common::tag_dot(option, cx).size_4())
                    .on_click(move |_, _, cx| {
                        let tag = tag.clone();
                        weak.update(cx, |this, cx| {
                            widgets::run(
                                &this.task,
                                cx,
                                move |core| tags::set_tag_color(core, &tag, option),
                                |_, _| {},
                            );
                        })
                        .ok();
                    })
            });
        let actions = if self.confirming {
            let (delete_weak, cancel_weak, tag) = (weak.clone(), weak.clone(), tag.to_string());
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Button::new("delete-tag-confirm")
                        .danger()
                        .small()
                        .label(format!("Delete from {}", count(n, "game", "games")))
                        .on_click(move |_, _, cx| {
                            let tag = tag.clone();
                            delete_weak
                                .update(cx, |this, cx| {
                                    this.menu = None;
                                    widgets::run(&this.task, cx, move |core| tags::delete_tag(core, &tag), |_, _| {});
                                    cx.notify();
                                })
                                .ok();
                        }),
                )
                .child(Button::new("delete-tag-cancel").ghost().small().label("Cancel").on_click(move |_, _, cx| {
                    cancel_weak
                        .update(cx, |this, cx| {
                            this.confirming = false;
                            cx.notify();
                        })
                        .ok();
                }))
        } else {
            let (block_weak, delete_weak, tag) = (weak.clone(), weak.clone(), tag.to_string());
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("block-tag")
                        .ghost()
                        .small()
                        .icon(Hugeicon::Unavailable)
                        .label("Block")
                        .tooltip("Remove it from every game and never add it again")
                        .on_click(move |_, _, cx| {
                            let tag = tag.clone();
                            block_weak
                                .update(cx, |this, cx| {
                                    this.menu = None;
                                    this.block(vec![tag], cx);
                                    cx.notify();
                                })
                                .ok();
                        }),
                )
                .child(
                    Button::new("delete-tag")
                        .ghost()
                        .small()
                        .icon(Hugeicon::Delete02)
                        .label("Delete")
                        .text_color(theme.danger_foreground)
                        .on_click(move |_, _, cx| {
                            delete_weak
                                .update(cx, |this, cx| {
                                    this.confirming = true;
                                    cx.notify();
                                })
                                .ok();
                        }),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Input::new(&self.rename).id("tag-name"))
                    .child(div().type_xs().text_color(theme.muted_foreground).child(helper)),
            )
            .child(div().flex().flex_wrap().gap(px(6.)).children(colors))
            .child(actions)
            .into_any_element()
    }
}

/// "Tagged 2 games. Added 1 banner. No clear match for A, B. Link them on their pages."
fn auto_tag_report(report: &linking::AutoTagReport) -> String {
    let parts = [
        if report.tagged.is_empty() {
            "No new games were tagged.".to_string()
        } else {
            format!("Tagged {}.", count(report.tagged.len(), "game", "games"))
        },
        if report.banners.is_empty() {
            String::new()
        } else {
            format!("Added {}.", count(report.banners.len(), "banner", "banners"))
        },
        if report.unmatched.is_empty() {
            String::new()
        } else {
            format!("No clear match for {}. Link them on their pages.", report.unmatched.join(", "))
        },
    ];
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

/// "Added 3 tags back to 2 games." (Electron always said "tags", SUSPECT.)
fn refill_report(report: &linking::RefillReport) -> String {
    let added: usize = report.refilled.iter().map(|(_, n)| n).sum();
    let mut text = if report.refilled.is_empty() {
        "Every linked game already has its pages' tags.".to_string()
    } else {
        format!("Added {} back to {}.", count(added, "tag", "tags"), count(report.refilled.len(), "game", "games"))
    };
    if !report.failed.is_empty() {
        text.push_str(&format!(" Could not read the pages of {}.", report.failed.join(", ")));
    }
    text
}

/// Electron's small text buttons under a field's control ("Re-add missing tags", "Block the 4
/// tags"): `text-xs font-medium text-foreground/80`, underlined on hover, faded while disabled.
fn text_button(
    id: &'static str,
    label: String,
    tooltip: Option<&'static str>,
    disabled: bool,
    cx: &Context<TagManager>,
    on_click: impl Fn(&mut TagManager, &mut Context<TagManager>) + 'static,
) -> Div {
    let foreground = cx.theme().foreground;
    let button = div()
        .id(id)
        .type_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(foreground.opacity(0.8))
        .child(label)
        .when_some(tooltip, |button, tooltip| {
            button.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tooltip).build(window, cx))
        })
        .map(|button| {
            if disabled {
                button.opacity(0.5)
            } else {
                button
                    .cursor_pointer()
                    .hover(move |style| style.text_color(foreground).underline())
                    .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
            }
        });
    // Its own width, not the column's.
    div().flex().child(button)
}

impl Render for TagManager {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (busy, error) = {
            let task = self.task.read(cx);
            (task.busy, task.error.clone())
        };
        let library = &self.state.read(cx).snapshot.library;
        let counts = model::tag_counts(&library.games);
        let sites = widgets::site_list(&model::available_sites(library));
        let shown_sites = model::shown_sites(library);
        let searched = widgets::site_list(&shown_sites);
        let linked_to = |game: &model::Game| !model::linked_sites(game, Some(library)).is_empty();
        // Unlinked games are looked up on the shown sites; with none shown they would only be
        // skipped (Electron still counted them, SUSPECT).
        let unlinked = library
            .games
            .iter()
            .filter(|game| if linked_to(game) { game.tags.is_empty() } else { !shown_sites.is_empty() })
            .count();
        let bannerless = library.games.iter().filter(|game| linked_to(game) && game.banner.is_none()).count();
        let linked = library.games.iter().filter(|game| linked_to(game)).count();
        let single: Vec<String> = counts.iter().filter(|(_, n)| *n == 1).map(|(tag, _)| tag.clone()).collect();

        let find_label = if unlinked > 0 {
            format!("Find tags for {}", count(unlinked, "game", "games"))
        } else if bannerless > 0 {
            format!("Find banners for {}", count(bannerless, "game", "games"))
        } else if shown_sites.is_empty() && library.games.iter().any(|game| !linked_to(game)) {
            // The unlinked games are not counted, as there is nowhere to look them up.
            "No link sites ticked".into()
        } else {
            "Every game is linked".into()
        };
        // Electron named every available site while either ran (SUSPECT): Find tags searches the
        // shown ones and Re-add reads linked pages.
        let find_hint = if self.tagging && self.refilling {
            format!("Reading the pages of {}…", count(linked, "linked game", "linked games"))
        } else if self.tagging {
            format!("Looking up games on {searched}…")
        } else if let Some(report) = &self.report {
            report.clone()
        } else if shown_sites.is_empty() {
            "Adds tags and banners from the pages games are linked to. Tick a site under Links to look up the others."
                .into()
        } else {
            format!(
                "Looks up games not yet linked on {searched} and adds their tags where the title matches exactly, and gives games without a banner the store's. Games without a clear match can be linked on their pages."
            )
        };
        let find = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div().flex().child(
                    Button::new("find-tags")
                        .outline()
                        .icon(Hugeicon::Sparkles)
                        .loading(self.tagging)
                        .label(find_label)
                        .disabled(self.tagging || (unlinked == 0 && bannerless == 0))
                        .on_click(cx.listener(|this, _, _, cx| this.find_online(false, cx))),
                ),
            )
            .when(linked > 0, |column| {
                let label =
                    format!("Re-add missing tags from the pages of {}", count(linked, "linked game", "linked games"));
                let tooltip = Some("Tags you removed by hand come back too, unless they are blocked.");
                column.child(text_button("refill-tags", label, tooltip, self.tagging, cx, |this, cx| {
                    this.find_online(true, cx)
                }))
            });

        let blocked =
            div().flex().flex_col().gap(px(6.)).child(self.blocked.clone()).when(!single.is_empty(), |column| {
                let label = format!("Block the {} only one game has", count(single.len(), "tag", "tags"));
                column.child(text_button("block-single", label, None, busy, cx, move |this, cx| {
                    this.block(single.clone(), cx)
                }))
            });

        let query = self.query.read(cx).value().trim().to_lowercase();
        let rows: Vec<AnyElement> = counts
            .iter()
            .enumerate()
            .filter(|(_, (tag, _))| tag.contains(&query))
            .map(|(index, (tag, n))| self.tag_row(index, tag, *n, library.tag_color(tag), cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            div().px_2().py_1().text_color(theme.muted_foreground).child(if counts.is_empty() {
                "No tags yet."
            } else {
                "No tags match."
            })
        });
        let list = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .children(widgets::error_alert("tags-error", &error, cx))
            .child(
                Input::new(&self.query)
                    .id("search-tags")
                    .prefix(Icon::new(Hugeicon::Search01).text_color(theme.muted_foreground)),
            )
            .child(div().id("tag-list").mx(px(-8.)).max_h(px(288.)).overflow_y_scroll().children(rows).children(empty));

        div()
            .flex()
            .flex_col()
            .child(field("Find online", find, Some(hint(find_hint)), cx))
            .child(div().border_t_1().border_color(theme.border).child(field(
                "Blocked",
                blocked,
                Some(hint(format!("Removed from every game and never added again, by hand or from {sites}."))),
                cx,
            )))
            .child(div().border_t_1().border_color(theme.border).child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::{auto_tag_report, refill_report};
    use aperto_core::meta::linking;

    #[test]
    fn reports_say_one_tag_and_one_game() {
        let report = linking::RefillReport { refilled: vec![("Ember".into(), 1)], failed: vec!["Moon".into()] };
        assert_eq!(refill_report(&report), "Added 1 tag back to 1 game. Could not read the pages of Moon.");
        let report = linking::AutoTagReport {
            tagged: vec![],
            unmatched: vec!["A".into(), "B".into()],
            banners: vec!["C".into()],
        };
        assert_eq!(
            auto_tag_report(&report),
            "No new games were tagged. Added 1 banner. No clear match for A, B. Link them on their pages."
        );
    }
}
