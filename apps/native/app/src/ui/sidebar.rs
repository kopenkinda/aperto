//! Sidebar: search, tag filter, sort and filter, and the game list (spec: ui-main.md §3).
//! Owner: ui-main.
//!
//! Archived entries (Press) sit in their own group after the games. Selecting one stores
//! `archive:<path>` in `AppState::selected`, so a game and an archive are never both selected.

use super::common;
use super::game_page::{DeleteMode, GamePage, playable};
use crate::state::AppState;
use crate::theme::{Type as _, palette, tokens};
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::launch::Via;
use aperto_core::model::{self, Filters, Kind, Sort, SortOrder, Status};
use aperto_core::scan::archives::ArchivedEntry;
use aperto_core::{Aperto, Snapshot};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, VirtualListScrollHandle, WindowExt as _, v_virtual_list,
};
use gpui_kit::{prelude::*, *};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

actions!(sidebar, [PlaySelected]);

/// `AppState::selected` value of an archived entry.
pub const ARCHIVE_PREFIX: &str = "archive:";

/// The selected archived entry, if the selection is one that still exists.
pub fn selected_archive(state: &AppState) -> Option<&ArchivedEntry> {
    let path = state.selected.as_deref()?.strip_prefix(ARCHIVE_PREFIX)?;
    state.snapshot.archives.iter().find(|entry| entry.path.as_os_str() == path)
}

/// The archive's selection value.
pub fn archive_selection(entry: &ArchivedEntry) -> String {
    format!("{ARCHIVE_PREFIX}{}", entry.path.display())
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// A section's heading; clicking it folds the section. `key` is what
    /// [`AppState::collapsed`] keeps; `collection` is set for a collection's heading.
    Heading {
        label: SharedString,
        count: usize,
        first: bool,
        key: SharedString,
        collapsed: bool,
        collection: bool,
        drop_into: Option<SharedString>,
    },
    /// `index` into the snapshot's games; `position` among the game rows (the row id).
    /// `drop_into`: the section a game dropped on this row joins (see [`Sidebar::drop_game`]).
    Game { index: usize, position: usize, drop_into: Option<SharedString> },
    /// Index into the snapshot's archives.
    Archive(usize),
}

impl Row {
    fn height(&self) -> Pixels {
        match self {
            Row::Heading { first: true, .. } => px(20.),
            Row::Heading { .. } => px(28.),
            _ => px(36.),
        }
    }
}

/// Everything the rows and the folder-size key are built from. The library changes only with
/// the store's revision and with private games hidden or shown; running, missing and archives
/// change without it. The selection is left out, so clicking a row does not rebuild the list.
#[derive(PartialEq)]
struct RowsKey {
    loaded: bool,
    revision: u64,
    private_hidden: bool,
    running: Vec<String>,
    missing: Vec<String>,
    archives: Vec<PathBuf>,
    search: String,
    filters: Filters,
    sort: Sort,
    collapsed: Vec<String>,
}

impl RowsKey {
    fn of(state: &AppState) -> Self {
        let snapshot = &state.snapshot;
        Self {
            loaded: state.loaded,
            revision: snapshot.revision,
            private_hidden: snapshot.private_hidden,
            running: snapshot.running.clone(),
            missing: snapshot.missing.clone(),
            archives: snapshot.archives.iter().map(|entry| entry.path.clone()).collect(),
            search: state.search.clone(),
            filters: state.filters.clone(),
            sort: state.sort,
            collapsed: state.collapsed.clone(),
        }
    }
}

