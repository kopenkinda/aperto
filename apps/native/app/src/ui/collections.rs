//! Collections in the sidebar, as in Steam: the game menu's "Add to collection", a section
//! heading's menu, "Save as collection" for the filters on, and the name dialog they share.
//! Core keeps them (`settings::*_collection`). Owner: ui-main.

use super::common::{self, Button, Hugeicon};
use super::sidebar::Sidebar;
use crate::state::AppState;
use aperto_core::model::{Collection, Filters, compare_text};
use aperto_core::settings;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{prelude::*, *};
use std::rc::Rc;

/// The library's collections by name.
pub fn sorted(collections: &[Collection]) -> Vec<&Collection> {
    let mut sorted: Vec<&Collection> = collections.iter().collect();
    sorted.sort_by(|a, b| compare_text(&a.name, &b.name));
    sorted
}

/// "Add to collection": the hand-picked collections, ticked where the game is, then "New
/// collection…". Dynamic ones fill themselves, so they are left out.
pub fn add_to_menu(
    menu: PopupMenu,
    sidebar: &WeakEntity<Sidebar>,
    game: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = sidebar.upgrade() else { return menu };
    let collections: Vec<(String, String, bool)> = sorted(&this.read(cx).state.read(cx).snapshot.library.collections)
        .into_iter()
        .filter(|collection| collection.filter.is_none())
        .map(|collection| {
            (collection.id.clone(), collection.name.clone(), collection.games.iter().any(|id| id == game))
        })
        .collect();
    let (sidebar, game) = (sidebar.clone(), game.to_string());
    menu.submenu_with_icon(
        Some(common::icon(Hugeicon::FolderLibrary, 16.).mr_1()),
        "Add to collection",
        window,
        cx,
        move |mut menu, _, _| {
            for (collection, name, member) in &collections {
                let (sidebar, collection, game, member) = (sidebar.clone(), collection.clone(), game.clone(), *member);
                menu = menu.item(PopupMenuItem::new(name.clone()).checked(member).on_click(move |_, _, cx| {
                    let (collection, game) = (collection.clone(), game.clone());
                    act(&sidebar, cx, move |core| settings::set_in_collection(core, &collection, &game, !member));
                }));
            }
            if !collections.is_empty() {
                menu = menu.separator();
            }
            let (sidebar, game) = (sidebar.clone(), game.clone());
            menu.item(PopupMenuItem::new("New collection…").on_click(move |_, window, cx| {
                let (sidebar, game) = (sidebar.clone(), game.clone());
                ask_name("New collection", "Create", "", window, cx, move |name, cx| {
                    let game = game.clone();
                    act(&sidebar, cx, move |core| settings::create_collection(core, &name, vec![game], None).map(drop));
                });
            }))
        },
    )
}

/// A collection heading's right-click menu: Rename, Private and Delete.
pub fn heading_menu(
    menu: PopupMenu,
    sidebar: &WeakEntity<Sidebar>,
    collection: &str,
    name: &str,
    cx: &App,
) -> PopupMenu {
    let target = (sidebar.clone(), collection.to_string());
    let (rename, private, delete) = (target.clone(), target.clone(), target);
    let name = name.to_string();
    let collections = &AppState::global(cx).read(cx).snapshot.library.collections;
    let is_private = collections.iter().any(|found| found.id == collection && found.private);
    menu.min_w(px(200.))
        .item(PopupMenuItem::new("Rename…").on_click(move |_, window, cx| {
            let (sidebar, collection) = rename.clone();
            ask_name("Rename collection", "Rename", &name, window, cx, move |name, cx| {
                let collection = collection.clone();
                act(&sidebar, cx, move |core| settings::rename_collection(core, &collection, &name));
            });
        }))
        .item(PopupMenuItem::new("Private").checked(is_private).on_click(move |_, _, cx| {
            let (sidebar, collection) = private.clone();
            // A collection made private stays in sight, under the tab bar's chip, rather than
            // vanishing with its games before the shortcut that brings it back is known.
            AppState::global(cx).update(cx, |state, cx| state.show_private(true, cx));
            act(&sidebar, cx, move |core| settings::set_collection_private(core, &collection, !is_private));
        }))
        .item(PopupMenuItem::new("Delete collection").on_click(move |_, _, cx| {
            let (sidebar, collection) = delete.clone();
            act(&sidebar, cx, move |core| settings::delete_collection(core, &collection));
        }))
}

/// "Save as collection": a dynamic collection of the games `filters` match.
pub fn save_filters(sidebar: WeakEntity<Sidebar>, filters: Filters, window: &mut Window, cx: &mut App) {
    ask_name("Save as collection", "Save", "", window, cx, move |name, cx| {
        let filters = filters.clone();
        act(&sidebar, cx, move |core| settings::create_collection(core, &name, Vec::new(), Some(filters)).map(drop));
    });
}

fn act(
    sidebar: &WeakEntity<Sidebar>,
    cx: &mut App,
    work: impl FnOnce(&std::sync::Arc<aperto_core::Aperto>) -> aperto_core::Result<()> + Send + 'static,
) {
    sidebar.update(cx, |sidebar, cx| sidebar.act(cx, work)).ok();
}

/// Asks for a collection's name; Return or `action` calls `done` with it.
fn ask_name(
    title: &'static str,
    action: &'static str,
    initial: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl Fn(String, &mut App) + 'static,
) {
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Collection name"));
    input.update(cx, |input, cx| input.set_value(initial.to_string(), window, cx));
    input.read(cx).focus_handle(cx).focus(window, cx);
    let submit: Rc<dyn Fn(&mut Window, &mut App)> = {
        let input = input.clone();
        Rc::new(move |window, cx| {
            let name = input.read(cx).value().trim().to_string();
            if !name.is_empty() {
                window.close_dialog(cx);
                done(name, cx);
            }
        })
    };
    let on_return = submit.clone();
    window
        .subscribe(&input, cx, move |_, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                on_return(window, cx);
            }
        })
        .detach();
    window.open_dialog(cx, move |dialog, _, cx| {
        let submit = submit.clone();
        common::dialog(dialog, title, cx).child(Input::new(&input).id("collection-name")).footer(
            common::dialog_footer(cx)
                .child(
                    Button::new("collection-cancel")
                        .outline()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("collection-save")
                        .primary()
                        .label(action)
                        .on_click(move |_, window, cx| submit(window, cx)),
                ),
        )
    });
}
