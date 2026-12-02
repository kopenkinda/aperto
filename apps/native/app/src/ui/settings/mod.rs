//! The Settings window: Library, Links & tags, Accounts, Apps, Runtimes, Hooks (spec:
//! ui-settings.md §1-3). Owner: ui-settings (this folder). PLACEHOLDER: page list only.

use crate::state::AppState;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{prelude::*, *};

/// Settings pages in nav order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Library,
    Links,
    Accounts,
    Apps,
    Runtimes,
    Hooks,
}

impl Page {
    pub const ALL: [Page; 6] = [Page::Library, Page::Links, Page::Accounts, Page::Apps, Page::Runtimes, Page::Hooks];

    pub fn title(self) -> &'static str {
        match self {
            Page::Library => "Library",
            Page::Links => "Links & tags",
            Page::Accounts => "Accounts",
            Page::Apps => "Apps",
            Page::Runtimes => "Runtimes",
            Page::Hooks => "Hooks",
        }
    }
}

pub struct Settings {
    pub state: Entity<AppState>,
    pub page: Page,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    pub fn new(page: Option<Page>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let _subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self { state, page: page.unwrap_or_default(), _subscriptions }
    }

    pub fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .id("settings")
            .size_full()
            .flex()
            .bg(theme.popover)
            .text_color(theme.foreground)
            .text_sm()
            .child(
                div()
                    .w(px(192.))
                    .h_full()
                    .p_2()
                    .pt_4()
                    .bg(theme.sidebar)
                    .border_r_1()
                    .border_color(theme.sidebar_border)
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(Page::ALL.into_iter().map(|page| {
                        div()
                            .id(page.title())
                            .px_2()
                            .py(px(6.))
                            .rounded(px(8.))
                            .when(page == self.page, |item| item.bg(theme.sidebar_accent))
                            .child(page.title())
                            .on_click(cx.listener(move |this, _, _, cx| this.set_page(page, cx)))
                    })),
            )
            .child(div().flex_1().p_6().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(self.page.title())))
    }
}
