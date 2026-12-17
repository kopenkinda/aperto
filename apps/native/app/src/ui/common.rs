//! Small pieces both UIs use: drag strips, the settings card and field rows, alerts, logos,
//! tag dots, game images. Owner: ui-main (ui-settings asks for additions rather than editing).

use crate::theme::{self, Type as _, tokens};
use aperto_core::model::{Game, Place, PlaceApp, Slot, TagColor};
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::button::{Button as KitButton, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::select::{SelectDelegate, SelectItem, SelectState};
use gpui_kit::component::{ActiveTheme as _, Disableable, Icon, IndexPath, Selectable, Sizable, Size};
use gpui_kit::{prelude::*, *};
use std::borrow::Cow;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

/// A strip that moves the window (Electron's 48px `app-drag` regions); double-click zooms.
pub fn drag_strip(id: impl Into<ElementId>, height: Pixels) -> Stateful<Div> {
    div()
        .id(id)
        .h(height)
        .w_full()
        .flex_shrink_0()
        .on_mouse_move(|event: &MouseMoveEvent, window, _| {
            if event.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_double_click(|_, window, _| window.titlebar_double_click())
}

/// Section title + rounded card whose rows are separated by lines (Settings).
pub fn section(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().type_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(title.into()))
        .child(card(rows, cx))
}

/// The settings card alone: bordered, card/40, rows divided by lines.
pub fn card(rows: Vec<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(tokens::card().opacity(0.4))
        .children(
            rows.into_iter().enumerate().map(|(index, row)| {
                div().when(index > 0, |row| row.border_t_1().border_color(theme.border)).child(row)
            }),
        )
}

/// One setting row: 144px label column, control column with an optional hint.
pub fn field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    hint: Option<SharedString>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    div()
        .px_4()
        .py_3()
        .flex()
        .items_start()
        .gap_4()
        .child(
            div()
                .w(px(144.))
                .flex_shrink_0()
                .h(px(32.))
                .flex()
                .items_center()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(control).when_some(hint, |column, hint| {
            column.child(div().type_xs().text_color(theme.muted_foreground).child(hint))
        }))
        .into_any_element()
}

/// A setting that is only an explanation, such as what runs a game.
pub fn note(label: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let text = div().flex_1().min_w_0().child(text.into());
    field(label, div().min_h(px(32.)).flex().items_center().text_sm().text_color(muted).child(text), None, cx)
}

/// A switch field's control column keeps the 32px row height.
pub fn switch_row(switch: impl IntoElement) -> Div {
    div().min_h(px(32.)).flex().items_center().child(switch)
}

/// Electron's `Switch`: 32 x 18.4 with a 16px thumb, `primary` with a dark thumb when on, white
/// at 12% with a white thumb when off. The kit's is 36 x 20 with one thumb color.
/// `disabled:opacity-50` fades the switch as one layer over `surface`; GPUI fades each fill on its
/// own, so the faded thumb is mixed with the surface instead.
pub fn switch(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    surface: Hsla,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui_kit::base::Switch {
    let theme = cx.theme();
    let (track, thumb) = if checked {
        (theme.primary, theme.primary_foreground)
    } else {
        (tokens::input().opacity(0.8), theme.foreground)
    };
    let (track, thumb) =
        if disabled { (track.opacity(0.5), surface.blend(thumb.opacity(0.5))) } else { (track, thumb) };
    let ring = theme.ring;
    gpui_kit::base::Switch::new(id)
        .checked(checked)
        .disabled(disabled)
        .on_change(move |on, _, window, cx| on_change(&on, window, cx))
        .flex_shrink_0()
        .w(px(32.))
        .h(px(18.4))
        .flex()
        .items_center()
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .bg(track)
        .when(!disabled, |this| this.cursor_pointer())
        .focus_visible(move |style| style.border_color(ring))
        .child(div().size_4().ml(px(if checked { 14. } else { 0. })).rounded_full().bg(thumb))
}

/// shadcn Alert: bordered card box with an optional icon, title and description.
pub fn alert(
    destructive: bool,
    icon: Option<Hugeicon>,
    title: Option<&'static str>,
    description: Option<AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let color = if destructive { tokens::destructive() } else { theme.foreground };
    let body = if destructive { tokens::destructive().opacity(0.9) } else { theme.muted_foreground };
    div()
        .flex()
        .gap_x_2()
        .rounded(px(10.))
        .border_1()
        .border_color(theme.border)
        .bg(tokens::card())
        .px(px(10.))
        .py_2()
        .text_sm()
        .text_color(color)
        .when_some(icon, |this, icon| this.child(Icon::new(icon).size(px(16.)).mt(px(2.)).text_color(color)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .when_some(title, |this, title| this.child(div().font_weight(FontWeight::MEDIUM).child(title)))
                .when_some(description, |this, description| this.child(div().text_color(body).child(description))),
        )
}

/// An underlined inline text button ("Locate it", "Show details").
pub fn text_link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div().id(id).underline().cursor_pointer().child(label.into()).on_click(on_click)
}

/// The count badge on the sidebar's filter buttons.
pub fn badge(count: usize, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .absolute()
        .top(px(-4.))
        .right(px(-4.))
        .h_4()
        .min_w_4()
        .px_1()
        .rounded_full()
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .text_size(px(10.))
        .line_height(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(count.to_string())
}

/// Digits of equal width (`tabular-nums`) for counts, sizes and dates.
pub fn tabular() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> = LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".into(), 1)])));
    TNUM.clone()
}

/// Electron's `Button` (components/ui/button.tsx) on gpui-kit's: the same builder (variants from
/// [`ButtonVariants`], `.outline()`, `.icon()`, `.label()`, `.child()`, `.on_click()`, `.tooltip()`,
/// `.disabled()`, `.loading()`, any style), drawn at Electron's sizes. `.xsmall()`, `.small()`,
/// the default and `.large()` are `xs`, `sm`, `default` and `lg`:
///
/// | size    | height | x padding | gap | text   | icon | radius |
/// |---------|--------|-----------|-----|--------|------|--------|
/// | xsmall  | 24     | 8         | 4   | 12     | 12   | 8      |
/// | small   | 28     | 10        | 4   | 12.8   | 14   | 8      |
/// | default | 32     | 10        | 6   | 14     | 16   | 10     |
/// | large   | 36     | 10        | 6   | 14     | 16   | 10     |
///
/// With only an icon it is square (`icon-xs` 24, `icon-sm` 28, `icon` 32, `icon-lg` 36), and
/// `icon-sm` keeps the 16px icon; a split button's arrow half is `sm` and keeps 14. Labels are
/// `font-medium`. Disabled is the normal look at 50% opacity; an open outline or ghost trigger is
/// `muted`, as in Electron. A text size or weight set on the button replaces the default.
#[derive(IntoElement)]
pub struct Button {
    base: KitButton,
    variant: ButtonVariant,
    outline: bool,
    size: Size,
    icon: Option<Icon>,
    accessibility_label: Option<SharedString>,
    joined: Option<Side>,
    children: Vec<AnyElement>,
    disabled: bool,
    loading: bool,
    selected: bool,
    open: bool,
    style: StyleRefinement,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            base: KitButton::new(id),
            variant: ButtonVariant::default(),
            outline: false,
            size: Size::Medium,
            icon: None,
            accessibility_label: None,
            joined: None,
            children: Vec::new(),
            disabled: false,
            loading: false,
            selected: false,
            open: false,
            style: StyleRefinement::default(),
        }
    }

    pub fn outline(mut self) -> Self {
        self.outline = true;
        self
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The label, placed among `.child()` content in call order.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        let label = label.into();
        self.children.push(div().min_w_0().truncate().child(label.clone()).into_any_element());
        self.accessibility_label.get_or_insert(label);
        self
    }

    /// One half of a split button (a `div().flex()` holding both): the `Left` half loses its right
    /// corners; the `Right` half (the arrow, sized by the caller: `w_6` beside an outline button,
    /// `w_8` beside Play) loses its left corners and shares the left half's border, or for a
    /// filled button draws a `primary-foreground/15` line, as in Electron.
    pub fn joined(mut self, side: Side) -> Self {
        self.joined = Some(side);
        self
    }

    /// The name a screen reader announces when the visible content is not it (icon buttons).
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.base = self.base.on_click(handler);
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.base = self.base.tooltip(tooltip);
        self
    }

    pub fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.base = self.base.track_focus(focus_handle);
        self
    }

    /// The variant's resting colors: what a disabled button shows, faded.
    fn resting(&self, cx: &App) -> (Hsla, Hsla, Hsla) {
        let theme = cx.theme();
        let clear = theme.transparent;
        if self.outline || self.variant == ButtonVariant::Default {
            return (theme.input_background(), theme.input, theme.foreground);
        }
        match self.variant {
            ButtonVariant::Primary => (theme.primary, clear, theme.primary_foreground),
            ButtonVariant::Secondary => (theme.secondary, clear, theme.secondary_foreground),
            ButtonVariant::Danger => (theme.button_danger, clear, theme.button_danger_foreground),
            ButtonVariant::Link => (clear, clear, theme.link),
            _ => (clear, clear, theme.secondary_foreground),
        }
    }
}

