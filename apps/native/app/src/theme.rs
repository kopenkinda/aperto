//! Aperto's palette: shadcn "neutral", always dark (spec: ui-main.md §1). Owner: ui-main.
//!
//! gpui-kit theme JSON takes `#rrggbb[aa]` (not oklch), so the CSS tokens are converted here.
//! Unknown keys are silently ignored: check names against gpui-component's `theme/schema.rs`.
//! Font: the static Geist TTFs (Electron bundles Geist Variable; GPUI takes TTF/OTF only).
//!
//! Radius: `radius` 10 is `rounded-lg` (buttons, inputs, selects, popovers; the kit caps menu
//! items at 8, `rounded-md`), `radius.lg` 14 is `rounded-xl` (dialogs).
//!
//! Overlay: Electron dims behind dialogs with `bg-black/10 backdrop-blur-xs`. GPUI 0.3.15 and
//! gpui-kit have no backdrop filter (the scene has no blur primitive, a window's `Blurred`
//! appearance blurs the desktop behind the window, and native views sit behind GPUI's one Metal
//! layer, so an NSVisualEffectView cannot go between the page and the dialog). 10% black alone
//! leaves the page sharp and as bright as before; measured on the remove-dialog pair, the blur
//! brings the page's brightest text from 250 to about 148 while flat areas lose only 10%. 25%
//! black splits the difference: the page reads as dimmed behind the dialog without the banner
//! and backgrounds going dark (40% read as blacked out next to Electron).

use aperto_core::model::TagColor;
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::component::{Theme, ThemeMode, ThemeRegistry};
use gpui_kit::*;
use std::borrow::Cow;

const APERTO_THEME: &str = r##"{
  "name": "Aperto",
  "themes": [{
    "name": "Aperto Dark",
    "mode": "dark",
    "radius": 10,
    "radius.lg": 14,
    "colors": {
      "background": "#0a0a0a",
      "foreground": "#fafafa",
      "popover.background": "#171717",
      "popover.foreground": "#fafafa",
      "primary.background": "#e5e5e5",
      "primary.foreground": "#171717",
      "primary.hover.background": "#e5e5e5cc",
      "primary.active.background": "#e5e5e5cc",
      "secondary.background": "#262626",
      "secondary.foreground": "#fafafa",
      "secondary.hover.background": "#2f2f2f",
      "secondary.active.background": "#2f2f2f",
      "muted.background": "#262626",
      "muted.foreground": "#a1a1a1",
      "accent.background": "#262626",
      "accent.foreground": "#fafafa",
      "danger.background": "#ff6467",
      "danger.foreground": "#ff6467",
      "button.danger.background": "#ff646733",
      "button.danger.foreground": "#ff6467",
      "button.danger.hover.background": "#ff64674d",
      "button.danger.active.background": "#ff64674d",
      "border": "#ffffff1a",
      "input.border": "#ffffff26",
      "ring": "#737373",
      "caret": "#fafafa",
      "selection.background": "#737373",
      "link": "#e5e5e5",
      "link.hover": "#fafafa",
      "sidebar.background": "#171717",
      "sidebar.foreground": "#fafafa",
      "sidebar.primary.background": "#1447e6",
      "sidebar.primary.foreground": "#fafafa",
      "sidebar.accent.background": "#262626",
      "sidebar.accent.foreground": "#fafafa",
      "sidebar.border": "#ffffff1a",
      "list.background": "#00000000",
      "list.hover.background": "#262626",
      "list.active.background": "#262626",
      "list.active.border": "#00000000",
      "title_bar.background": "#0a0a0a",
      "title_bar.border": "#00000000",
      "switch.background": "#ffffff1f",
      "progress.bar.background": "#2b7fff",
      "chart.1": "#d4d4d4",
      "chart.2": "#737373",
      "chart.3": "#525252",
      "chart.4": "#404040",
      "chart.5": "#262626",
      "overlay": "#00000040"
    }
  }]
}"##;

