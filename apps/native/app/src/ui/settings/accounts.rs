//! One account row (spec: ui-settings.md §3), used by Settings > Accounts and by Discover for a
//! store that is not signed in. It reads only the snapshot's `AccountState`. F95zone signs in in
//! the user's browser; the row waits for it with a Cancel button.

use super::widgets::{self, TaskState, field, hint};
use crate::platform::webview;
use crate::state::AppState;
use crate::ui::common::Button;
use crate::ui::common::Hugeicon;
use aperto_core::accounts::{self, AccountState};
use aperto_core::model::{self, StoreSite};
use aperto_core::stores;
use aperto_core::task::Cancel;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::{prelude::*, *};

const ITCH_KEYS_PAGE: &str = "https://itch.io/user/settings/api-keys";
const NO_FOLDER: &str = "Choose a games folder above to download games into.";
const EXPIRED: &str = "Session expired. Sign in again.";

pub struct AccountRow {
    pub store: StoreSite,
    /// Settings names the store and offers "Your games"; Discover already shows both.
    library_button: bool,
    task: Entity<TaskState>,
    state: Entity<AppState>,
    /// itch.io's API key field.
    key: Option<Entity<InputState>>,
    /// An F95zone sign-in waiting for the browser.
    waiting: Option<Cancel>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for AccountRow {
    /// Closing Settings stops waiting for the browser.
    fn drop(&mut self) {
        if let Some(waiting) = &self.waiting {
            waiting.cancel();
        }
    }
}

impl AccountRow {
    pub fn new(store: StoreSite, library_button: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::global(cx);
        let task = cx.new(|_| TaskState::default());
        let mut subscriptions =
            vec![cx.observe(&state, |_, _, cx| cx.notify()), cx.observe(&task, |_, _, cx| cx.notify())];
        let key = (store == StoreSite::Itch).then(|| {
            let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("API key"));
            subscriptions.push(cx.subscribe_in(&key, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.itch_sign_in(window, cx),
                _ => {}
            }));
            key
        });
        Self { store, library_button, task, state, key, waiting: None, _subscriptions: subscriptions }
    }

    fn key_text(&self, cx: &App) -> String {
        self.key.as_ref().map(|key| key.read(cx).value().to_string()).unwrap_or_default()
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let store = self.store;
        if store == StoreSite::F95 {
            return self.f95_sign_in(cx);
        }
        let Some(page) = accounts::sign_in_page(store) else { return };
        let state = self.state.clone();
        let task = self.task.clone();
        task.update(cx, |task, cx| {
            task.busy = true;
            task.error = None;
            cx.notify();
        });
        cx.spawn(async move |_, cx| {
            let result = async {
                if store == StoreSite::Epic {
                    // Legendary is fetched and verified before Epic's page opens.
                    state.update(cx, |s, cx| s.command(cx, |core| stores::epic::legendary(core).map(drop))).await?;
                }
                let Some(result) = cx.update(|cx| webview::sign_in(page, cx)).await else { return Ok(()) };
                state.update(cx, |s, cx| s.command(cx, move |core| accounts::finish_sign_in(core, store, result))).await
            }
            .await;
            task.update(cx, |task, cx| {
                task.busy = false;
                task.error = result.err().and_then(|error| widgets::shown_error(&error));
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens F95zone's sign-in page in the user's browser and waits for it to come back.
    fn f95_sign_in(&mut self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let task = self.task.clone();
        let cancel = Cancel::new();
        self.waiting = Some(cancel.clone());
        task.update(cx, |task, cx| {
            task.busy = true;
            task.error = None;
            cx.notify();
        });
        cx.spawn(async move |this, cx| {
            let result = async {
                let sign_in = state.update(cx, |s, cx| s.command(cx, |_| stores::f95::begin_sign_in())).await?;
                cx.update(|cx| cx.open_url(&sign_in.url));
                state
                    .update(cx, |s, cx| s.command(cx, move |core| stores::f95::finish_sign_in(core, sign_in, &cancel)))
                    .await
            }
            .await;
            this.update(cx, |this, cx| {
                this.waiting = None;
                this.task.update(cx, |task, cx| {
                    task.busy = false;
                    task.error = result.err().and_then(|error| widgets::shown_error(&error));
                    cx.notify();
                });
            })
            .ok();
        })
        .detach();
    }

    /// "Waiting for F95zone…" and Cancel, while the browser signs in.
    fn waiting_control(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(Button::new("f95-waiting").outline().loading(true).label("Waiting for F95zone…").disabled(true))
            .child(Button::new("f95-cancel").ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                if let Some(waiting) = this.waiting.take() {
                    waiting.cancel();
                }
                cx.notify();
            })))
            .into_any_element()
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let store = self.store;
        widgets::run(&self.task, cx, move |core| accounts::sign_out(core, store), |(), _| {});
    }

    fn itch_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.key_text(cx);
        if key.trim().is_empty() || self.task.read(cx).busy {
            return;
        }
        let this = cx.entity().downgrade();
        let window = window.window_handle();
        widgets::run(
            &self.task,
            cx,
            move |core| stores::itch::sign_in(core, &key),
            move |(), cx| {
                window
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if let Some(key) = &this.key {
                                key.update(cx, |key, cx| key.set_value("", window, cx));
                            }
                        })
                        .ok();
                    })
                    .ok();
            },
        );
    }

    fn signed_in(&self, name: &str, cx: &mut Context<Self>) -> (AnyElement, Option<AnyElement>) {
        let store = self.store;
        let library = &self.state.read(cx).snapshot.library;
        let has_folder = library.games_folder.is_some();
        // A DLsite account stays listed while DLsite is hidden, so it can sign out; its games
        // list would only fail.
        let library_button = self.library_button && model::shown_stores(library).contains(&store);
        let control = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child("Signed in as ")
                    .child(div().font_weight(FontWeight::MEDIUM).child(name.to_string()))
                    .flex()
                    .test_text(format!("Signed in as {name}")),
            )
            .when(library_button, |row| {
                row.child(
                    Button::new(("your-games", store as usize))
                        .outline()
                        .icon(Hugeicon::Download04)
                        .label("Your games")
                        .on_click(move |_, _, cx| crate::window::open_discover(Some(store), cx)),
                )
            })
            .child(
                Button::new(("sign-out", store as usize))
                    .ghost()
                    .label("Sign out")
                    .disabled(self.task.read(cx).busy)
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            );
        let downloads = !matches!(store, StoreSite::Steam | StoreSite::F95);
        let copy = if downloads && !has_folder { NO_FOLDER } else { signed_in_hint(store) };
        // Electron's itch.io row dropped its error (SUSPECT); every store shows it here.
        let error = self.task.read(cx).error.clone();
        (control.into_any_element(), Some(hint(error.unwrap_or_else(|| copy.to_string()))))
    }

    fn sign_in_button(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store;
        let busy = self.task.read(cx).busy;
        div()
            .flex()
            .child(
                Button::new(("sign-in", store as usize))
                    .outline()
                    .map(|button| {
                        if busy {
                            button.loading(true)
                        } else {
                            button.child(crate::ui::common::site_logo(store.as_str(), true))
                        }
                    })
                    .label(format!("Sign in to {}", store.label()))
                    .disabled(busy || disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
            )
            .into_any_element()
    }

    fn itch_form(&self, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.task.read(cx).busy;
        let blank = self.key_text(cx).trim().is_empty();
        let Some(key) = &self.key else { return div().into_any_element() };
        let faded = !busy && (blank || disabled);
        let theme = cx.theme();
        let faded_bg = theme.primary.opacity(0.5);
        div()
            .flex()
            .gap_2()
            .child(div().flex_1().child(Input::new(key).id("itch-key").disabled(disabled)))
            .child(
                Button::new("itch-sign-in")
                    .primary()
                    .loading(busy)
                    .label("Sign in")
                    .disabled(busy || blank || disabled)
                    // GPUI fades each primitive on its own, so the dark label at 50% over the
                    // faded fill came out light gray. Electron fades the button as one layer:
                    // fade only the fill and keep the label solid.
                    .when(faded, |button| button.opacity(1.).bg(faded_bg))
                    .on_click(cx.listener(|this, _, window, cx| this.itch_sign_in(window, cx))),
            )
            .into_any_element()
    }

    /// The hint with Electron's inline link: underlined text, then a 12px `LinkSquare02` 2px
    /// after it. Text cannot hold an icon, so a 14px gap is left in the text and the icon is
    /// painted over it.
    fn itch_hint(cx: &App) -> AnyElement {
        let link = "itch.io’s API keys page";
        // Five no-break spaces leave room for the 2px gap, the 12px icon and its own space.
        let (before, gap) = ("Make a key on ", "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}");
        let text = format!(
            "{before}{link}{gap} with “Generate new API key”, then paste it here to download the games you own. It is kept on this Mac, readable only by your account."
        );
        let range = before.len()..before.len() + link.len();
        let icon_at = range.end;
        let clickable = range.start..icon_at + gap.len();
        let style = HighlightStyle {
            underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }),
            color: Some(cx.theme().muted_foreground),
            ..Default::default()
        };
        let styled = StyledText::new(text.clone()).with_highlights([(range, style)]);
        let layout = styled.layout().clone();
        let color = cx.theme().muted_foreground;
        let icon = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                let Some(at) = layout.position_for_index(icon_at) else { return };
                let size = px(12.);
                let origin = point(at.x + px(2.), at.y + (layout.line_height() - size) / 2.);
                let path = "icons/hugeicons/link-square-02.svg".into();
                let bounds = Bounds::new(origin, gpui_kit::size(size, size));
                window.paint_svg(bounds, path, None, TransformationMatrix::unit(), color, cx).ok();
            },
        )
        .absolute()
        .size_full();
        div()
            .relative()
            .child(
                InteractiveText::new("itch-keys-page", styled)
                    .on_click(vec![clickable], |_, _, cx| cx.open_url(ITCH_KEYS_PAGE))
                    .test_text(text),
            )
            .child(icon)
            .into_any_element()
    }
}

