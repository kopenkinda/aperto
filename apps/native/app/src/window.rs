//! Opening and finding Aperto's windows. Shared; only the integrator changes it.
//!
//! Window lease (gpui-cookbook.md §3): while an event is dispatched to a window, that window's
//! handle cannot be updated. Check liveness with `cx.windows().contains(..)` and do window work
//! in `cx.defer`, as everything here does.

use crate::ui::{main_window::MainWindow, settings};
use gpui_kit::{prelude::*, *};

/// Handles of the single-instance windows.
#[derive(Default)]
pub struct Windows {
    pub main: Option<AnyWindowHandle>,
    pub settings: Option<AnyWindowHandle>,
}
impl Global for Windows {}

/// Main window: 1240x820, min 900x640, transparent title bar with traffic lights at (16, 18).
pub fn open_main(cx: &mut App) {
    if activate_existing(cx.try_global::<Windows>().and_then(|w| w.main), cx) {
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1240.), px(820.)), cx))),
        window_min_size: Some(size(px(900.), px(640.))),
        titlebar: Some(TitlebarOptions {
            title: Some("Aperto".into()),
            traffic_light_position: Some(point(px(16.), px(18.))),
            ..component::TitleBar::title_bar_options()
        }),
        ..component::TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MainWindow::new(window, cx))) {
        Ok((handle, _)) => cx.default_global::<Windows>().main = Some(handle),
        Err(error) => log::error!("Could not open the main window: {error:#}"),
    }
}

/// Opens Settings (or brings it forward), on `page` if given, else the last page shown.
pub fn open_settings(page: Option<settings::Page>, cx: &mut App) {
    let existing = cx.try_global::<Windows>().and_then(|w| w.settings).filter(|h| cx.windows().contains(h));
    if let Some(handle) = existing {
        cx.defer(move |cx| {
            handle
                .update(cx, |root, window, cx| {
                    if let (Some(page), Ok(view)) = (page, root.downcast::<base::Root>()) {
                        view.update(cx, |root, cx| {
                            if let Ok(settings) = root.view().clone().downcast::<settings::Settings>() {
                                settings.update(cx, |settings, cx| settings.set_page(page, cx));
                            }
                        });
                    }
                    window.activate_window();
                })
                .ok();
        });
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(896.), px(720.)), cx))),
        window_min_size: Some(size(px(720.), px(520.))),
        titlebar: Some(TitlebarOptions { title: Some("Settings".into()), ..Default::default() }),
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| settings::Settings::new(page, window, cx))) {
        Ok((handle, _)) => cx.default_global::<Windows>().settings = Some(handle),
        Err(error) => log::error!("Could not open Settings: {error:#}"),
    }
}

/// Runs `f` in the main window (opening it if needed), after the current dispatch.
pub fn with_main_window(cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
    open_main(cx);
    cx.defer(move |cx| {
        if let Some(handle) = cx.try_global::<Windows>().and_then(|w| w.main) {
            handle.update(cx, |_, window, cx| f(window, cx)).ok();
        }
    });
}

/// Runs `f` in the active window after the current dispatch (Cmd-W, Cmd-M).
pub fn with_active_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    if let Some(handle) = cx.active_window() {
        cx.defer(move |cx| {
            handle.update(cx, |_, window, _| f(window)).ok();
        });
    }
}

fn activate_existing(handle: Option<AnyWindowHandle>, cx: &mut App) -> bool {
    let Some(handle) = handle.filter(|h| cx.windows().contains(h)) else { return false };
    cx.defer(move |cx| {
        handle.update(cx, |_, window, _| window.activate_window()).ok();
    });
    true
}