impl ButtonVariants for Button {
    fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }
}

impl Sizable for Button {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = size.into();
        self
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }

    fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Button {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon_only = self.children.is_empty();
        // height, x padding, gap, text, icon, radius
        let (height, pad, gap, text, icon_size, radius) = match self.size {
            Size::XSmall => (24., 8., 4., 12., 12., 8.),
            Size::Small => (28., 10., 4., 12.8, if icon_only && self.joined.is_none() { 16. } else { 14. }, 8.),
            Size::Large => (36., 10., 6., 14., 16., 10.),
            Size::Medium | Size::Size(_) => (32., 10., 6., 14., 16., 10.),
        };
        let filled = !self.outline && matches!(self.variant, ButtonVariant::Primary | ButtonVariant::Danger);
        let divider = cx.theme().primary_foreground.opacity(0.15);
        let (bg, border, fg) = self.resting(cx);
        let muted = cx.theme().muted;
        let opened = (self.open || self.selected)
            && (self.outline || matches!(self.variant, ButtonVariant::Ghost | ButtonVariant::Default));
        let text = self.style.text.font_size.unwrap_or_else(|| px(text).into());
        // Kit sizes only for the loading spinner, which the kit draws in the icon's place.
        let spinner = match self.size {
            Size::XSmall => Size::XSmall,
            Size::Small => Size::Small,
            _ => Size::Medium,
        };
        let content = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .min_w_0()
            .gap(px(gap))
            .text_size(text)
            .when_some(self.icon.filter(|_| !self.loading), |this, icon| {
                this.child(icon.with_size(Size::Size(px(icon_size))))
            })
            .children(self.children);
        let mut button = self
            .base
            .with_variant(self.variant)
            .when(self.outline, KitButton::outline)
            .with_size(spinner)
            .loading(self.loading)
            .disabled(self.disabled)
            .selected(self.selected)
            .open(self.open)
            .when_some(self.accessibility_label, KitButton::accessibility_label)
            .rounded(px(radius))
            .h(px(height))
            .font_weight(FontWeight::MEDIUM)
            .map(|this| if icon_only { this.w(px(height)).px_0() } else { this.px(px(pad)) })
            .when(opened, |this| this.bg(muted))
            .when(self.disabled, |this| this.bg(bg).border_color(border).text_color(fg).opacity(0.5))
            .map(|this| match self.joined {
                Some(Side::Left) => this.rounded_r_none(),
                Some(Side::Right) if filled => this.rounded_l_none().px_0().border_l_1().border_color(divider),
                Some(Side::Right) => this.rounded_l_none().px_0().border_l_0(),
                _ => this,
            })
            .child(content);
        button.style().refine(&self.style);
        button
    }
}