pub struct Sidebar {
    pub state: Entity<AppState>,
    page: WeakEntity<GamePage>,
    search: Entity<InputState>,
    tag_query: Entity<InputState>,
    focus: FocusHandle,
    scroll: VirtualListScrollHandle,
    rows: Rc<Vec<Row>>,
    rows_key: Option<RowsKey>,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// Games listed after search and filters.
    listed: usize,
    /// The sidebar task's state (Electron `useTask`); its error shows as a toast.
    pub busy: bool,
    pub error: Option<String>,
    archive_sizes: HashMap<PathBuf, u64>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(page: WeakEntity<GamePage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let tag_query = cx.new(|cx| InputState::new(window, cx).placeholder("Search tags"));
        let _subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.refresh(window, cx)),
            cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    let text = input.read(cx).value().to_string();
                    this.state.update(cx, |state, cx| {
                        state.search = text;
                        cx.notify();
                    });
                }
            }),
            cx.subscribe(&tag_query, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            state,
            page,
            search,
            tag_query,
            focus: cx.focus_handle(),
            scroll: VirtualListScrollHandle::new(),
            rows: Rc::default(),
            rows_key: None,
            sizes: Rc::default(),
            listed: 0,
            busy: false,
            error: None,
            archive_sizes: HashMap::new(),
            _subscriptions,
        };
        this.refresh(window, cx);
        this
    }

    /// Rebuilds the rows after a change to the snapshot, search, filters or sort (not per frame,
    /// and not when only the selection changed).
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        // The search also changes from the game page (a tag click clears it).
        let search = state.search.clone();
        if self.search.read(cx).value() != search {
            self.search.update(cx, |input, cx| input.set_value(search, window, cx));
        }
        let state = self.state.read(cx);
        let key = RowsKey::of(state);
        if self.rows_key.as_ref() == Some(&key) {
            cx.notify();
            return;
        }
        self.rows_key = Some(key);
        let (rows, listed) = rows(state);
        let archives: Vec<PathBuf> = state.snapshot.archives.iter().map(|entry| entry.path.clone()).collect();
        self.sizes = Rc::new(rows.iter().map(|row| size(px(240.), row.height())).collect());
        self.rows = Rc::new(rows);
        self.listed = listed;
        self.archive_sizes.retain(|path, _| archives.contains(path));
        for path in archives {
            let size = self.archive_sizes.get(&path).copied();
            if size.is_none() {
                let size = std::fs::metadata(&path).map_or(0, |meta| meta.len());
                self.archive_sizes.insert(path, size);
            }
        }
        cx.notify();
    }

    /// Runs a sidebar task (one error string, cleared when the next starts); `done` gets the value.
    fn run<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let task = self.state.update(cx, |state, cx| state.command(cx, work));
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(value) => done(this, value, cx),
                    Err(error) if !aperto_core::error::is_cancelled(&error) => this.error = Some(error.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn act(
        &mut self,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Arc<Aperto>) -> aperto_core::Result<()> + Send + 'static,
    ) {
        self.run(cx, work, |_, (), _| {});
    }

    pub fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    fn select(&mut self, id: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.select(Some(id), cx));
    }

    /// Double-click and Return: stop a running game, else play it when it can.
    fn toggle(&mut self, id: String, via: Via, cx: &mut Context<Self>) {
        let snapshot = &self.state.read(cx).snapshot;
        let Some(game) = snapshot.game(&id) else { return };
        if snapshot.is_active(&id) {
            self.act(cx, move |core| aperto_core::launch::stop(core, &id));
        } else if playable(game, snapshot) {
            self.act(cx, move |core| aperto_core::launch::launch(core, &id, via));
        }
    }

    pub fn scan(&mut self, cx: &mut Context<Self>) {
        self.act(cx, |core| aperto_core::scan::scan_games_folder(core, true).map(drop));
    }

    /// "Choose folder": the games folder, then a requested scan.
    pub fn choose_games_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.act(cx, move |core| {
                    aperto_core::settings::set_games_folder(core, Some(folder.to_string_lossy().into_owned()))?;
                    aperto_core::scan::scan_games_folder(core, true).map(drop)
                })
            })
            .ok();
        })
        .detach();
    }

    fn change_filters(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Filters)) {
        self.state.update(cx, |state, cx| {
            change(&mut state.filters);
            cx.notify();
        });
    }

    fn change_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        let data_dir = self.state.update(cx, |state, cx| {
            state.sort = sort;
            cx.notify();
            state.core.as_ref().map(|core| core.data_dir.clone())
        });
        if let Some(data_dir) = data_dir {
            crate::prefs::update(&data_dir, |prefs| prefs.sort = sort);
        }
    }

    /// Makes `element` take dropped games into the section `target`, lit while one is over it.
    fn drop_target<E: InteractiveElement>(&self, element: E, target: SharedString, cx: &Context<Self>) -> E {
        let lit = palette::blue_500();
        element
            .drag_over::<DraggedGame>(move |style, _, _, _| style.bg(lit.opacity(0.2)).text_color(lit))
            .on_drop(cx.listener(move |this, game: &DraggedGame, _, cx| this.drop_game(&target, game, cx)))
    }

    /// A game dropped on a section: Favorites stars it, a hand-picked collection takes it in.
    fn drop_game(&mut self, target: &str, game: &DraggedGame, cx: &mut Context<Self>) {
        let (target, id) = (target.to_string(), game.id.clone());
        self.act(cx, move |core| match target.as_str() {
            "favorites" => aperto_core::settings::set_favorite(core, &id, true),
            collection => aperto_core::settings::set_in_collection(core, collection, &id, true),
        });
    }

    /// Folds a sidebar section shut, or opens it, and remembers that.
    fn toggle_section(&mut self, key: String, cx: &mut Context<Self>) {
        let collapsed = self.state.update(cx, |state, cx| {
            if !state.collapsed.contains(&key) {
                state.collapsed.push(key);
            } else {
                state.collapsed.retain(|shut| *shut != key);
            }
            cx.notify();
            state.collapsed.clone()
        });
        if let Some(data_dir) = self.data_dir(cx) {
            crate::prefs::update(&data_dir, |prefs| prefs.collapsed = collapsed);
        }
    }

    fn data_dir(&self, cx: &App) -> Option<PathBuf> {
        self.state.read(cx).core.as_ref().map(|core| core.data_dir.clone())
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rows = self.rows.clone();
        let data_dir = self.data_dir(cx);
        let state = self.state.read(cx);
        let archive = selected_archive(state).map(|entry| entry.path.clone());
        let shown = if archive.is_some() { None } else { state.shown_game().map(|game| game.id.clone()) };
        let snapshot = &state.snapshot;
        let theme = cx.theme();
        let mut elements = Vec::with_capacity(range.len());
        for row in &rows[range] {
            elements.push(match *row {
                Row::Heading { ref label, count, first, ref key, collapsed, collection, ref drop_into } => {
                    let (toggle, menu_key, name) = (key.clone(), key.clone(), label.clone());
                    let weak = cx.entity().downgrade();
                    let heading = div()
                        .id(ElementId::Name(key.clone()))
                        .test_support()
                        .h(row.height())
                        .w_full()
                        .px_2()
                        .when(!first, |this| this.pt_2())
                        .pb_1()
                        .flex()
                        .items_end()
                        .gap_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme.foreground))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(
                            div()
                                .font_weight(FontWeight::NORMAL)
                                .font_features(common::tabular())
                                .child(count.to_string()),
                        )
                        .child(
                            common::icon(if collapsed { Hugeicon::ArrowRight01 } else { Hugeicon::ArrowDown01 }, 12.)
                                .mb(px(2.)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(toggle.to_string(), cx)))
                        .when_some(drop_into.clone(), |this, target| self.drop_target(this, target, cx));
                    if collection {
                        heading
                            .context_menu(move |menu, _, cx| {
                                super::collections::heading_menu(menu, &weak, &menu_key, &name, cx)
                            })
                            .into_any_element()
                    } else {
                        heading.into_any_element()
                    }
                }
                Row::Game { index, position, ref drop_into } => {
                    let game = &snapshot.library.games[index];
                    let selected = shown.as_deref() == Some(game.id.as_str());
                    self.game_row(game, position, selected, drop_into.clone(), snapshot, data_dir.as_deref(), cx)
                        .into_any_element()
                }
                Row::Archive(index) => {
                    let entry = &snapshot.archives[index];
                    let selected = archive.as_ref() == Some(&entry.path);
                    let size = self.archive_sizes.get(&entry.path).copied().unwrap_or(0);
                    archive_row(entry, index, selected, size, cx).into_any_element()
                }
            });
        }
        elements
    }

    fn game_row(
        &self,
        game: &model::Game,
        position: usize,
        selected: bool,
        drop_into: Option<SharedString>,
        snapshot: &Snapshot,
        data_dir: Option<&Path>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let tile_file = common::image_file(game, model::Slot::Icon, data_dir)
            .map(|file| common::thumbnail(&file, game.image(model::Slot::Icon).unwrap_or_default(), 48));
        let running = snapshot.is_running(&game.id);
        let missing = snapshot.is_missing(&game.id);
        let active = snapshot.is_active(&game.id);
        let tip: SharedString =
            format!("{}\nDouble-click to {}", game.name, if active { "stop" } else { "play" }).into();
        let id = game.id.clone();
        let weak = cx.entity().downgrade();
        div()
            .id(("game-row", position))
            .test_support()
            .h(px(36.))
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .px_2()
            .py(px(6.))
            .rounded(px(8.))
            .text_sm()
            .when(missing, |row| row.text_color(theme.muted_foreground))
            .when(selected, |row| row.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
            .hover(|style| style.bg(theme.sidebar_accent))
            .child(row_tile(game, data_dir, cx))
            .child(div().flex_1().min_w_0().truncate().child(game.name.clone()))
            .when_some(model::update_available(game).then_some(game.update.as_ref()).flatten(), |row, update| {
                let label: SharedString = format!("Update available: {}", update.latest).into();
                row.child(
                    div()
                        .id("update")
                        .child(common::icon(Hugeicon::CircleArrowUp01, 14.).text_color(palette::blue_500()))
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
                )
            })
            .when(running, |row| row.child(div().size_2().flex_shrink_0().rounded_full().bg(palette::emerald_500())))
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(cx.listener({
                let id = id.clone();
                move |this, event: &ClickEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.select(id.clone(), cx);
                    if event.click_count() == 2 {
                        this.toggle(id.clone(), Via::Steam, cx);
                    }
                }
            }))
            .when_some(drop_into, |this, target| self.drop_target(this, target, cx))
            .on_drag(
                DraggedGame { id: id.clone(), name: game.name.clone().into(), tile: tile_file },
                |game, _, _, cx| cx.new(|_| game.clone()),
            )
            .context_menu(move |menu, window, cx| game_menu(menu, &weak, &id, window, cx))
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let state = self.state.read(cx);
        let filters = state.filters.clone();
        let chips = active_filters(&filters);
        let library = &state.snapshot.library;
        let chip_elements: Vec<AnyElement> = chips
            .into_iter()
            .enumerate()
            .map(|(index, chip)| {
                let label: SharedString = format!("Remove filter: {}", chip.label).into();
                let dot = chip.tag.as_ref().map(|tag| common::tag_dot(library.tag_color(tag), cx));
                let without = chip.without;
                div()
                    .id(("filter-chip", index))
                    .h_6()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(8.))
                    .bg(theme.secondary)
                    .text_color(theme.secondary_foreground)
                    .text_xs()
                    .pl_2()
                    .pr_1()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.secondary.opacity(0.7)))
                    .children(dot)
                    .child(chip.label)
                    .child(common::icon(Hugeicon::Cancel01, 12.).text_color(theme.muted_foreground))
                    .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let without = without.clone();
                        this.change_filters(cx, move |filters| *filters = without);
                    }))
                    .into_any_element()
            })
            .collect();
        let muted = theme.muted_foreground;
        div()
            .px_3()
            .pb_3()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("search-field")
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.search)
                                    .id("search")
                                    .prefix(common::icon(Hugeicon::Search01, 16.).text_color(muted)),
                            )
                            .tooltip(|window, cx| {
                                Tooltip::new("Search names, or tags with tag:horror or tag:\"rpg maker\"")
                                    .build(window, cx)
                            }),
                    )
                    .child(self.tag_filter(&filters, cx))
                    .child(self.sort_and_filter(&filters, cx)),
            )
            .when(!chip_elements.is_empty(), |this| {
                let weak = cx.entity().downgrade();
                let save = div()
                    .id("save-filters")
                    .h_6()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(8.))
                    .px_2()
                    .text_xs()
                    .text_color(muted)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.secondary).text_color(theme.foreground))
                    .child(common::icon(Hugeicon::FolderLibrary, 12.))
                    .child("Save as collection")
                    .on_click(move |_, window, cx| {
                        super::collections::save_filters(weak.clone(), filters.clone(), window, cx)
                    });
                this.child(div().mt_2().flex().flex_wrap().gap_1().children(chip_elements).child(save))
            })
            .into_any_element()
    }

    fn tag_filter(&self, filters: &Filters, cx: &Context<Self>) -> impl IntoElement {
        let count = filters.tags.len() + filters.excluded_tags.len();
        let weak = cx.entity().downgrade();
        let query = self.tag_query.clone();
        let reset = self.tag_query.clone();
        div()
            .relative()
            .child(
                Popover::new("tag-filter")
                    .anchor(Anchor::TopLeft)
                    .p(POPOVER_PADDING)
                    .trigger(
                        Button::new("tag-filter-trigger")
                            .icon(Hugeicon::Tag01)
                            .map(|button| if count > 0 { button.secondary() } else { button.outline() })
                            .accessibility_label(if count > 0 { format!("Tags, {count} on") } else { "Tags".into() })
                            .tooltip("Filter by tags"),
                    )
                    // Opening focuses "Search tags", as Base UI focuses the first field.
                    .track_focus(&self.tag_query.read(cx).focus_handle(cx))
                    .on_open_change(move |open, window, cx| {
                        if !open {
                            reset.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                    })
                    .content(move |_, _, cx| {
                        let Some(sidebar) = weak.upgrade() else { return div().into_any_element() };
                        tag_filter_content(&sidebar, &query, cx).into_any_element()
                    }),
            )
            .when(count > 0, |this| this.child(common::badge(count, cx)))
    }

    fn sort_and_filter(&self, filters: &Filters, cx: &Context<Self>) -> impl IntoElement {
        let count = filters.count();
        let weak = cx.entity().downgrade();
        div()
            .relative()
            .child(
                Popover::new("sort-filter")
                    .anchor(Anchor::TopLeft)
                    .p(POPOVER_PADDING)
                    .trigger(
                        Button::new("sort-filter-trigger")
                            .icon(Hugeicon::FilterHorizontal)
                            .map(|button| if count > 0 { button.secondary() } else { button.outline() })
                            .accessibility_label(if count > 0 {
                                format!("Sort and filter, {count} filters on")
                            } else {
                                "Sort and filter".into()
                            })
                            .tooltip("Sort and filter"),
                    )
                    .content(move |_, _, cx| {
                        let Some(sidebar) = weak.upgrade() else { return div().into_any_element() };
                        sort_filter_content(&sidebar, cx).into_any_element()
                    }),
            )
            .when(count > 0, |this| this.child(common::badge(count, cx)))
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let sidebar = theme.sidebar;
        let border = theme.sidebar_border;
        let muted = theme.muted_foreground;
        let state = self.state.read(cx);
        let no_matches = !state.snapshot.library.games.is_empty() && self.rows.is_empty();
        let filtering = !state.filters.is_empty();
        let toolbar = self.render_toolbar(cx);
        let list =
            v_virtual_list(cx.entity(), "games", self.sizes.clone(), Self::render_rows).track_scroll(&self.scroll);
        div()
            .id("sidebar")
            .w(px(256.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(sidebar)
            .border_r_1()
            .border_color(border)
            .child(div().h_3().flex_shrink_0())
            .child(toolbar)
            .child(
                div()
                    .id("games")
                    .key_context("GameList")
                    .track_focus(&self.focus)
                    .on_action(cx.listener(|this, _: &PlaySelected, _, cx| {
                        // An archive's page is shown: `shown_game` would fall back to another game.
                        let state = this.state.read(cx);
                        if selected_archive(state).is_some() {
                            return;
                        }
                        let id = state.shown_game().map(|game| game.id.clone());
                        if let Some(id) = id {
                            this.toggle(id, Via::Steam, cx);
                        }
                    }))
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .px_2()
                    .pb_2()
                    .when(!no_matches, |this| this.child(list.size_full()).vertical_scrollbar(&self.scroll))
                    .when(no_matches, |this| {
                        this.child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py_6()
                                .text_sm()
                                .text_color(muted)
                                .child("No matches")
                                .when(filtering, |this| {
                                    this.child(
                                        Button::new("clear-filters")
                                            .outline()
                                            .xsmall()
                                            .label("Clear filters")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.change_filters(cx, |filters| *filters = Filters::default())
                                            })),
                                    )
                                }),
                        )
                    }),
            )
    }
}

