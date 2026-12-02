//! Small pieces both UIs use: drag strips, the settings card and field rows, alerts, logos,
//! tag dots, game images. Owner: ui-main (ui-settings asks for additions rather than editing).

use crate::theme::{self, tokens};
use aperto_core::model::{Game, Place, PlaceApp, Slot, TagColor};
use gpui_kit::assets::IconNamed;
use gpui_kit::base::InteractiveElementExt as _;
use gpui_kit::component::select::{SelectDelegate, SelectItem, SelectState};
use gpui_kit::component::{ActiveTheme as _, Icon, IndexPath};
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
        .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(title.into()))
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
            column.child(div().text_xs().text_color(theme.muted_foreground).child(hint))
        }))
        .into_any_element()
}

/// A setting that is only an explanation, such as what runs a game.
pub fn note(label: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    field(label, div().min_h(px(32.)).flex().items_center().text_sm().text_color(muted).child(text.into()), None, cx)
}

/// A switch field's control column keeps the 32px row height.
pub fn switch_row(switch: impl IntoElement) -> Div {
    div().min_h(px(32.)).flex().items_center().child(switch)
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

        impl IconNamed for Hugeicon {
            fn path(self) -> SharedString {
                match self { $(Self::$name => concat!("icons/hugeicons/", $file, ".svg"),)* }.into()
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
    Computer = "computer",
    ComputerTerminal01 = "computer-terminal-01",
    Cpu = "cpu",
    DashboardSquareAdd = "dashboard-square-add",
    Delete02 = "delete-02",
    Download04 = "download-04",
    FilterHorizontal = "filter-horizontal",
    FolderAdd = "folder-add",
    FolderOpen = "folder-open",
    Image01 = "image-01",
    Library = "library",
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

/// The app glyph, in the current text color unless colored.
pub fn aperto_mark(size: f32) -> Icon {
    Icon::default().data(APERTO_MARK.as_bytes()).size(px(size))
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