/// One row of a popover menu (Electron's hand-made popover lists): 8px gap, `rounded-md`, px 8,
/// py 6, `accent` on hover. Children are the 16px icon or logo and the label.
pub fn menu_row(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let accent = cx.theme().accent;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.))
        .px_2()
        .py(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(accent))
}

/// A muted `text-xs` note inside a popover menu, aligned with its rows ("Open in Terminal with").
pub fn menu_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_2().py(px(6.)).type_xs().text_color(cx.theme().muted_foreground).child(text.into())
}

/// shadcn's `DialogContent`: centered, 384 wide inside its ring (the kit's border draws inside
/// the box, so it is 386), `popover` background, 16px title in medium weight. Chain `.child()`
/// for the body and `.footer(dialog_footer())`.
pub fn dialog(dialog: Dialog, title: impl Into<SharedString>, cx: &App) -> Dialog {
    dialog
        .centered()
        .w(px(386.))
        .bg(cx.theme().popover)
        .title(div().font_weight(FontWeight::MEDIUM).line_height(relative(1.)).child(title.into()))
}

/// shadcn's `DialogFooter`: the full-width bottom strip, bordered on top, `muted` at 50%,
/// buttons at the right with 8px between them.
pub fn dialog_footer(cx: &App) -> DialogFooter {
    let theme = cx.theme();
    DialogFooter::new().mx_neg_4().mb_neg_4().p_4().border_t_1().border_color(theme.border).bg(theme.muted.opacity(0.5))
}