/// The list rows: games (favorites first, headings when both kinds show), then archives.
fn rows(state: &AppState) -> (Vec<Row>, usize) {
    let snapshot = &state.snapshot;
    let index: HashMap<&str, usize> =
        snapshot.library.games.iter().enumerate().map(|(index, game)| (game.id.as_str(), index)).collect();
    let visible = state.visible_games();
    let collections = super::collections::sorted(&snapshot.library.collections);
    let now = model::now_ms();
    let member = |collection: &model::Collection, game: &model::Game| {
        collection.contains(game, &snapshot.running, &snapshot.missing, now)
    };
    // Steam's sections: Favorites, each collection, then the games in none of them. A game can
    // be in several. Without collections, headings show only when both kinds of game do.
    let mut sections: Vec<(SharedString, SharedString, bool, Vec<&model::Game>)> = Vec::new();
    sections.push((
        "Favorites".into(),
        "favorites".into(),
        false,
        visible.iter().copied().filter(|game| game.is_favorite()).collect(),
    ));
    for collection in &collections {
        let games = visible.iter().copied().filter(|game| member(collection, game)).collect();
        sections.push((collection.name.clone().into(), collection.id.clone().into(), true, games));
    }
    let rest: Vec<&model::Game> = visible
        .iter()
        .copied()
        .filter(|game| !game.is_favorite() && !collections.iter().any(|collection| member(collection, game)))
        .collect();
    let headings = !collections.is_empty() || (!sections[0].3.is_empty() && !rest.is_empty());
    let label = if collections.is_empty() { "Games" } else { "Uncategorized" };
    sections.push((label.into(), "games".into(), false, rest));
    // Empty collections stay in sight (so a new one shows) unless a search or filter is on.
    let narrowed = !state.search.trim().is_empty() || !state.filters.is_empty();
    let mut rows = Vec::with_capacity(visible.len() + sections.len() + 1);
    let mut position = 0;
    for (label, key, collection, games) in sections {
        if games.is_empty() && (!collection || narrowed) {
            continue;
        }
        let collapsed = headings && state.collapsed.iter().any(|shut| *shut == *key);
        // Games can be dropped into Favorites and hand-picked collections; the others decide
        // their games themselves.
        let hand_picked = collections.iter().any(|found| found.id == *key && found.filter.is_none());
        let drop_into = (headings && (key == "favorites" || hand_picked)).then(|| key.clone());
        if headings {
            let first = rows.is_empty();
            let drop_into = drop_into.clone();
            rows.push(Row::Heading { label, count: games.len(), first, key, collapsed, collection, drop_into });
        }
        if !collapsed {
            for game in games {
                rows.push(Row::Game { index: index[game.id.as_str()], position, drop_into: drop_into.clone() });
                position += 1;
            }
        }
    }
    // Archives have no tags, kind or status, so any filter hides them; the name search applies.
    let query = model::parse_search(&state.search);
    let archives: Vec<usize> = snapshot
        .archives
        .iter()
        .enumerate()
        .filter(|(_, entry)| {
            state.filters.is_empty() && query.tags.is_empty() && entry.name.to_lowercase().contains(&query.name)
        })
        .map(|(index, _)| index)
        .collect();
    if !archives.is_empty() {
        let collapsed = state.collapsed.iter().any(|shut| shut == "archived");
        rows.push(Row::Heading {
            label: "Archived".into(),
            count: archives.len(),
            first: rows.is_empty(),
            key: "archived".into(),
            collapsed,
            collection: false,
            drop_into: None,
        });
        if !collapsed {
            rows.extend(archives.into_iter().map(Row::Archive));
        }
    }
    (rows, visible.len())
}

