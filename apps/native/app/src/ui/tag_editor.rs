//! TagEditor: one-line tag field with a search-or-add popover (spec: ui-main.md §4.5,
//! ui-settings.md §4). Used by the game page and the tag manager's "Blocked" field.
//! Owner: ui-main.
//!
//! The field shows the chips that fit and a count of the rest; the popover lists the tags at
//! open time first (so ticking does not move rows), then the field's tags, then library tags by
//! use. Enter toggles the highlighted tag (an existing one when it matches, so near-duplicates
//! are easy to avoid); a comma adds the text exactly as typed.

use super::common;
use crate::state::AppState;
use crate::theme;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::model::{self, Library};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::popover::Popover;
use gpui_kit::{prelude::*, *};
use std::cell::Cell;
use std::rc::Rc;

/// Emitted with the new tag list whenever the user adds or removes a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagsChanged(pub Vec<String>);

pub struct TagEditor {
    pub tags: Vec<String>,
    pub placeholder: SharedString,
    state: Entity<AppState>,
    query: Entity<InputState>,
    open: bool,
    /// The tags when the list opened.
    pinned: Vec<String>,
    /// Highlighted option; `None` makes Enter add the typed text as it is.
    active: Option<usize>,
    /// The field's width in the last frame, to fit the chips.
    width: Rc<Cell<Pixels>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TagsChanged> for TagEditor {}

impl TagEditor {
    pub fn new(
        tags: Vec<String>,
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = AppState::global(cx);
        let query = cx.new(|cx| InputState::new(window, cx));
        let _subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&query, window, |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    let text = input.read(cx).value().to_string();
                    this.typed(text, window, cx);
                }
            }),
        ];
        Self {
            tags,
            placeholder: placeholder.into(),
            state,
            query,
            open: false,
            pinned: Vec::new(),
            active: None,
            width: Rc::new(Cell::new(px(0.))),
            _subscriptions,
        }
    }

    /// Replaces the tags shown (saved tags changed elsewhere).
    pub fn set_tags(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        if self.tags != tags {
            self.tags = tags;
            cx.notify();
        }
    }

    fn draft(&self, cx: &App) -> String {
        self.query.read(cx).value().to_string()
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        self.query.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn change_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.pinned = self.tags.clone();
            let known = self.state.read(cx).snapshot.library.games.iter().any(|game| !game.tags.is_empty());
            let placeholder = if known { "Search or add a tag".into() } else { self.placeholder.clone() };
            self.query.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        }
        self.clear(window, cx);
        cx.notify();
    }

    fn typed(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        // A comma only adds, so typing "a, b" never removes "a".
        if let Some((before, after)) = text.split_once(',') {
            let tag = model::normalize_tags(&[before]).into_iter().next();
            self.clear(window, cx);
            if let Some(tag) = tag.filter(|tag| !self.tags.contains(tag)) {
                self.toggle(&tag, window, cx);
            }
            let rest = after.trim_start().to_string();
            if !rest.is_empty() {
                self.query.update(cx, |input, cx| input.set_value(rest.clone(), window, cx));
                self.typed(rest, window, cx);
            }
            return;
        }
        if text.chars().count() > 40 {
            let cut: String = text.chars().take(40).collect();
            self.query.update(cx, |input, cx| input.set_value(cut, window, cx));
        }
        self.active = (!text.trim().is_empty()).then_some(0);
        cx.notify();
    }

    fn toggle(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        let tag = model::normalize_tags(&[value]).into_iter().next();
        self.clear(window, cx);
        let Some(tag) = tag else { return };
        let next = if self.tags.contains(&tag) {
            self.tags.iter().filter(|item| **item != tag).cloned().collect()
        } else {
            model::normalize_tags(&[self.tags.clone(), vec![tag]].concat())
        };
        self.tags = next.clone();
        cx.emit(TagsChanged(next));
        cx.notify();
    }

    fn options(&self, library: &Library, cx: &App) -> (Vec<String>, bool) {
        options(&self.pinned, &self.tags, &model::tag_counts(&library.games), &self.draft(cx))
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (options, _) = self.options(&self.state.read(cx).snapshot.library, cx);
        let draft = self.draft(cx);
        let choice = self.active.and_then(|index| options.get(index).cloned()).unwrap_or(draft);
        if !choice.trim().is_empty() {
            self.toggle(&choice, window, cx);
        }
    }

    fn step(&mut self, step: isize, cx: &mut Context<Self>) {
        let (options, _) = self.options(&self.state.read(cx).snapshot.library, cx);
        if options.is_empty() {
            return;
        }
        // Options plus a "none" state, cycling.
        let states = options.len() as isize + 1;
        let current = self.active.map_or(-1, |index| index as isize);
        let next = (current + 1 + step + states) % states - 1;
        self.active = usize::try_from(next).ok();
        cx.notify();
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let library = &self.state.read(cx).snapshot.library;
        let (options, create) = self.options(library, cx);
        let last = options.len().saturating_sub(1);
        let rows: Vec<AnyElement> = options
            .iter()
            .enumerate()
            .map(|(index, tag)| {
                let new = create && index == last;
                let on = self.tags.contains(tag);
                let value = tag.clone();
                div()
                    .id(("tag-option", index))
                    .test_support()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py(px(6.))
                    .rounded(px(8.))
                    .when(self.active == Some(index), |row| row.bg(theme.accent).text_color(theme.accent_foreground))
                    .map(|row| {
                        if new {
                            row.child(common::icon(Hugeicon::PlusSign, 14.).text_color(theme.muted_foreground))
                                .child(format!("Add “{tag}”"))
                        } else {
                            row.child(common::tag_dot(library.tag_color(tag), cx))
                                .child(div().flex_1().min_w_0().truncate().child(tag.clone()))
                                .when(on, |row| {
                                    row.child(common::icon(Hugeicon::Tick02, 14.).text_color(theme.primary))
                                })
                        }
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.active != Some(index) {
                            this.active = Some(index);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle(&value, window, cx)))
                    .into_any_element()
            })
            .collect();
        div().id("tag-options").when(!rows.is_empty(), |this| {
            this.mx(px(-4.))
                .px_1()
                .pt_1()
                .max_h(px(288.))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .children(rows)
        })
    }

    /// How many trailing chips do not fit on the field's line.
    fn hidden_chips(&self, window: &Window, cx: &App) -> usize {
        let width = self.width.get();
        if width <= px(0.) || self.tags.is_empty() {
            return 0;
        }
        let chips: Vec<Pixels> = self
            .tags
            .iter()
            .map(|tag| common::text_width(tag, px(12.), FontWeight::NORMAL, window, cx) + px(16.))
            .collect();
        // The probe measures the field inside its padding, so only the chevron and its gap are
        // taken off; the "+N" count and its gap come off too when some chips are left out.
        let room = width - px(20.);
        let fits = |room: Pixels| {
            let mut used = px(0.);
            chips
                .iter()
                .take_while(|chip| {
                    used += **chip + px(4.);
                    used - px(4.) <= room
                })
                .count()
        };
        if fits(room) == chips.len() {
            return 0;
        }
        let count = |hidden: usize| common::text_width(&format!("+{hidden}"), px(12.), FontWeight::NORMAL, window, cx);
        let shown = fits(room - count(chips.len()) - px(4.));
        chips.len() - shown
    }
}