/// Which half of a split button a [`Button`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// A Hugeicon at `size` px.
pub fn icon(name: Hugeicon, size: f32) -> Icon {
    Icon::new(name).size(px(size))
}

/// The Hugeicons the Electron app draws, written to `assets/icons/hugeicons` by
/// `scripts/hugeicons.mjs`, named as in Electron (`Cancel01` is `Cancel01Icon`).
macro_rules! hugeicons {
    ($($name:ident = $file:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Hugeicon { $($name,)* }

        /// 16px (`size-4`, Electron's size for icons in buttons, menus and inputs) until sized.
        impl From<Hugeicon> for Icon {
            fn from(icon: Hugeicon) -> Self {
                let path = match icon { $(Hugeicon::$name => concat!("icons/hugeicons/", $file, ".svg"),)* };
                Icon::default().path(path).size(px(16.))
            }
        }

        fn hugeicon_svg(file: &str) -> Option<&'static [u8]> {
            match file {
                $($file => Some(include_bytes!(concat!("../../assets/icons/hugeicons/", $file, ".svg"))),)*
                _ => None,
            }
        }
    };
}

hugeicons! {
    AiProgramming = "ai-programming",
    Alert02 = "alert-02",
    AlertCircle = "alert-circle",
    Archive = "archive",
    ArrowDown01 = "arrow-down-01",
    ArrowRight01 = "arrow-right-01",
    ArrowUp01 = "arrow-up-01",
    ArrowUp02 = "arrow-up-02",
    ArrowUpDown = "arrow-up-down",
    Cancel01 = "cancel-01",
    CancelCircle = "cancel-circle",
    CircleArrowUp01 = "circle-arrow-up-01",
    CommandLine = "command-line",
    Compass = "compass",
    Computer = "computer",
    ComputerTerminal01 = "computer-terminal-01",
    Cpu = "cpu",
    DashboardSquareAdd = "dashboard-square-add",
    Delete02 = "delete-02",
    Download04 = "download-04",
    FilterHorizontal = "filter-horizontal",
    FolderAdd = "folder-add",
    FolderLibrary = "folder-library",
    FolderOpen = "folder-open",
    Globe02 = "globe-02",
    HardDrive = "hard-drive",
    Image01 = "image-01",
    Library = "library",
    PaintBoard = "paint-board",
    Link01 = "link-01",
    LinkSquare02 = "link-square-02",
    Loading03 = "loading-03",
    MinusSign = "minus-sign",
    MoreHorizontal = "more-horizontal",
    Play = "play",
    PlayFilled = "play-filled",
    PlusSign = "plus-sign",
    Refresh = "refresh",
    Search01 = "search-01",
    Settings02 = "settings-02",
    Sparkles = "sparkles",
    Star = "star",
    StarFilled = "star-filled",
    Stop = "stop",
    StopFilled = "stop-filled",
    Tag01 = "tag-01",
    Tick02 = "tick-02",
    Unavailable = "unavailable",
    Undo02 = "undo-02",
    UserCircle = "user-circle",
    View = "view",
}

/// The Lucide icons gpui-kit's components draw (select chevron, dialog close, checkbox tick,
/// spinner...), redrawn as the Hugeicon Electron uses in the same place.
const KIT_ICONS: &[(&str, &str)] = &[
    ("check", "tick-02"),
    ("chevron-down", "arrow-down-01"),
    ("chevron-right", "arrow-right-01"),
    ("chevron-up", "arrow-up-01"),
    ("circle-x", "cancel-circle"),
    ("close", "cancel-01"),
    ("external-link", "link-square-02"),
    ("loader", "loading-03"),
    ("minus", "minus-sign"),
    ("plus", "plus-sign"),
    ("search", "search-01"),
    ("triangle-alert", "alert-02"),
];