fn signed_in_hint(store: StoreSite) -> &'static str {
    match store {
        StoreSite::Steam => {
            "Installing asks Steam to install the game: Steam for Mac when the game has a Mac version, else the Steam in a CrossOver bottle. It joins the library when Steam finishes."
        }
        StoreSite::Epic => {
            "Games install through Legendary into the games folder: the Mac version when there is one, else the Windows one for CrossOver. Games that check Epic's servers at launch may not start outside Epic."
        }
        StoreSite::Gog => {
            "Games you download go into the games folder and are linked to their GOG pages. Mac installers are unpacked; Windows ones install in the default CrossOver bottle."
        }
        StoreSite::Dlsite => {
            "Games you download go into the games folder and are linked to their DLsite pages. Large works come in parts, which need 7-Zip from Homebrew to join."
        }
        StoreSite::Itch => "Games you download go into the games folder and are linked to their itch.io pages.",
        StoreSite::F95 => {
            "Aperto searches F95zone, links games by their names, and reads their details, covers and new versions with this account."
        }
    }
}

fn signed_out_hint(store: StoreSite) -> &'static str {
    match store {
        StoreSite::Steam => "Sign in on Steam's own page to install the games you own from here.",
        StoreSite::Epic => {
            "Sign in on Epic's own page to install the games you own. Aperto downloads Legendary, the open-source Epic client, to do it."
        }
        StoreSite::Gog => "Sign in on GOG's own page to download the games you own.",
        StoreSite::Dlsite => "Sign in on DLsite's own page to download the games you bought.",
        StoreSite::Itch => "",
        StoreSite::F95 => {
            "Sign in on F95zone's page in your browser to search F95zone and link games by their names. Without it, paste a game's thread link."
        }
    }
}