/// The 24px list icon: the artwork cropped, else the name's first letter.
pub(crate) fn row_tile(game: &model::Game, data_dir: Option<&Path>, cx: &App) -> Div {
    let theme = cx.theme();
    let tile = div()
        .size_6()
        .flex_shrink_0()
        .rounded(px(4.))
        .overflow_hidden()
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center();
    match common::image_file(game, model::Slot::Icon, data_dir) {
        Some(file) => {
            // GPUI does not clip an image to its parent's corners, so it takes them itself.
            tile.child(
                img(common::thumbnail(&file, game.image(model::Slot::Icon).unwrap_or_default(), 48))
                    .size_full()
                    .rounded(px(4.)),
            )
        }
        None => tile
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.muted_foreground)
            .child(first_letter(&game.name)),
    }
}

/// A game being dragged onto a sidebar section, and the pill that follows the pointer.
#[derive(Clone)]
pub struct DraggedGame {
    id: String,
    name: SharedString,
    tile: Option<Arc<Image>>,
}

impl Render for DraggedGame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .h_8()
            .max_w(px(240.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.))
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_sm()
            .text_color(theme.popover_foreground)
            .when_some(self.tile.clone(), |this, tile| this.child(img(tile).size_5().rounded(px(4.))))
            .child(div().truncate().child(self.name.clone()))
    }
}