/// The app's assets: the Hugeicons, also at the kit's Lucide paths above, then gpui-kit's
/// own icons for the rest.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let name = path.strip_prefix("icons/").and_then(|name| name.strip_suffix(".svg")).unwrap_or_default();
        let file = name
            .strip_prefix("hugeicons/")
            .or_else(|| KIT_ICONS.iter().find(|(lucide, _)| *lucide == name).map(|(_, file)| *file));
        match file.and_then(hugeicon_svg) {
            Some(svg) => Ok(Some(Cow::Borrowed(svg))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

const APERTO_MARK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="270 182 500 680"><path d="M302 792V330A66 66 0 0 1 368 264H524A66 66 0 0 1 590 330V792" fill="none" stroke="black" stroke-width="44" stroke-linecap="round" stroke-linejoin="round"/><path fill-rule="evenodd" d="M632 262C632 252 638 244 647 240L718 209C732 203 748 213 748 228V828C748 843 732 853 718 847L647 816C638 812 632 804 632 794Z M682 528a16 16 0 1 0 32 0a16 16 0 1 0 -32 0Z"/><path d="M388 446V638L520 542Z" stroke="black" stroke-width="28" stroke-linejoin="round"/></svg>"#;

/// The app glyph `size` tall, in the current text color unless colored. GPUI scales an svg to its
/// box's width, so the 500x680 glyph gets a narrower box, centered in `size` as Electron's `size-4`.
pub fn aperto_mark(size: f32) -> Icon {
    let width = size * 500. / 680.;
    Icon::default().data(APERTO_MARK.as_bytes()).size(px(size)).w(px(width)).mx(px((size - width) / 2.))
}

fn embedded(format: ImageFormat, bytes: &[u8]) -> Arc<Image> {
    Arc::new(Image::from_bytes(format, bytes.to_vec()))
}

/// A store's favicon (`Site::as_str` or `StoreSite::as_str`), 14px with 3px corners; unlinked
/// ones are faded and gray.
pub fn site_logo(site: &str, linked: bool) -> Img {
    static FAVICONS: LazyLock<[(&str, Arc<Image>); 6]> = LazyLock::new(|| {
        let png = |bytes: &[u8]| embedded(ImageFormat::Png, bytes);
        [
            ("dlsite", png(include_bytes!("../../assets/favicons/dlsite.png"))),
            ("epic", png(include_bytes!("../../assets/favicons/epic.png"))),
            ("f95", png(include_bytes!("../../assets/favicons/f95.png"))),
            ("gog", png(include_bytes!("../../assets/favicons/gog.png"))),
            ("itch", png(include_bytes!("../../assets/favicons/itch.png"))),
            ("steam", png(include_bytes!("../../assets/favicons/steam.png"))),
        ]
    });
    let image = FAVICONS.iter().find(|(name, _)| *name == site).unwrap_or(&FAVICONS[5]).1.clone();
    img(image)
        .size(px(14.))
        .flex_shrink_0()
        .rounded(px(3.))
        .object_fit(ObjectFit::Contain)
        .when(!linked, |logo| logo.opacity(0.5).grayscale(true))
}

/// A coding agent's logo (svgl dark versions), or the generic agent icon.
pub fn agent_logo(id: &str, size: f32) -> AnyElement {
    static LOGOS: LazyLock<[(&str, Arc<Image>); 8]> = LazyLock::new(|| {
        let svg = |bytes: &[u8]| embedded(ImageFormat::Svg, bytes);
        [
            ("claude", svg(include_bytes!("../../assets/logos/claude.svg"))),
            ("codex", svg(include_bytes!("../../assets/logos/codex.svg"))),
            ("copilot", svg(include_bytes!("../../assets/logos/copilot.svg"))),
            ("cursor-agent", svg(include_bytes!("../../assets/logos/cursor.svg"))),
            ("gemini", svg(include_bytes!("../../assets/logos/gemini.svg"))),
            ("opencode", svg(include_bytes!("../../assets/logos/opencode.svg"))),
            ("pi", svg(include_bytes!("../../assets/logos/pi.svg"))),
            ("qwen", svg(include_bytes!("../../assets/logos/qwen.svg"))),
        ]
    });
    match LOGOS.iter().find(|(name, _)| *name == id) {
        Some((_, logo)) => {
            img(logo.clone()).size(px(size)).flex_shrink_0().object_fit(ObjectFit::Contain).into_any_element()
        }
        None => icon(Hugeicon::AiProgramming, size).into_any_element(),
    }
}

/// A platform's logo (svgl; Apple's dark version), or a globe for games that run in a browser.
pub fn platform_logo(platform: aperto_core::stores::Platform, size: f32) -> AnyElement {
    use aperto_core::stores::Platform;
    static LOGOS: LazyLock<[Arc<Image>; 3]> = LazyLock::new(|| {
        let svg = |bytes: &[u8]| embedded(ImageFormat::Svg, bytes);
        [
            svg(include_bytes!("../../assets/logos/apple.svg")),
            svg(include_bytes!("../../assets/logos/windows.svg")),
            svg(include_bytes!("../../assets/logos/linux.svg")),
        ]
    });
    let logo = match platform {
        Platform::Mac => &LOGOS[0],
        Platform::Windows => &LOGOS[1],
        Platform::Linux => &LOGOS[2],
        Platform::Web => return icon(Hugeicon::Globe02, size).into_any_element(),
    };
    img(logo.clone()).size(px(size)).flex_shrink_0().object_fit(ObjectFit::Contain).into_any_element()
}

/// The 8px tag color dot; uncolored tags get muted at 40%.
pub fn tag_dot(color: Option<TagColor>, cx: &App) -> Div {
    let fill = color.map_or(cx.theme().muted_foreground.opacity(0.4), theme::tag_dot);
    div().size_2().flex_shrink_0().rounded_full().bg(fill)
}

/// The display file of a game's icon or banner. Inline images (a write that failed) show the
/// fallback instead.
pub fn image_file(game: &Game, slot: Slot, data_dir: Option<&Path>) -> Option<PathBuf> {
    let address = game.image(slot)?;
    aperto_core::store::image_file(address, game, data_dir?)
}

/// A blurred copy of an image (CSS `blur`), rendered small by GPUI's SVG renderer so the
/// stretched result stays smooth. `sigma` is in the 64px canvas; the image is drawn at 125%.
/// Build it once per image address, not per frame.
pub fn blurred(file: &Path, address: &str, sigma: f32) -> Arc<Image> {
    svg_image(
        64,
        address,
        &format!(
            r#"<filter id="b" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="{sigma}"/></filter><image href="{}" x="-8" y="-8" width="80" height="80" preserveAspectRatio="xMidYMid slice" filter="url(#b)"/>"#,
            svg_href(file)
        ),
    )
}

/// A small square copy of an image, cropped to fill (list tiles, thumbnails). GPUI keeps every
/// decoded image for the session, and a display file can be 900 px; this keeps only `pixels`
/// square (twice the tile's size, for Retina).
pub fn thumbnail(file: &Path, address: &str, pixels: u32) -> Arc<Image> {
    svg_image(
        pixels,
        address,
        &format!(
            r#"<image href="{}" width="{pixels}" height="{pixels}" preserveAspectRatio="xMidYMid slice"/>"#,
            svg_href(file)
        ),
    )
}

/// An SVG image of `pixels` square; the address goes in a comment, since a display file keeps
/// its name when the image changes.
fn svg_image(pixels: u32, address: &str, body: &str) -> Arc<Image> {
    let version = address.replace("--", "");
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{pixels}" height="{pixels}"><!-- {version} -->{body}</svg>"#
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

fn svg_href(file: &Path) -> String {
    file.to_string_lossy().replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// The width `text` takes in the UI font at `size` and `weight` (to fit chips on one line).
pub fn text_width(text: &str, size: Pixels, weight: FontWeight, window: &Window, cx: &App) -> Pixels {
    let font = Font { weight, ..font(cx.theme().font_family.clone()) };
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window.text_system().shape_line(SharedString::from(text.to_string()), size, &[run], None).width
}

/// An invisible element that stores its parent's width each frame and re-renders `view` when it
/// changed (chips that fit on one line).
pub fn width_probe<V: 'static>(width: Rc<Cell<Pixels>>, view: WeakEntity<V>) -> impl IntoElement {
    canvas(
        move |bounds, _, cx| {
            if width.get() != bounds.size.width {
                width.set(bounds.size.width);
                view.update(cx, |_, cx| cx.notify()).ok();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// One choice of a [`Groups`] select: a value key, its row label, and an optional fuller label
/// for the trigger (`CrossOver · Steam` for the row `Steam`).
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub label: SharedString,
    pub trigger: Option<SharedString>,
    pub disabled: bool,
}

impl Choice {
    pub fn new(value: impl Into<String>, label: impl Into<SharedString>) -> Self {
        Self { value: value.into(), label: label.into(), trigger: None, disabled: false }
    }
}

impl SelectItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.trigger.clone().unwrap_or_else(|| self.label.clone())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.label.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

/// Select items in groups; a group without a title shows no heading (shadcn `SelectGroup`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Groups(pub Vec<(Option<SharedString>, Vec<Choice>)>);

impl Groups {
    pub fn flat(choices: Vec<Choice>) -> Self {
        Self(vec![(None, choices)])
    }
}

impl SelectDelegate for Groups {
    type Item = Choice;

    fn sections_count(&self, _: &App) -> usize {
        self.0.len()
    }

    fn items_count(&self, section: usize) -> usize {
        self.0.get(section).map_or(0, |(_, items)| items.len())
    }

    fn item(&self, ix: IndexPath) -> Option<&Choice> {
        self.0.get(ix.section)?.1.get(ix.row)
    }

    fn position<V>(&self, value: &V) -> Option<IndexPath>
    where
        Choice: SelectItem<Value = V>,
        V: PartialEq,
    {
        self.0.iter().enumerate().find_map(|(section, (_, items))| {
            items
                .iter()
                .position(|item| item.value() == value)
                .map(|row| IndexPath::default().section(section).row(row))
        })
    }

    fn render_section_header(&self, section: usize, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let title = self.0.get(section)?.0.clone()?;
        Some(div().px(px(6.)).py_1().text_xs().text_color(cx.theme().muted_foreground).child(title).into_any_element())
    }
}

/// A select over [`Groups`] that keeps its items and value in step with the saved state.
pub struct Picker {
    pub select: Entity<SelectState<Groups>>,
    groups: Groups,
}

impl Picker {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self { select: cx.new(|cx| SelectState::new(Groups::default(), None, window, cx)), groups: Groups::default() }
    }

    /// Shows `groups` with `value` chosen (`None`: nothing, the placeholder shows).
    pub fn set(&mut self, groups: Groups, value: Option<&str>, window: &mut Window, cx: &mut App) {
        let changed = groups != self.groups;
        if changed {
            self.groups = groups.clone();
        }
        let position = value.and_then(|value| self.groups.position(&value.to_string()));
        self.select.update(cx, |select, cx| {
            if changed {
                select.set_items(groups, window, cx);
            }
            if select.selected_index(cx) != position {
                select.set_selected_index(position, window, cx);
            }
        });
    }
}

/// The select key of a Windows place (`crossover:Steam`); the empty key is the default place.
pub fn place_key(place: Option<&Place>) -> String {
    match place {
        Some(Place { app: PlaceApp::Crossover, name }) => format!("crossover:{name}"),
        Some(Place { app: PlaceApp::Sikarugir, name }) => format!("sikarugir:{name}"),
        None => String::new(),
    }
}

pub fn place_from_key(key: &str) -> Option<Place> {
    let (app, name) = key.split_once(':')?;
    let app = if app == "sikarugir" { PlaceApp::Sikarugir } else { PlaceApp::Crossover };
    Some(Place { app, name: name.to_string() })
}

/// The CrossOver bottles and Sikarugir wrappers a Windows game can run in, under a first
/// choice that picks no place (`empty`). Empty groups are left out.
pub fn place_choices(bottles: Option<&[String]>, wrappers: &[String], empty: impl Into<SharedString>) -> Groups {
    let mut groups = vec![(None, vec![Choice::new("", empty)])];
    for (title, app, names) in
        [("CrossOver", PlaceApp::Crossover, bottles.unwrap_or_default()), ("Sikarugir", PlaceApp::Sikarugir, wrappers)]
    {
        if names.is_empty() {
            continue;
        }
        let choices = names
            .iter()
            .map(|name| {
                let place = Place { app, name: name.clone() };
                Choice { trigger: Some(place.label().into()), ..Choice::new(place_key(Some(&place)), name.clone()) }
            })
            .collect();
        groups.push((Some(title.into()), choices));
    }
    Groups(groups)
}