/// Installs the theme. Call right after `gpui_kit::init`, before opening windows.
pub fn init(cx: &mut App) {
    ThemeRegistry::global_mut(cx).load_themes_from_str(APERTO_THEME).expect("valid theme json");
    let dark = ThemeRegistry::global(cx).themes()["Aperto Dark"].clone();
    Theme::update(cx, |theme| theme.dark_theme = dark);
    Theme::change(ThemeMode::Dark, None, cx);
    let fonts = [
        include_bytes!("../assets/fonts/Geist-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/Geist-Medium.ttf"),
        include_bytes!("../assets/fonts/Geist-SemiBold.ttf"),
    ];
    let loaded = cx.text_system().add_fonts(fonts.into_iter().map(Cow::Borrowed).collect());
    if let Err(error) = &loaded {
        log::warn!("Could not load Geist: {error:#}");
    }
    Theme::update(cx, |theme| {
        // The kit uses this as the window's rem, not the body text size. Tailwind's rem is 16px;
        // body text comes from `.text_sm()` (14px) on the window roots.
        theme.font_size = px(16.);
        theme.mono_font_family = MONO.into();
        if loaded.is_ok() {
            theme.font_family = "Geist".into();
        }
    });
    Root::register_plugin(cx, |_, _| Leading);
}

/// The window's look, after Sonora's: how much of the window stays opaque, whether macOS
/// blurs the desktop that shows through, whether the status bar stays when nothing runs, and
/// whether Discover shows its pick of the day and games show CodeWeavers' CrossOver rating.
/// Saved in `ui.json`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub opacity: f32,
    pub blur: bool,
    pub status_bar: bool,
    pub featured: bool,
    pub ratings: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { opacity: 1., blur: true, status_bar: false, featured: true, ratings: true }
    }
}

impl Global for Look {}

/// The lowest opacity offered; below it the window is too faint to work in.
pub const MIN_OPACITY: f32 = 0.2;

/// What a control painted over the glass (a hover, a selected row, a field) keeps of its fill
/// at the lowest opacity, so it still reads as a layer.
const SURFACE_FLOOR: f32 = 0.35;
/// What the lines between the window's parts keep, so the sheet's edges still show.
const EDGE_FLOOR: f32 = 0.4;

/// Applies `look` to the theme and to `window`'s background, and remembers it.
pub fn set_look(look: Look, window: &mut Window, cx: &mut App) {
    cx.set_global(look);
    // Reloads the theme's own colors, so thinning never compounds.
    Theme::change(ThemeMode::Dark, None, cx);
    let opacity = look.opacity.clamp(MIN_OPACITY, 1.);
    if opacity < 1. {
        Theme::update(cx, |theme| {
            let theme = &mut theme.colors;
            // The window is one sheet of glass: the kit's root paints the background once under
            // everything, and the chrome on it (sidebars, the tab bar) becomes the tint that made
            // it lighter, so it lets the desktop through as much as the page does. Stacking a
            // thinned copy of each fill would add up to an opaque window. Popovers and dialogs
            // cover content rather than the desktop, so they stay solid.
            let glass = theme.background;
            theme.background = veil(glass, opacity, 0.);
            theme.sidebar = tint(theme.sidebar, glass);
            theme.title_bar = tint(theme.title_bar, glass);
            theme.sidebar_border = veil(theme.sidebar_border, opacity, EDGE_FLOOR);
            for surface in [
                &mut theme.sidebar_accent,
                &mut theme.secondary,
                &mut theme.secondary_hover,
                &mut theme.secondary_active,
                &mut theme.muted,
                &mut theme.accent,
                &mut theme.list_hover,
                &mut theme.list_active,
            ] {
                *surface = veil(*surface, opacity, SURFACE_FLOOR);
            }
        });
    }
    window.set_background_appearance(match (opacity < 1., look.blur) {
        (false, _) => WindowBackgroundAppearance::Opaque,
        (true, true) => WindowBackgroundAppearance::Blurred,
        (true, false) => WindowBackgroundAppearance::Transparent,
    });
}

/// White at the strength that turns `base` into `fill` (both opaque grays), to paint over a
/// see-through `base`.
fn tint(fill: Hsla, base: Hsla) -> Hsla {
    let strength = ((fill.l - base.l) / (1. - base.l)).clamp(0., 1.);
    Hsla { h: 0., s: 0., l: 1., a: strength }
}

/// `color` for a window that keeps `opacity` of itself, keeping `floor` of it at none.
fn veil(color: Hsla, opacity: f32, floor: f32) -> Hsla {
    Hsla { a: color.a * (opacity + (1. - opacity) * floor), ..color }
}

/// Gives every window, its dialogs and popovers `text-sm`'s line height as a ratio, which children
/// inherit as Tailwind v4's unitless line heights do. GPUI's own default is 1.618, so 14px text
/// was 23px tall instead of 20. Text set with [`Type`] gets its exact Tailwind line height.
struct Leading;