pub fn first_letter(name: &str) -> String {
    name.chars().next().map(|letter| letter.to_uppercase().collect()).unwrap_or_default()
}

fn archive_row(
    entry: &ArchivedEntry,
    index: usize,
    selected: bool,
    size: u64,
    cx: &Context<Sidebar>,
) -> impl IntoElement {
    let theme = cx.theme();
    let selection = archive_selection(entry);
    div()
        .id(("archive-row", index))
        .test_support()
        .h(px(36.))
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px_2()
        .py(px(6.))
        .rounded(px(8.))
        .text_sm()
        .when(selected, |row| row.bg(theme.sidebar_accent).text_color(theme.sidebar_accent_foreground))
        .hover(|style| style.bg(theme.sidebar_accent))
        .child(
            div()
                .size_6()
                .flex_shrink_0()
                .rounded(px(4.))
                .bg(theme.muted)
                .flex()
                .items_center()
                .justify_center()
                .child(common::icon(Hugeicon::Archive, 14.).text_color(theme.muted_foreground)),
        )
        .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
        .child(
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(theme.muted_foreground)
                .font_features(common::tabular())
                .child(model::format_size(size)),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.select(selection.clone(), cx)))
}

/// The right-click menu for one game (built when it opens, from the current snapshot).
fn game_menu(
    menu: PopupMenu,
    sidebar: &WeakEntity<Sidebar>,
    id: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = sidebar.upgrade() else { return menu };
    let snapshot = &this.read(cx).state.read(cx).snapshot;
    let Some(game) = snapshot.game(id) else { return menu };
    // Running or preparing: Play would stop it (`Sidebar::toggle`), so the menu says Stop.
    let active = snapshot.is_active(id);
    let playable = playable(game, snapshot);
    let steam = model::steam_app(game).is_some();
    let favorite = game.is_favorite();
    let terminal = !snapshot.terminals.is_empty();
    let agents = model::shown_agents(&snapshot.agents, &snapshot.library);
    let root = PathBuf::from(&game.root);
    let foreground = cx.theme().popover_foreground;
    let item = |label: &'static str, icon: Icon, disabled: bool| menu_item(label, icon, None, disabled, foreground);

    let menu = menu
        .min_w(px(224.))
        .item(
            item(
                if active {
                    "Stop"
                } else if steam {
                    "Play via Steam"
                } else {
                    "Play"
                },
                common::icon(if active { Hugeicon::Stop } else { Hugeicon::Play }, 16.),
                !active && !playable,
            )
            .on_click(menu_action(sidebar, id, |this, id, _, cx| this.toggle(id, Via::Steam, cx))),
        )
        .when(steam && !active, |menu| {
            menu.item(item("Play via Aperto", common::aperto_mark(16.), !playable).on_click(menu_action(
                sidebar,
                id,
                |this, id, _, cx| this.toggle(id, Via::Aperto, cx),
            )))
        })
        .separator()
        .item(
            item(
                if favorite { "Remove from Favorites" } else { "Add to Favorites" },
                common::icon(Hugeicon::Star, 16.),
                false,
            )
            .on_click(menu_action(sidebar, id, move |this, id, _, cx| {
                this.act(cx, move |core| aperto_core::settings::set_favorite(core, &id, !favorite))
            })),
        );
    let mut menu = super::collections::add_to_menu(menu, sidebar, id, window, cx)
        .item(
            item("Show in Finder", common::icon(Hugeicon::FolderOpen, 16.), false)
                .on_click(move |_, _, cx| cx.reveal_path(&root)),
        )
        .when(terminal, |menu| {
            menu.item(item("Open in Terminal", common::icon(Hugeicon::ComputerTerminal01, 16.), false).on_click(
                menu_action(sidebar, id, |this, id, _, cx| {
                    this.act(cx, move |core| aperto_core::launch::terminals::open_terminal(core, &id))
                }),
            ))
        });
    if !agents.is_empty() {
        let sidebar = sidebar.clone();
        let id = id.to_string();
        // The submenu row's label is text only, so the icon carries the label's 4px of extra gap.
        menu = menu.submenu_with_icon(
            Some(menu_icon(common::icon(Hugeicon::AiProgramming, 16.)).mr_1()),
            "Open coding agent",
            window,
            cx,
            move |mut menu, _, _| {
                for agent in &agents {
                    let (sidebar, id, agent_id, name) =
                        (sidebar.clone(), id.clone(), agent.id.clone(), agent.name.clone());
                    let row = agent.id.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .h(MENU_ROW)
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(common::agent_logo(&row, 16.))
                                .child(name.clone())
                        })
                        .accessibility_label(agent.name.clone())
                        .on_click(move |_, _, cx| {
                            let (id, agent) = (id.clone(), agent_id.clone());
                            sidebar
                                .update(cx, |this, cx| {
                                    this.act(cx, move |core| {
                                        aperto_core::launch::agents::open_agent(core, &id, &agent, None)
                                    })
                                })
                                .ok();
                        }),
                    );
                }
                menu
            },
        );
    }
    menu.separator()
        .item(item("Check for Updates", common::icon(Hugeicon::Refresh, 16.), false).on_click(menu_action(
            sidebar,
            id,
            |this, id, window, cx| this.check_updates(id, window, cx),
        )))
        .item(item("Create Shortcut", common::icon(Hugeicon::DashboardSquareAdd, 16.), false).on_click(menu_action(
            sidebar,
            id,
            |this, id, _, cx| {
                this.run(
                    cx,
                    move |core| aperto_core::launch::shortcuts::create_shortcut(core, &id),
                    |_, path, cx| cx.reveal_path(&path),
                )
            },
        )))
        .item(item("Copy Link", common::icon(Hugeicon::Link01, 16.), false).on_click({
            let link = aperto_core::launch::shortcuts::play_link(id);
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(link.clone()))
        }))
        .separator()
        .item(item("Remove from Library…", common::icon(Hugeicon::Cancel01, 16.), active).on_click(menu_action(
            sidebar,
            id,
            |this, id, window, cx| this.request_delete(id, DeleteMode::Remove, window, cx),
        )))
        .item(
            menu_item(
                if steam { "Uninstall in Steam…" } else { "Delete from Disk…" },
                common::icon(Hugeicon::Delete02, 16.),
                Some(tokens::destructive()),
                active,
                foreground,
            )
            .on_click(menu_action(sidebar, id, |this, id, window, cx| {
                this.request_delete(id, DeleteMode::Trash, window, cx)
            })),
        )
}