/// The popover's options for the typed `draft`, and whether the last one adds it as a new tag.
fn options(pinned: &[String], tags: &[String], known: &[(String, usize)], draft: &str) -> (Vec<String>, bool) {
    let query = model::normalize_tags(&[draft]).into_iter().next().unwrap_or_default();
    let mut all: Vec<String> = Vec::new();
    for tag in pinned.iter().chain(tags).chain(known.iter().map(|(tag, _)| tag)) {
        if !all.contains(tag) {
            all.push(tag.clone());
        }
    }
    let mut matches: Vec<String> = all.iter().filter(|tag| tag.contains(&query)).cloned().collect();
    // Tags that start with the text first, the exact one leading them.
    matches.sort_by_key(|tag| (!tag.starts_with(&query), *tag != query));
    let create = !query.is_empty() && !all.contains(&query);
    if create {
        matches.push(query);
    }
    (matches, create)
}

impl Render for TagEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let library = &self.state.read(cx).snapshot.library;
        let hidden = self.hidden_chips(window, cx);
        let shown = self.tags.len() - hidden;
        let chips: Vec<AnyElement> = self.tags[..shown]
            .iter()
            .map(|tag| {
                let (bg, fg) =
                    library.tag_color(tag).map_or((theme.secondary, theme.secondary_foreground), theme::tag_chip);
                div()
                    .h_6()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .px_2()
                    .text_xs()
                    .bg(bg)
                    .text_color(fg)
                    .child(tag.clone())
                    .into_any_element()
            })
            .collect();
        let placeholder = self.placeholder.clone();
        let empty = self.tags.is_empty();
        let muted = theme.muted_foreground;
        let ring = theme.ring;
        let weak = cx.entity().downgrade();
        let probe = common::width_probe(self.width.clone(), weak.clone());
        // Electron's field is a `PopoverTrigger`, not a `Button`: regular weight.
        let field = Button::new("tag-field")
            .outline()
            .font_weight(FontWeight::NORMAL)
            .w_full()
            .h_8()
            .pl_1()
            .pr_2()
            .when(self.open, |button| button.border_color(ring))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(probe)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .gap_1()
                            .overflow_hidden()
                            .when(empty, |row| {
                                row.child(div().px(px(6.)).text_sm().text_color(muted).child(placeholder.clone()))
                            })
                            .children(chips),
                    )
                    .when(hidden > 0, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .text_color(muted)
                                .font_features(common::tabular())
                                .child(format!("+{hidden}")),
                        )
                    })
                    .child(common::icon(Hugeicon::ArrowDown01, 16.).text_color(muted)),
            );
        let query = self.query.clone();
        let focus = query.read(cx).focus_handle(cx);
        let popup_width = self.width.get().max(px(256.));
        Popover::new("tag-editor")
            .anchor(Anchor::TopLeft)
            .trigger_style({
                let mut style = StyleRefinement::default();
                style.size.width = Some(relative(1.).into());
                style
            })
            .open(self.open)
            .track_focus(&focus)
            .on_open_change({
                let weak = weak.clone();
                move |open, window, cx| {
                    weak.update(cx, |this, cx| this.change_open(*open, window, cx)).ok();
                }
            })
            .trigger(field)
            .content(move |_, _, cx| {
                let Some(editor) = weak.upgrade() else { return div().into_any_element() };
                let list = editor.update(cx, |editor, cx| editor.render_list(cx).into_any_element());
                let (up, down, enter) = (editor.downgrade(), editor.downgrade(), editor.downgrade());
                div()
                    .w(popup_width - px(8.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .capture_action(move |_: &MoveUp, _, cx| {
                        up.update(cx, |this, cx| this.step(-1, cx)).ok();
                        cx.stop_propagation();
                    })
                    .capture_action(move |_: &MoveDown, _, cx| {
                        down.update(cx, |this, cx| this.step(1, cx)).ok();
                        cx.stop_propagation();
                    })
                    .capture_action(move |_: &Enter, window, cx| {
                        enter.update(cx, |this, cx| this.enter(window, cx)).ok();
                        cx.stop_propagation();
                    })
                    .child(
                        Input::new(&query)
                            .id("tag-query")
                            .aria_label("Search or add tags")
                            .appearance(false)
                            .h_8()
                            .px_2(),
                    )
                    .child(list)
                    .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::options;

    #[test]
    fn lists_pinned_tags_first_offers_new_text_last_and_puts_prefix_matches_first() {
        let known = [("horror".to_string(), 3), ("rpg".to_string(), 2), ("short".to_string(), 1)];
        let pinned = ["short".to_string()];
        let (all, create) = options(&pinned, &pinned, &known, "");
        assert_eq!((all, create), (vec!["short".to_string(), "horror".into(), "rpg".into()], false));
        let (found, create) = options(&[], &[], &known, "ror");
        assert_eq!((found, create), (vec!["horror".to_string(), "ror".into()], true));
        let (found, _) = options(&[], &[], &[("pixel".into(), 1), ("horror".into(), 1), ("hor".into(), 1)], "hor");
        assert_eq!(found, ["hor", "horror"]);
    }
}