impl Render for Leading {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl RootPlugin for Leading {
    fn style(&self, surface: &mut Stateful<Div>, _: &mut Window, _: &mut App) {
        surface.style().text.line_height = Some(relative(20. / 14.));
    }

    fn has_open_layers(&self, _: &App) -> bool {
        false
    }
}

/// Tailwind's type scale, size and line height together (GPUI's `text_*` set only the size). The
/// line height is a ratio, as in Tailwind v4, so a child that changes only the size keeps it.
pub trait Type: Styled + Sized {
    /// `text-xs`: 12/16.
    fn type_xs(self) -> Self {
        self.text_size(px(12.)).line_height(relative(16. / 12.))
    }

    /// `text-sm`: 14/20.
    fn type_sm(self) -> Self {
        self.text_size(px(14.)).line_height(relative(20. / 14.))
    }

    /// `text-base`: 16/24.
    fn type_base(self) -> Self {
        self.text_size(px(16.)).line_height(relative(1.5))
    }

    /// `text-lg`: 18/28.
    fn type_lg(self) -> Self {
        self.text_size(px(18.)).line_height(relative(28. / 18.))
    }

    /// `text-2xl`: 24/32.
    fn type_2xl(self) -> Self {
        self.text_size(px(24.)).line_height(relative(32. / 24.))
    }

    /// `text-3xl`: 30/36.
    fn type_3xl(self) -> Self {
        self.text_size(px(30.)).line_height(relative(1.2))
    }

    /// `text-4xl`: 36/40.
    fn type_4xl(self) -> Self {
        self.text_size(px(36.)).line_height(relative(40. / 36.))
    }
}

impl<T: Styled> Type for T {}

/// Tailwind's `font-mono` on a Mac.
pub const MONO: &str = "Menlo";

/// CSS tokens the kit theme has no slot for (dark values).
pub mod tokens {
    use gpui_kit::{Hsla, rgb, rgba};

    /// `--card`: settings cards, the action bar (at 40%).
    pub fn card() -> Hsla {
        rgb(0x171717).into()
    }

    /// `--destructive` as text and fills (the kit's `danger`).
    pub fn destructive() -> Hsla {
        rgb(0xff6467).into()
    }

    /// `--input`: white at 15%, the outline control border.
    pub fn input() -> Hsla {
        rgba(0xffffff26).into()
    }
}

/// Window background before the first paint.
pub const WINDOW_BACKGROUND: u32 = 0x0a0a0a;

/// Fixed Tailwind colors the Electron app uses outside the tokens.
pub mod palette {
    use gpui_kit::{Hsla, rgb};

    /// Update icon, download ring and bars.
    pub fn blue_500() -> Hsla {
        rgb(0x2b7fff).into()
    }

    /// Running dot.
    pub fn emerald_500() -> Hsla {
        rgb(0x00bc7d).into()
    }

    /// Favorite star, CrossOver stars.
    pub fn amber_400() -> Hsla {
        rgb(0xffb900).into()
    }
}

/// Tag dot color; `None` (uncolored) is muted at 40% (use `cx.theme().muted_foreground.opacity(0.4)`).
pub fn tag_dot(color: TagColor) -> Hsla {
    rgb(match color {
        TagColor::Red => 0xfb2c36,
        TagColor::Orange => 0xff6900,
        TagColor::Amber => 0xffb900,
        TagColor::Green => 0x00c950,
        TagColor::Teal => 0x00bba7,
        TagColor::Blue => 0x2b7fff,
        TagColor::Violet => 0x8e51ff,
        TagColor::Pink => 0xf6339a,
    })
    .into()
}

/// Tag chip (TagEditor field) background and text: the dot color at 15% (amber 20%) and its
/// 300 shade (amber 200).
pub fn tag_chip(color: TagColor) -> (Hsla, Hsla) {
    let alpha = if color == TagColor::Amber { 0.2 } else { 0.15 };
    let text = rgb(match color {
        TagColor::Red => 0xffa2a2,
        TagColor::Orange => 0xffb86a,
        TagColor::Amber => 0xfee685,
        TagColor::Green => 0x7bf1a8,
        TagColor::Teal => 0x46ecd5,
        TagColor::Blue => 0x8ec5ff,
        TagColor::Violet => 0xc4b4ff,
        TagColor::Pink => 0xfda5d5,
    });
    (tag_dot(color).opacity(alpha), text.into())
}