/// Electron's popover padding (`p-2.5`; the kit's is 12) and the filter popovers' `w-64`.
const POPOVER_PADDING: Pixels = px(10.);
const POPOVER_WIDTH: Pixels = px(256.);

/// A context-menu row's height: Electron's rows are 32 apart (py 6 around 20px lines), and the
/// kit adds 2px between items.
const MENU_ROW: Pixels = px(30.);

/// A context-menu icon, 16px; its margins make the row [`MENU_ROW`] tall.
fn menu_icon(icon: Icon) -> Icon {
    icon.my((MENU_ROW - px(16.)) / 2.)
}

/// One context-menu row as Electron draws it: 16px icon, 8px to the label, 50% when disabled,
/// in `tone` (`--destructive`) or `foreground`. Drawn here rather than by the kit's item, whose
/// height is fixed.
fn menu_item(label: &'static str, icon: Icon, tone: Option<Hsla>, disabled: bool, foreground: Hsla) -> PopupMenuItem {
    let color = tone.unwrap_or(foreground);
    let color = if disabled { color.opacity(0.5) } else { color };
    // The kit's icon slot is 4px from the label; Electron's gap is 8.
    PopupMenuItem::element(move |_, _| div().pl_1().text_color(color).child(label))
        .icon(menu_icon(icon).text_color(color))
        .accessibility_label(label)
        .disabled(disabled)
}