impl Render for AccountRow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store;
        let account = self.state.read(cx).snapshot.account(store);
        let error = self.task.read(cx).error.clone();
        let itch = store == StoreSite::Itch;
        let (control, hint_element) = match &account {
            _ if self.waiting.is_some() => {
                (self.waiting_control(cx), Some(hint("Finish signing in on F95zone's page in your browser.")))
            }
            AccountState::SignedIn { name } => self.signed_in(name, cx),
            AccountState::Checking => {
                let control = if itch { self.itch_form(true, cx) } else { self.sign_in_button(true, cx) };
                (control, Some(hint("Checking…")))
            }
            AccountState::Expired { .. } => {
                let control = if itch { self.itch_form(false, cx) } else { self.sign_in_button(false, cx) };
                (control, Some(hint(error.unwrap_or_else(|| EXPIRED.to_string()))))
            }
            AccountState::SignedOut if itch => {
                let control = self.itch_form(false, cx);
                (control, Some(error.map_or_else(|| Self::itch_hint(cx), hint)))
            }
            AccountState::SignedOut => {
                let control = self.sign_in_button(false, cx);
                (control, Some(hint(error.unwrap_or_else(|| signed_out_hint(store).to_string()))))
            }
        };
        // Discover's header already names the store.
        let row = if self.library_button {
            field(store.label(), control, hint_element, cx)
        } else {
            let hint = hint_element.map(|hint| div().text_color(cx.theme().muted_foreground).child(hint));
            div().flex().flex_col().items_start().gap_3().children(hint).child(control).into_any_element()
        };
        div().id(("account", store as usize)).child(row)
    }
}