/// A menu item's click handler that runs `work` on the sidebar for the game `id`.
fn menu_action(
    sidebar: &WeakEntity<Sidebar>,
    id: &str,
    work: impl Fn(&mut Sidebar, String, &mut Window, &mut Context<Sidebar>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let (sidebar, id) = (sidebar.clone(), id.to_string());
    move |_, window, cx| {
        sidebar.update(cx, |this, cx| work(this, id.clone(), window, cx)).ok();
    }
}

impl Sidebar {
    /// "Check for Updates": asks the game's linked sites now and says what they answered (the
    /// status bar shows the check while it runs).
    fn check_updates(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.state.read(cx).snapshot.game(&id).map(|game| game.name.clone()) else { return };
        let handle = window.window_handle();
        self.run(
            cx,
            move |core| {
                let update = aperto_core::meta::updates::check_game(core, &id)?;
                Ok((update, core.game(&id).is_ok_and(|game| model::update_available(&game))))
            },
            move |_, (update, available), cx| {
                let note = match update {
                    Some(update) if available => {
                        format!(
                            "{name} {} is out; this copy is {}.",
                            update.latest,
                            update.installed.unwrap_or_default()
                        )
                    }
                    Some(update) if update.installed.is_some() => format!("{name} is up to date."),
                    Some(update) => format!("{name} {} is the latest; this copy's version is unknown.", update.latest),
                    None => format!("No version found for {name}. Aperto checks games linked to F95zone or itch.io."),
                };
                handle.update(cx, |_, window, cx| window.push_notification(note, cx)).ok();
            },
        );
    }

    /// "Remove from Library…" / "Delete from Disk…": select the game; its page confirms.
    fn request_delete(&mut self, id: String, mode: DeleteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.select(id.clone(), cx);
        self.page.update(cx, |page, cx| page.request_delete(id, mode, window, cx)).ok();
    }
}

struct FilterChip {
    label: String,
    tag: Option<String>,
    without: Filters,
}

/// Active filters as removable chips: included tags, excluded tags, types, statuses.
fn active_filters(filters: &Filters) -> Vec<FilterChip> {
    let mut chips = Vec::new();
    for tag in &filters.tags {
        let mut without = filters.clone();
        without.tags.retain(|item| item != tag);
        chips.push(FilterChip { label: tag.clone(), tag: Some(tag.clone()), without });
    }
    for tag in &filters.excluded_tags {
        let mut without = filters.clone();
        without.excluded_tags.retain(|item| item != tag);
        chips.push(FilterChip { label: format!("not {tag}"), tag: Some(tag.clone()), without });
    }
    for kind in &filters.kinds {
        let mut without = filters.clone();
        without.kinds.retain(|item| item != kind);
        chips.push(FilterChip { label: kind.label().into(), tag: None, without });
    }
    for status in &filters.statuses {
        let mut without = filters.clone();
        without.statuses.retain(|item| item != status);
        chips.push(FilterChip { label: status.label().into(), tag: None, without });
    }
    chips
}

/// A tag row's 16px state box (a bordered span in Electron): empty, ticked (primary), or minus
/// (destructive).
fn state_box(state: Option<bool>, cx: &App) -> Div {
    let theme = cx.theme();
    let base = div().size_4().flex_shrink_0().rounded(px(4.)).border_1().flex().items_center().justify_center();
    match state {
        Some(true) => base
            .bg(theme.primary)
            .border_color(theme.primary)
            .child(common::icon(Hugeicon::Tick02, 12.).text_color(theme.primary_foreground)),
        Some(false) => base
            .bg(tokens::destructive())
            .border_color(tokens::destructive())
            .child(common::icon(Hugeicon::MinusSign, 12.).text_color(theme.foreground)),
        None => base.border_color(theme.border),
    }
}

/// Electron's `Checkbox`: 16px, `input` border on `input/30`; checked is primary with a 14px tick.
fn checkbox(checked: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let base = div().size_4().flex_shrink_0().rounded(px(4.)).border_1().flex().items_center().justify_center();
    if checked {
        base.bg(theme.primary)
            .border_color(theme.primary)
            .child(common::icon(Hugeicon::Tick02, 14.).text_color(theme.primary_foreground))
    } else {
        base.border_color(tokens::input()).bg(tokens::input().opacity(0.3))
    }
}

fn tag_filter_content(sidebar: &Entity<Sidebar>, query: &Entity<InputState>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let state = sidebar.read(cx).state.read(cx);
    let filters = state.filters.clone();
    let library = &state.snapshot.library;
    let mut tags = model::tag_counts(&library.games);
    // A chosen tag stays listed after its last game loses it, so it can still be turned off.
    for tag in filters.tags.iter().chain(&filters.excluded_tags) {
        if !tags.iter().any(|(name, _)| name == tag) {
            tags.push((tag.clone(), 0));
        }
    }
    let text = query.read(cx).value().trim().to_lowercase();
    let shown: Vec<&(String, usize)> = tags.iter().filter(|(tag, _)| tag.contains(&text)).collect();
    let count = filters.tags.len() + filters.excluded_tags.len();
    let rows: Vec<AnyElement> = shown
        .iter()
        .enumerate()
        .map(|(index, (tag, uses))| {
            let state = if filters.tags.contains(tag) {
                Some(true)
            } else if filters.excluded_tags.contains(tag) {
                Some(false)
            } else {
                None
            };
            let label = format!(
                "{tag}: {}",
                match state {
                    Some(true) => "only games with it",
                    Some(false) => "hiding games with it",
                    None => "not filtered",
                }
            );
            let weak = sidebar.downgrade();
            let tag_name = tag.clone();
            div()
                .id(("tag-filter-row", index))
                .test_support()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(8.))
                .px_1()
                .py_1()
                .hover(|style| style.bg(theme.accent))
                .child(state_box(state, cx))
                .child(common::tag_dot(library.tag_color(tag), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(state == Some(false), |this| this.text_color(theme.muted_foreground).line_through())
                        .child(tag.clone()),
                )
                .child(div().type_xs().text_color(theme.muted_foreground).child(uses.to_string()))
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .on_click(move |_, _, cx| {
                    let tag = tag_name.clone();
                    weak.update(cx, |this, cx| this.change_filters(cx, move |filters| cycle_tag(filters, &tag))).ok();
                })
                .into_any_element()
        })
        .collect();
    let empty = if tags.is_empty() { "No tags yet. Add them on a game's page." } else { "No tags match." };
    let weak = sidebar.downgrade();
    div()
        .w(POPOVER_WIDTH - POPOVER_PADDING * 2.)
        .flex()
        .flex_col()
        .gap_2()
        .child(Input::new(query).prefix(common::icon(Hugeicon::Search01, 16.).text_color(theme.muted_foreground)))
        .child(
            div()
                .type_xs()
                .text_color(theme.muted_foreground)
                .child("Click once to show only games with a tag, again to hide them."),
        )
        .child(
            div()
                .id("tag-filter-list")
                .max_h(px(320.))
                .overflow_y_scroll()
                .mx(px(-4.))
                .when(rows.is_empty(), |this| {
                    this.child(div().px_1().py_1().type_xs().text_color(theme.muted_foreground).child(empty))
                })
                .children(rows),
        )
        .when(count > 0, |this| {
            this.child(Button::new("clear-tag-filters").ghost().small().label("Clear tag filters").on_click(
                move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        this.change_filters(cx, |filters| {
                            filters.tags.clear();
                            filters.excluded_tags.clear();
                        })
                    })
                    .ok();
                },
            ))
        })
}

/// None, then only games with it, then hiding games with it, then none again.
fn cycle_tag(filters: &mut Filters, tag: &str) {
    let included = filters.tags.iter().any(|item| item == tag);
    let excluded = filters.excluded_tags.iter().any(|item| item == tag);
    filters.tags.retain(|item| item != tag);
    filters.excluded_tags.retain(|item| item != tag);
    if included {
        filters.excluded_tags.push(tag.to_string());
    } else if !excluded {
        filters.tags.push(tag.to_string());
    }
}

fn sort_filter_content(sidebar: &Entity<Sidebar>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let state = sidebar.read(cx).state.read(cx);
    let (filters, sort) = (state.filters.clone(), state.sort);
    let section = |title: &'static str| {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().type_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(title))
    };
    let row = |id: (&'static str, usize)| {
        div()
            .id(id)
            .test_support()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(8.))
            .px_1()
            .py_1()
            .hover(|style| style.bg(theme.accent))
    };
    let orders = SortOrder::ALL.into_iter().enumerate().map(|(index, order)| {
        let current = sort.order == order;
        let weak = sidebar.downgrade();
        let (forward, backward) = order.directions();
        row(("sort-order", index))
            .child(
                common::icon(Hugeicon::Tick02, 16.).text_color(theme.primary).when(!current, |icon| icon.invisible()),
            )
            .child(div().flex_1().child(order.label()))
            .when(current, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .type_xs()
                        .text_color(theme.muted_foreground)
                        .child(if sort.reversed { backward } else { forward })
                        .child(common::icon(Hugeicon::ArrowUpDown, 12.)),
                )
                .tooltip(|window, cx| Tooltip::new("Click again to reverse").build(window, cx))
            })
            // Choosing the current order again reverses it; another order starts in its default direction.
            .on_click(move |_, _, cx| {
                weak.update(cx, |this, cx| this.change_sort(Sort { order, reversed: current && !sort.reversed }, cx))
                    .ok();
            })
    });
    let kinds = Kind::FILTER_ORDER.into_iter().enumerate().map(|(index, kind)| {
        let weak = sidebar.downgrade();
        row(("kind-filter", index))
            .child(checkbox(filters.kinds.contains(&kind), cx))
            .child(div().flex_1().min_w_0().truncate().child(kind.label()))
            .on_click(move |_, _, cx| {
                weak.update(cx, |this, cx| this.change_filters(cx, |filters| toggle(&mut filters.kinds, kind))).ok();
            })
    });
    let statuses = Status::ALL.into_iter().enumerate().map(|(index, status)| {
        let weak = sidebar.downgrade();
        row(("status-filter", index))
            .child(checkbox(filters.statuses.contains(&status), cx))
            .child(div().flex_1().min_w_0().truncate().child(status.label()))
            .on_click(move |_, _, cx| {
                weak.update(cx, |this, cx| this.change_filters(cx, |filters| toggle(&mut filters.statuses, status)))
                    .ok();
            })
    });
    let weak = sidebar.downgrade();
    div()
        .w(POPOVER_WIDTH - POPOVER_PADDING * 2.)
        .flex()
        .flex_col()
        .gap_3()
        .child(section("Sort by").child(div().mx(px(-4.)).children(orders)))
        .child(section("Type").child(div().mx(px(-4.)).children(kinds)))
        .child(section("Status").child(div().mx(px(-4.)).children(statuses)))
        .when(filters.count() > 0, |this| {
            this.child(Button::new("clear-all-filters").ghost().small().label("Clear filters").on_click(
                move |_, _, cx| {
                    weak.update(cx, |this, cx| this.change_filters(cx, |filters| *filters = Filters::default())).ok();
                },
            ))
        })
}

fn toggle<T: PartialEq>(list: &mut Vec<T>, value: T) {
    match list.iter().position(|item| *item == value) {
        Some(index) => {
            list.remove(index);
        }
        None => list.push(value),
    }
}

/// Binds Return in the game list (once per app).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("enter", PlaySelected, Some("GameList"))]);
}
