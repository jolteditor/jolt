// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/PanelBuilder.kt
// - platform/platform-api/src/com/intellij/ui/dsl/gridLayout/impl/GridImpl.kt
// - platform/platform-api/src/com/intellij/ui/dsl/builder/SpacingConfiguration.kt
// - platform/platform-impl/src/com/intellij/ide/ui/html/LafCssProvider.kt
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/components/DslLabel.kt

//! A form (a settings page's, a dialog's), laid out as the Kotlin UI DSL lays out a panel: rows of cells, the
//! labels of `row("Label:")` rows sharing a column, cells 16 pixels apart (6 for a small gap),
//! each with 6 pixels above and below, aligned on their baselines with their visual paddings (the
//! focus room around fields, the check box's insets) left out of the spacing.

use crate::marked_label::MarkedLabel;
use crate::text_metrics::{java_advances_width, java_string_width};
use crate::{ActiveTheme, FontMetrics};
use gpui::{AnyElement, App, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

/// `IntelliJSpacingConfiguration`.
pub const SMALL_GAP: f32 = 6.;
pub const DEFAULT_GAP: f32 = 16.;
pub const COMPONENT_GAP: f32 = 6.;
/// `RightGap.COLUMNS`: between the columns of rows.
pub const COLUMNS_GAP: f32 = 60.;
/// `horizontalCommentGap`: from a component to the comment beside it (`Cell.commentRight`).
pub const COMMENT_GAP: f32 = 12.;
/// `MigLayout`'s gap between its cells where a layout sets none (`PlatformDefaults.setGridCellGap`).
pub const GRID_CELL_GAP: f32 = if cfg!(target_os = "linux") { 6. } else { 7. };
pub const INDENT: f32 = 24.;
/// `TopGap.SMALL`/`BottomGap.SMALL` and `MEDIUM`.
pub const SMALL_ROW_GAP: f32 = 8.;
pub const MEDIUM_ROW_GAP: f32 = 20.;
/// `verticalCommentBottomGap`.
pub const COMMENT_BOTTOM_GAP: f32 = 2.;
/// Where the part `part` tall starts in a row `height` tall that `BoxLayout` lays out: the row's parts, whose preferred
/// heights are `parts`, have their middles on one line, each rounded down, and the line divides the row as it does the parts.
pub fn box_layout_top(parts: &[i32], part: i32, height: i32) -> i32 {
    let above = parts.iter().map(|part| part / 2).max().unwrap_or(0);
    let below = parts.iter().map(|part| part - part / 2).max().unwrap_or(0);
    let line = height as f32 * (above as f32 / (above + below).max(1) as f32);
    (line as i32 - part / 2).max(0)
}

/// A text field's or an editable combo box's baseline.
pub fn field_baseline(cx: &App) -> i32 {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    metrics.field_baseline(crate::form::field_height(cx) as i32)
}
/// `buttonGroupHeaderBottomGap`.
pub const BUTTON_GROUP_HEADER_BOTTOM_GAP: f32 = 2.;

/// A component's visual padding: the part of its bounds outside what is drawn (focus room).
#[derive(Clone, Copy, Default)]
pub struct Padding {
    pub top: f32,
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
}

impl Padding {
    pub const fn all(value: f32) -> Self {
        Self { top: value, left: value, bottom: value, right: value }
    }
}

/// A cell: its element, its preferred size, visual padding and baseline (none to center it).
pub struct Cell {
    pub element: AnyElement,
    pub width: f32,
    pub height: f32,
    pub padding: Padding,
    pub baseline: Option<i32>,
    /// The gap after it (`RightGap.SMALL`); otherwise 16, or 6 after a label.
    pub right_gap: Option<f32>,
    /// A label: 6 pixels to the next cell, or 16 to a check box.
    pub is_label: bool,
    pub is_toggle: bool,
    /// A nested panel: no gaps above or below.
    pub is_panel: bool,
    /// Placed at the top of its row (`align(TOP)`), not centered.
    pub align_top: bool,
    /// As high as its row (`align(Align.FILL)`), which takes it out of the row's baseline (`GridImpl`'s `isSupportedBaseline`).
    is_filled: bool,
    /// Followed by the width that its row has to spare (`resizableColumn`) in a panel that is filled.
    pub resizable: bool,
    /// No gap below (`VerticalComponentGap(bottom = false)`), as a buttons group's title has.
    pub no_bottom_gap: bool,
    /// The texts the settings search's spotlight looks for in it: a label's or a check box's
    /// text, a button's, or a combo box's items.
    pub search: Vec<SharedString>,
    /// Its own preferred width, when it fills its row (`AlignX.FILL`): what the panel's preferred width counts.
    pub preferred_width: Option<f32>,
    /// A control whose height and baseline are the theme's, set as the rows are laid out.
    control: Option<Control>,
}

#[derive(Clone)]
enum Control {
    /// A text field, in a font family other than the UI font's if given.
    Field(Option<SharedString>),
    Combo,
    Button,
}

impl Cell {
    pub fn new(element: impl IntoElement, width: f32, height: f32, padding: Padding, baseline: Option<i32>) -> Self {
        Self {
            element: element.into_any_element(),
            width,
            height,
            padding,
            baseline,
            right_gap: None,
            is_label: false,
            is_toggle: false,
            is_panel: false,
            align_top: false,
            is_filled: false,
            resizable: false,
            no_bottom_gap: false,
            search: Vec::new(),
            preferred_width: None,
            control: None,
        }
    }

    /// The text the spotlight looks for in the cell.
    pub fn searchable(mut self, text: impl Into<SharedString>) -> Self {
        self.search.push(crate::mnemonic::without_marker(&text.into()).into());
        self
    }

    /// A combo box's items, which the spotlight looks for.
    pub fn searchable_items(mut self, items: impl IntoIterator<Item = SharedString>) -> Self {
        self.search.extend(items);
        self
    }

    /// `JLabel` text, 17 pixels tall with its baseline at 13.
    pub fn label(text: impl Into<SharedString>, window: &Window, cx: &App) -> Self {
        Self::label_enabled(text, true, window, cx)
    }

    /// A label for a component, enabled with it (the Kotlin UI DSL's `Cell.label`, whose label
    /// follows its component's `enabledIf`).
    pub fn label_enabled(text: impl Into<SharedString>, enabled: bool, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let color =
            if enabled { theme.color_or("Label.foreground", 0xD1D3D9) } else { theme.color_or("Label.disabledForeground", 0x6F737A) };
        Self::label_for(text, color, enabled, window, cx)
    }

    /// A label in a color of its own.
    pub fn label_colored(text: impl Into<SharedString>, color: gpui::Hsla, window: &Window, cx: &App) -> Self {
        Self::label_for(text, color, true, window, cx)
    }

    /// A label whose mnemonic, if its text has one, leads to the component after it.
    fn label_for(text: impl Into<SharedString>, color: gpui::Hsla, is_enabled: bool, window: &Window, cx: &App) -> Self {
        let (text, mnemonic) = crate::mnemonic::split(text.into());
        let text_for_search = text.clone();
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = f32::from(java_string_width(&text, &font, theme.ui_font_size, window));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let element = div().relative().w(px(width)).h(px(metrics.height as f32)).child(crate::form::text_at(
            text,
            0.,
            metrics.ascent,
            theme.ui_font_size,
            color,
            cx,
        ));
        let element = match mnemonic {
            Some(index) => {
                let (text, place) = (text_for_search.clone(), (0., metrics.ascent as f32));
                crate::mnemonic::LetterLabel { label: element, text, index, place: Some(place), color, is_enabled }.into_any_element()
            }
            None => element.into_any_element(),
        };
        let mut cell = Self::new(element, width, metrics.height as f32, Padding::default(), Some(metrics.ascent));
        cell.is_label = true;
        cell.search.push(text_for_search);
        cell
    }

    /// A label in bold (`Cell.bold`), which stands on its own.
    pub fn bold_label(text: impl Into<SharedString>, window: &Window, cx: &App) -> Self {
        let text = text.into();
        let theme = cx.theme();
        let font = gpui::Font { weight: gpui::FontWeight::BOLD, ..crate::fonts::ui_font(&theme.ui_font_family) };
        let width = f32::from(java_string_width(&text, &font, theme.ui_font_size, window));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::BOLD, cx);
        let color = theme.color_or("Label.foreground", 0xD1D3D9);
        let label = crate::form::text_at(text, 0., metrics.ascent, theme.ui_font_size, color, cx).font(font);
        let element = div().relative().w(px(width)).h(px(metrics.height as f32)).child(label);
        Self::new(element, width, metrics.height as f32, Padding::default(), Some(metrics.ascent))
    }

    /// A label whose text is HTML.
    pub fn rich_label(html: &str, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let label = crate::rich_label::RichLabel::new(html.to_owned());
        let size = label.preferred_size(window, cx);
        let element = div().w(px(size.width)).h(px(size.height)).child(label);
        let mut cell = Self::new(element, size.width, size.height, Padding::default(), Some(metrics.ascent));
        cell.is_label = true;
        cell
    }

    /// A label with what a search marks in it.
    pub fn marked_label(label: &MarkedLabel, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let size = label.size(window, cx);
        let element = label.render(theme.color_or("Label.foreground", 0xD1D3D9), window, cx);
        let mut cell = Self::new(element, size.width, size.height, Padding::default(), Some(metrics.ascent));
        cell.is_label = true;
        cell.search.push(label.text().clone());
        cell
    }

    /// The check box of [`crate::checkbox::CheckBox::marked`].
    pub fn marked_checkbox(check_box: crate::checkbox::CheckBox, label: MarkedLabel, window: &Window, cx: &App) -> Self {
        let size = crate::checkbox::CheckBox::marked_size(&label, window, cx);
        let text = label.text().clone();
        let mut cell = Self::checkbox(check_box.marked(label), size.width).searchable(text);
        cell.height = size.height;
        cell
    }

    /// A check box: insets (4, 4, 4, 0) around what is drawn, baseline 17.
    pub fn checkbox(element: impl IntoElement, width: f32) -> Self {
        let (top, left, bottom, right) = crate::checkbox::INSETS;
        let mut cell =
            Self::new(element, width, crate::checkbox::HEIGHT, Padding { top, left, bottom, right }, Some(crate::checkbox::BASELINE));
        cell.is_toggle = true;
        cell
    }

    /// A combo box, text field or button, with 3 pixels of focus room.
    pub fn field(element: impl IntoElement, width: f32) -> Self {
        Self { control: Some(Control::Field(None)), ..Self::new(element, width, 0., Padding::all(3.), None) }
    }

    /// A push button, whose text is a pixel lower than a field's (`BasicButtonUI.getBaseline`).
    pub fn button(button: crate::button::Button, text: impl Into<SharedString>, width: f32) -> Self {
        Self { control: Some(Control::Button), ..Self::new(button, width, 0., Padding::all(3.), None) }.searchable(text)
    }

    /// The font family of a text field that isn't in the UI font, which its baseline comes from.
    pub fn font_family(mut self, family: impl Into<SharedString>) -> Self {
        self.control = Some(Control::Field(Some(family.into())));
        self
    }

    /// Fills its row (`AlignX.FILL`), `preferred` wide by itself.
    pub fn filling(mut self, preferred: f32) -> Self {
        self.preferred_width = Some(preferred);
        self
    }

    /// Gives a combo box, text field or button its height and baseline.
    fn sized(mut self, cx: &App) -> Self {
        let Some(control) = self.control.clone() else { return self };
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        self.height = crate::form::field_height(cx);
        let baseline = match control {
            Control::Field(None) => field_baseline(cx),
            Control::Field(Some(family)) => {
                let metrics = FontMetrics::new(&family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
                metrics.field_baseline(self.height as i32)
            }
            Control::Combo => metrics.label_baseline(4, self.height as i32 - 8),
            // Its insets of 3 are around its text's room.
            Control::Button => metrics.label_baseline(3, self.height as i32 - 6),
        };
        self.baseline = (!self.is_filled).then_some(baseline);
        self
    }

    /// A combo box with a plain text renderer: its baseline is a pixel lower than a text field's,
    /// as `BasicComboBoxUI` places the renderer's text (IntelliJ's theme and caret combos sit at
    /// 22).
    /// Gives the cell's component a tooltip text (`setToolTipText`), its state kept under `id`.
    pub fn tooltip(mut self, id: &'static str, text: impl Into<SharedString>) -> Self {
        let element = div().w(px(self.width)).h(px(self.height)).child(self.element);
        self.element = crate::help_tooltip::tipped(id, text, element).into_any_element();
        self
    }

    /// Marks the cell's control as shown but not working yet (`crate::unported`).
    pub fn unported(mut self) -> Self {
        self.element = crate::unported::wrap(self.element, true);
        self
    }

    /// `Row.comment`: a comment as a component of its own, not under another.
    pub fn comment(text: &str, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let plain = text.replace("<a>", "").replace("</a>", "");
        let width = f32::from(java_string_width(&plain, &font, theme.ui_font_size - px(1.), window));
        let (element, height) = comment(text, cx);
        Self::new(element, width, height, Padding::default(), None)
    }

    /// A comment beside a component (`Cell.commentRight`), on its baseline; the component's gap is
    /// [`COMMENT_GAP`].
    pub fn comment_right(text: &str, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size - px(1.), gpui::FontWeight::NORMAL, cx);
        Self { baseline: Some(metrics.ascent), ..Self::comment(text, window, cx) }
    }

    /// `Row.link`: an `ActionLink`, with a pixel of focus insets at its sides
    /// (`DefaultLinkButtonUI.focusInsets`).
    pub fn link(
        id: impl Into<gpui::ElementId>,
        text: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Self {
        let text = text.into();
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let (width, height) = crate::link_label::LinkLabel::size(&text, false, window, cx);
        let link = crate::link_label::LinkLabel::new(id, text.clone()).action().on_click(on_click);
        Self::new(div().px(px(1.)).child(link), width + 2., height, Padding::default(), Some(metrics.ascent)).searchable(text)
    }

    /// A plain `LinkLabel`, which has no room at its sides and which the settings search doesn't look for.
    pub fn link_label(
        id: impl Into<gpui::ElementId>,
        text: impl Into<SharedString>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Self {
        let text = text.into();
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let (width, height) = crate::link_label::LinkLabel::size(&text, false, window, cx);
        let link = crate::link_label::LinkLabel::new(id, text).on_click(on_click);
        Self::new(link, width, height, Padding::default(), Some(metrics.ascent))
    }

    /// A [`DropDownLink`](crate::drop_down_link::DropDownLink); `on_open` gets its bounds in the window.
    pub fn drop_down_link(
        id: impl Into<gpui::ElementId>,
        text: impl Into<SharedString>,
        on_open: impl Fn(gpui::Bounds<gpui::Pixels>, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Self {
        use crate::drop_down_link::DropDownLink;
        let text = text.into();
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let (width, height) = DropDownLink::size(&text, window, cx);
        let link = DropDownLink::new(id, text.clone(), on_open);
        Self::new(link, width, height, Padding::default(), Some(metrics.ascent)).searchable(text)
    }

    pub fn combo(element: impl IntoElement, width: f32) -> Self {
        Self { control: Some(Control::Combo), ..Self::new(element, width, 0., Padding::all(3.), None) }
    }

    /// An icon such as the context help, centered in its row.
    pub fn icon(element: impl IntoElement) -> Self {
        Self::icon_of(element, 16.)
    }

    /// An icon of another width.
    pub fn icon_of(element: impl IntoElement, width: f32) -> Self {
        Self::new(element, width, 16., Padding::default(), None)
    }

    /// A one-button toolbar (`ActionToolbarImpl`): the button inside the toolbar's border
    /// (`ToolBar.horizontalToolbarInsets`), which the grid takes as the cell's visual padding.
    pub fn toolbar(button: crate::ActionButton, cx: &App) -> Self {
        use crate::ActiveTheme as _;
        use crate::action_toolbar::{BUTTON_HEIGHT, BUTTON_WIDTH};
        let gpui::Edges { top, right, bottom, left } = crate::action_toolbar::insets(cx.theme());
        let (width, height) = (left + BUTTON_WIDTH + right, top + BUTTON_HEIGHT + bottom);
        let element = div().w(px(width)).h(px(height)).pl(px(left)).pt(px(top)).child(button);
        Self::new(element, width, height, Padding { top, left, bottom, right }, None)
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.right_gap = Some(gap);
        self
    }

    pub fn resizable(mut self) -> Self {
        self.resizable = true;
        self
    }

    pub fn no_bottom_gap(mut self) -> Self {
        self.no_bottom_gap = true;
        self
    }

    /// Its width without its focus room.
    pub fn visible_width(&self) -> f32 {
        self.width - self.padding.left - self.padding.right
    }

    /// In the middle of a room `width` wide (`AlignX.CENTER`).
    pub fn centered(mut self, width: f32) -> Self {
        let left = ((width - self.visible_width()) / 2.).floor() - self.padding.left;
        self.element = div().w(px(width)).pl(px(left)).child(self.element).into_any_element();
        (self.width, self.padding.left, self.padding.right) = (width, 0., 0.);
        self
    }

    /// As high as its row (`align(Align.FILL)`), whose label is then in its middle and not on its text's baseline.
    pub fn filled(mut self) -> Self {
        self.is_filled = true;
        self.baseline = None;
        self
    }

    /// Takes no room above and below (`VerticalComponentGap.NONE`).
    pub fn without_gaps(mut self) -> Self {
        self.is_panel = true;
        self
    }

    /// A nested panel (`panel { … }`): its rows laid out on their own grid, `width` wide when
    /// given (a two-column row's shared column); no gaps above or below it.
    pub fn panel(rows: Vec<Row>, width: Option<f32>, window: &Window, cx: &App) -> Self {
        let (element, panel_width, height) = layout(rows, None, window, cx);
        let mut cell = Self::new(element, width.unwrap_or(panel_width), height, Padding::default(), None);
        cell.is_panel = true;
        cell.align_top = true;
        cell
    }
}

/// A comment (`DslLabel`): 12 pixel text in the info color, its lines 15 pixels apart, each on
/// a baseline the font's ascent below its top; `<br>` or a newline breaks a line and `<a>…</a>`
/// is a link; one to a web page, `<a href="https://…">`, opens it and has an arrow after it.
pub fn comment(text: &str, cx: &App) -> (AnyElement, f32) {
    linked_comment(text, None, cx)
}

/// What a click on a comment's link runs.
pub type LinkHandler = std::rc::Rc<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// A [`comment`] whose links run `on_link`.
pub fn linked_comment(text: &str, on_link: Option<LinkHandler>, cx: &App) -> (AnyElement, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let color = theme.color_or("Label.infoForeground", 0x73767C);
    let link = theme.color_or("Link.activeForeground", 0x71A1FE);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
    let text = text.replace("<br>", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut height = 0.;
    let mut element = div().relative().w(px(600.));
    for line in lines {
        // `JBIconView.getAlignment`: the font's size of a link's arrow is above the baseline.
        let has_arrow = line.contains(WEB_LINK);
        let above = if has_arrow { f32::from(size).max(metrics.ascent as f32) } else { metrics.ascent as f32 };
        let below = 15. - metrics.ascent as f32;
        let baseline = (height + above) as i32;
        height += above + if has_arrow { below.max(LINK_ARROW_SIZE - f32::from(size)) } else { below };
        // The parts of the line: plain text, and links between `<a>` and `</a>`.
        let mut parts = div().absolute().left_0().top_0().flex();
        let mut rest = line;
        while !rest.is_empty() {
            let (plain, after) = rest.split_once("<a").unwrap_or((rest, ""));
            let (attributes, after) = after.split_once('>').unwrap_or_default();
            let address =
                attributes.split_once("href=\"").and_then(|(_, after)| after.split_once('"')).map(|(address, _)| address.to_owned());
            if !plain.is_empty() {
                parts = parts.child(crate::form::text_at(plain.to_owned(), 0., baseline, size, color, cx).relative());
            }
            let (linked, after) = after.split_once("</a>").unwrap_or((after, ""));
            let on_link = match address {
                Some(address) => {
                    Some(std::rc::Rc::new(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| cx.open_url(&address)) as LinkHandler)
                }
                None => on_link.clone(),
            };
            if let Some(on_link) = on_link.filter(|_| !linked.is_empty()) {
                let label = crate::link_label::LinkLabel::new(SharedString::from(linked.to_owned()), linked.to_owned());
                let clicked = on_link.clone();
                let label = label.html().font_size(size).color(link).on_click(move |event, window, cx| clicked(event, window, cx));
                parts = parts.child(div().relative().top(px((baseline - metrics.ascent) as f32)).child(label));
                if has_arrow {
                    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
                    let arrow =
                        div().id(SharedString::from(format!("{linked}-arrow"))).relative().top(px(baseline as f32 - f32::from(size)));
                    let arrow = arrow.cursor_pointer().on_click(move |event, window, cx| on_link(event, window, cx));
                    parts = parts.child(arrow.child(crate::icon("expui/ide/externalLink.svg")));
                }
            } else if !linked.is_empty() {
                parts = parts.child(crate::form::text_at(linked.to_owned(), 0., baseline, size, link, cx).relative());
            }
            rest = after;
        }
        element = element.child(parts);
    }
    (element.h(px(height)).into_any_element(), height)
}

/// The start of a link to a web page, which gets an arrow after it (`DslLabel.appendExternalLinkIcons`), and that one's size.
const WEB_LINK: &str = "<a href=\"http";
const LINK_ARROW_SIZE: f32 = 16.;

/// The room a `<ul>` has above and below its lines: its margin (`LafCssProvider`) and what the Java runtime adds to it.
const LIST_MARGIN: f32 = 10. + 3.;
/// Where its lines start: its margin at the left, and as much again as above.
const LIST_INDENT: f32 = 12. + 3.;
/// The runtime's bullet: a circle, how far it is left of the text and below its line's top.
const BULLET: f32 = 4.;
const BULLET_LEFT: f32 = 9.;
const BULLET_TOP: f32 = 5.;

/// A comment that is a list, `<ul><li>…</li></ul>`: its element with its size.
pub fn comment_list(text: &str, window: &Window, cx: &App) -> (AnyElement, f32, f32) {
    let theme = cx.theme();
    let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size - px(1.));
    let color = theme.color_or("Label.infoForeground", 0x73767C);
    let (mut list, mut width, mut top) = (div().relative().size_full(), 0_f32, LIST_MARGIN);
    for item in text.split("<li>").skip(1) {
        let item = item.split("</li>").next().unwrap_or_default();
        for line in item.split("<br>") {
            width = width.max(f32::from(java_string_width(line, &font, size, window)));
        }
        let (lines, height) = comment(item, cx);
        let bullet = div().absolute().left(px(LIST_INDENT - BULLET_LEFT)).top(px(top + BULLET_TOP)).size(px(BULLET));
        list = list.child(bullet.rounded_full().bg(color)).child(div().absolute().left(px(LIST_INDENT)).top(px(top)).child(lines));
        top += height;
    }
    (list.into_any_element(), LIST_INDENT + width, top + LIST_MARGIN)
}

/// A row: `row("Label:") { … }` when it has a label, `row { … }` otherwise.
pub struct Row {
    pub label: Option<SharedString>,
    /// A component in the labels' column ([`Row::headed`]).
    head: Option<Cell>,
    pub cells: Vec<Cell>,
    pub indent: usize,
    pub top_gap: f32,
    pub bottom_gap: f32,
    /// A group's title (`TitledSeparator`): the text, then a line to the panel's right edge.
    pub separator: Option<SharedString>,
    /// A line across the panel (`Panel.separator`).
    line: bool,
    /// The rows from this one on are laid out in a grid of their own (`Panel.group`), with a labels' column of their own.
    own_grid: bool,
    /// A comment under the row above, `offset` pixels further in (to a check box's text).
    pub comment: Option<(SharedString, f32)>,
    /// The width it wants, which the panel's counts.
    pub comment_width: f32,
    /// `verticalCommentBottomGap`, which a whole row's comment hasn't.
    comment_gap: f32,
    /// An icon before the comment's text (`<icon src='…'>&nbsp;`).
    pub comment_icon: Option<SharedString>,
    /// What a click on the comment's link runs.
    pub comment_link: Option<LinkHandler>,
    /// `RowLayout.INDEPENDENT`: the label is not in the labels' column; the cells follow it.
    pub independent: bool,
    /// `Row.enabled`: whether its label is drawn as enabled.
    pub label_enabled: bool,
}

impl Row {
    pub fn new(cells: Vec<Cell>) -> Self {
        Self {
            label: None,
            head: None,
            cells,
            indent: 0,
            top_gap: 0.,
            bottom_gap: 0.,
            separator: None,
            line: false,
            own_grid: false,
            comment: None,
            comment_width: 0.,
            comment_gap: COMMENT_BOTTOM_GAP,
            comment_icon: None,
            comment_link: None,
            independent: false,
            label_enabled: true,
        }
    }

    /// `group(title)`: the title row, 20 pixels below what precedes it. The rows after it line up among themselves only.
    pub fn group(title: impl Into<SharedString>) -> Self {
        Self { own_grid: true, ..Self::group_rows_range(title) }
    }

    /// [`Row::group`] with what a search marks in its title.
    pub fn marked_group(title: &MarkedLabel, window: &Window, cx: &App) -> Self {
        Self { head: Some(Cell::marked_label(title, window, cx)), ..Self::group(title.text().clone()) }.independent()
    }

    /// `separator()`: a line to the panel's right edge.
    pub fn line() -> Self {
        Self { line: true, ..Self::new(Vec::new()) }
    }

    /// `groupRowsRange(title)`: as [`Row::group`], but the rows after it line up with the others outside groups too.
    pub fn group_rows_range(title: impl Into<SharedString>) -> Self {
        Self { separator: Some(title.into()), top_gap: MEDIUM_ROW_GAP, ..Self::new(Vec::new()) }
    }

    /// A cell's comment (`Cell.comment`): under it, no gap above, 6 below; under a check box it
    /// starts at the box's text.
    pub fn comment(text: impl Into<SharedString>, under_toggle: bool) -> Self {
        Self::comment_at(text, if under_toggle { INDENT } else { 0. })
    }

    /// [`Row::comment`] with a `maxLineLength`: a longer text is as wide as `columns` zeros are (`DslLabel.getSupposedWidth`) and
    /// wraps there, its tags counted as letters. `nobr`, which Swing doesn't know, changes nothing.
    pub fn comment_wrapped(text: &str, columns: usize, under_toggle: bool, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size - px(1.));
        let width = |text: &str| java_string_width(text, &font, size, window);
        let (limit, is_limited) = (width("0") * columns as f32, text.encode_utf16().count() > columns);
        // `FlowView.FlowStrategy.layoutRow` goes by the exact widths.
        let fits = |text: &str| java_advances_width(text, &font, size, window) <= limit;
        let mut lines: Vec<String> = Vec::new();
        for paragraph in text.replace("<nobr>", "").replace("<nobr/>", "").replace("</nobr>", "").split("<br>") {
            let mut words = paragraph.split(' ');
            let mut line = words.next().unwrap_or_default().to_owned();
            for word in words {
                let longer = format!("{line} {word}");
                if !is_limited || fits(&longer) {
                    line = longer;
                } else {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                }
            }
            lines.push(line);
        }
        let widest = lines.iter().map(|line| f32::from(width(line))).fold(0., f32::max);
        let comment_width = if is_limited { limit.into() } else { widest };
        Self { comment_width, ..Self::comment(lines.join("\n"), under_toggle) }
    }

    /// A whole row's comment (`Row.rowComment`), with a `maxLineLength` as in [`Row::comment_wrapped`].
    pub fn row_comment(text: &str, columns: usize, window: &Window, cx: &App) -> Self {
        Self { comment_gap: 0., ..Self::comment_wrapped(text, columns, false, window, cx) }
    }

    /// A comment `offset` pixels in, such as under a labeled row's component.
    pub fn comment_at(text: impl Into<SharedString>, offset: f32) -> Self {
        Self { comment: Some((text.into(), offset)), ..Self::new(Vec::new()) }
    }

    pub fn on_link(mut self, on_link: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.comment_link = Some(std::rc::Rc::new(on_link));
        self
    }

    pub fn comment_icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.comment_icon = Some(icon.into());
        self
    }

    pub fn labeled(label: impl Into<SharedString>, cells: Vec<Cell>) -> Self {
        Self { label: Some(label.into()), ..Self::new(cells) }
    }

    /// `layout(RowLayout.LABEL_ALIGNED)` of a row without a label: its first component, a radio button for the others, is in the
    /// labels' column.
    pub fn headed(head: Cell, cells: Vec<Cell>) -> Self {
        Self { head: Some(head), ..Self::new(cells) }
    }

    /// `layout(RowLayout.INDEPENDENT)`.
    pub fn independent(mut self) -> Self {
        self.independent = true;
        self
    }

    pub fn label_enabled(mut self, enabled: bool) -> Self {
        self.label_enabled = enabled;
        self
    }

    pub fn top_gap(mut self, gap: f32) -> Self {
        self.top_gap = gap;
        self
    }

    pub fn bottom_gap(mut self, gap: f32) -> Self {
        self.bottom_gap = gap;
        self
    }

    pub fn indent(mut self, indent: usize) -> Self {
        self.indent = indent;
        self
    }

    /// One level further in, as a group's rows are.
    pub fn deeper(self) -> Self {
        let indent = self.indent + 1;
        self.indent(indent)
    }
}

/// Lays the rows out from the panel's origin and returns them as one element with the width its
/// rows need (the panel's preferred width) and its height; `fill` is the panel's width, which
/// group titles' lines reach.
/// Something drawn over a cell or label whose texts match, at its bounds with its focus room left
/// out: the Settings dialog's search spotlight (`SearchUtil`'s `GlassPanel` holes).
pub type Highlight<'a> = &'a dyn Fn(&[SharedString], gpui::Bounds<f32>, Padding, &App) -> Option<(AnyElement, gpui::Bounds<f32>)>;

pub fn layout(rows: Vec<Row>, fill: Option<f32>, window: &Window, cx: &App) -> (AnyElement, f32, f32) {
    layout_with(rows, fill, None, window, cx)
}

/// [`layout`], with what `highlight` draws over the matching cells.
pub fn layout_with(rows: Vec<Row>, fill: Option<f32>, highlight: Option<Highlight>, window: &Window, cx: &App) -> (AnyElement, f32, f32) {
    let parts = layout_parts(rows, fill, highlight, window, cx);
    let (width, height) = (parts.width, parts.height);
    (parts.into_element(width, height, 0.), width, height)
}

fn layout_parts(rows: Vec<Row>, fill: Option<f32>, highlight: Option<Highlight>, window: &Window, cx: &App) -> LayoutParts {
    // The labels' column (`LABEL_ALIGNED`): the widest label and its gap, in each grid: the panel's own, 0, which rows ranges share,
    // and each group's.
    let (mut grid, mut grids) = (0, 1);
    let row_grids: Vec<usize> = rows
        .iter()
        .map(|row| {
            if row.own_grid {
                (grid, grids) = (grids, grids + 1);
            } else if row.separator.is_some() {
                grid = 0;
            }
            grid
        })
        .collect();
    let mut rows: Vec<(Row, Option<Cell>)> = rows
        .into_iter()
        .map(|mut row| {
            row.cells = row.cells.into_iter().map(|cell| cell.sized(cx)).collect();
            let label = row.label.take().map(|text| Cell::label_enabled(text, row.label_enabled, window, cx));
            let head = row.head.take().map(|head| {
                // `isLabelGap`.
                let to_toggle = row.cells.first().is_some_and(|cell| cell.is_toggle);
                Cell { right_gap: Some(if to_toggle { DEFAULT_GAP } else { SMALL_GAP }), ..head.sized(cx) }
            });
            (row, label.or(head))
        })
        .collect();
    let mut label_columns: Vec<f32> = vec![0.; grids];
    for ((row, label), grid) in rows.iter().zip(&row_grids).filter(|((row, _), _)| !row.independent) {
        let Some(label) = label else { continue };
        let to_toggle = row.cells.first().is_some_and(|cell| cell.is_toggle);
        let width = label.width - label.padding.left - label.padding.right;
        label_columns[*grid] = label_columns[*grid].max(width + if to_toggle { DEFAULT_GAP } else { SMALL_GAP });
    }

    let mut placed: Vec<(AnyElement, f32, f32, f32, f32)> = Vec::new();
    let (mut lines, mut separators) = (Vec::new(), Vec::new());

    // The cells' leftmost and rightmost edges, their focus room included.
    let mut extents: (f32, f32) = (0., 0.);
    // The spotlight's holes around the options that answer the search, in order.
    let mut holes: Vec<(AnyElement, f32, f32, f32, f32)> = Vec::new();
    let mut y = 0.;
    let mut width: f32 = 0.;
    let mut previous_bottom = 0.;
    let mut previous_aligned = false;
    let count = rows.len();
    for (index, (row, label)) in rows.drain(..).enumerate() {
        // A comment row (`buildCommentRow`) sits right under its row: no gap above; below, its
        // own 6 pixels, then the row's bottom gap, or the comment row's
        // `verticalCommentBottomGap` of 2 when the row has none, which the next row's top gap
        // adds to. The comment row of a `LABEL_ALIGNED` row is in the same grid as the row, which
        // replaces its gap with the row's.
        if let Some((text, offset)) = row.comment {
            let x = row.indent as f32 * INDENT + offset;
            width = width.max(x + row.comment_width);
            let (element, mut height) = linked_comment(&text, row.comment_link, cx);
            let mut shift = (0., 0.);
            if let Some(icon) = row.comment_icon {
                // `JBIconView.getAlignment`: the font's size of the icon is above the baseline.
                const ICON: f32 = 16.;
                let theme = cx.theme();
                let size = theme.ui_font_size - px(1.);
                let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
                let above = f32::from(size).max(metrics.ascent as f32);
                height = above + (ICON - f32::from(size)).max(height - metrics.ascent as f32);
                let space = java_string_width("\u{a0}", &crate::fonts::ui_font(&theme.ui_font_family), size, window);
                shift = (ICON + f32::from(space), above - metrics.ascent as f32);
                placed.push((crate::icon(icon).into_any_element(), x, y + above - f32::from(size), ICON, ICON));
            }
            placed.push((element, x + shift.0, y + shift.1, 600., height));
            let below = if previous_bottom > 0. || previous_aligned { previous_bottom } else { row.comment_gap };
            y += height + COMPONENT_GAP + below;
            previous_bottom = 0.;
            continue;
        }
        // Between two rows only the larger of the gaps counts; none above the first or below
        // the last.
        let top_gap = if index == 0 { 0. } else { row.top_gap.max(previous_bottom) };
        let bottom_gap = if index + 1 == count { 0. } else { row.bottom_gap };
        y += top_gap;
        previous_bottom = bottom_gap;

        if row.line {
            separators.push((row.indent as f32 * INDENT, y + COMPONENT_GAP));
            y += 1. + 2. * COMPONENT_GAP;
            continue;
        }

        // A group's title (`TitledSeparator`): the label, and its line from 6 pixels after the
        // text to the edge.
        if let Some(title) = row.separator {
            let indent = row.indent as f32 * INDENT;
            let label = label.unwrap_or_else(|| Cell::label(title, window, cx));
            let line_x = indent + label.width + crate::titled_separator::SEPARATOR_LEFT_INSET;
            let height = label.height + 2. * COMPONENT_GAP;
            let bounds = gpui::Bounds::new(gpui::point(indent, y + COMPONENT_GAP), gpui::size(label.width, label.height));
            if let Some((hole, area)) = highlight.and_then(|highlight| highlight(&label.search, bounds, Padding::default(), cx)) {
                holes.push((hole, area.origin.x, area.origin.y, area.size.width, area.size.height));
            }
            placed.push((label.element, indent, y + COMPONENT_GAP, label.width, label.height));
            lines.push((line_x, y + COMPONENT_GAP + crate::titled_separator::TitledSeparator::line_offset(cx)));
            width = width.max(indent + label.width);
            y += height;
            continue;
        }
        let has_label = label.is_some();
        previous_aligned = has_label && !row.independent;
        let mut cells: Vec<Cell> = Vec::new();
        if let Some(label) = label {
            cells.push(label);
        }
        cells.extend(row.cells);

        // The row's height: the deepest reach above and below the shared baseline.
        let gaps = |cell: &Cell| if cell.is_panel { 0. } else { COMPONENT_GAP };
        let bottom_gaps = |cell: &Cell| if cell.no_bottom_gap { 0. } else { gaps(cell) };
        let mut above: f32 = 0.;
        let mut below: f32 = 0.;
        let mut centered: f32 = 0.;
        for cell in &cells {
            let visible = cell.height - cell.padding.top - cell.padding.bottom;
            match cell.baseline {
                Some(baseline) => {
                    above = above.max(baseline as f32 + gaps(cell) - cell.padding.top);
                    below = below.max(cell.height - baseline as f32 + bottom_gaps(cell) - cell.padding.bottom);
                }
                None => centered = centered.max(visible + gaps(cell) + bottom_gaps(cell)),
            }
        }
        let row_height = (above + below).max(centered);

        let mut x = row.indent as f32 * INDENT;
        let count = cells.len();
        let toggles: Vec<bool> = cells.iter().map(|cell| cell.is_toggle).collect();
        let visible_width = Cell::visible_width;
        let gap_after = |cell_index: usize, cell: &Cell| {
            if cell_index + 1 == count {
                0.
            } else if let Some(gap) = cell.right_gap {
                gap
            } else if cell.is_label {
                if toggles.get(cell_index + 1).copied().unwrap_or(false) { DEFAULT_GAP } else { SMALL_GAP }
            } else {
                DEFAULT_GAP
            }
        };
        let taken: f32 = x + cells.iter().enumerate().map(|(index, cell)| visible_width(cell) + gap_after(index, cell)).sum::<f32>();
        let spare = fill.map_or(0., |fill| (fill - taken).max(0.));
        for (cell_index, cell) in cells.into_iter().enumerate() {
            let cell_x = x - cell.padding.left;
            let cell_y = match cell.baseline {
                Some(baseline) => y + ((row_height - (above + below)) / 2.).floor() + above - baseline as f32,
                None if cell.align_top => y + gaps(&cell) - cell.padding.top,
                None => {
                    let visible = cell.height - cell.padding.top - cell.padding.bottom;
                    y + ((row_height - (visible + gaps(&cell) + bottom_gaps(&cell))) / 2.).floor() + gaps(&cell) - cell.padding.top
                }
            };
            let gap = gap_after(cell_index, &cell) + if cell.resizable { spare } else { 0. };
            let visible_width = visible_width(&cell);
            // The panel ends at the cells' visual edges, without their focus room.
            width = width.max(cell_x + cell.preferred_width.unwrap_or(cell.width) - cell.padding.right);
            let bounds = gpui::Bounds::new(gpui::point(cell_x, cell_y), gpui::size(cell.width, cell.height));
            if let Some((hole, area)) = highlight.and_then(|highlight| highlight(&cell.search, bounds, cell.padding, cx)) {
                holes.push((hole, area.origin.x, area.origin.y, area.size.width, area.size.height));
            }
            extents.0 = extents.0.min(cell_x);
            extents.1 = extents.1.max(cell_x + cell.width);
            placed.push((cell.element, cell_x, cell_y, cell.width, cell.height));
            // The label column: the first cell after a row's label starts at its end.
            x = if has_label && cell_index == 0 && !row.independent {
                row.indent as f32 * INDENT + label_columns[row_grids[index]]
            } else {
                x + visible_width + gap
            };
        }
        y += row_height;
    }
    // The titles' lines go to the panel's edge, which the widest row gives where it isn't given.
    let color = cx.theme().color_or("Group.separatorColor", 0x33353B);
    // `CustomFrameDecorations.separatorForeground`.
    let separator = cx.theme().color_or("Separator.separatorColor", 0x515151);
    let lines = lines.into_iter().map(|place| (place, color)).chain(separators.into_iter().map(|place| (place, separator)));
    for ((x, y), color) in lines {
        let line_width = (fill.unwrap_or(width) - x).max(0.);
        placed.push((div().size_full().bg(color).into_any_element(), x, y, line_width, 1.));
    }

    LayoutParts { placed, holes, width, height: y, extents }
}

/// What [`layout_with`] places: the elements and their bounds, the panel's size, and the cells'
/// outermost edges with their focus room.
struct LayoutParts {
    placed: Vec<(AnyElement, f32, f32, f32, f32)>,
    holes: Vec<(AnyElement, f32, f32, f32, f32)>,
    width: f32,
    height: f32,
    extents: (f32, f32),
}

impl LayoutParts {
    fn into_element(self, width: f32, height: f32, offset_x: f32) -> AnyElement {
        let mut form = div().relative().w(px(width)).h(px(height));
        for (element, x, y, w, h) in self.placed.into_iter().chain(self.holes) {
            form = form.child(div().absolute().left(px(x + offset_x)).top(px(y)).w(px(w)).h(px(h)).child(element));
        }
        form.into_any_element()
    }
}

/// A dialog's form (`DialogPanel` without a border of its own): [`layout`] widened by the focus
/// room its cells take past its edges (`GridImpl.calculateOutsideGaps`), the content moved right
/// by what sticks out at the left. A cell filling its row to the edge sticks out by its focus
/// room, so the caller lays it out at the width the other rows give ([`layout`]'s). A panel with
/// insets as large takes the room from them (`getOutsideGaps`), as the Settings pages' do. Rows
/// keep their cells' gaps inside, so nothing sticks out above or below.
pub fn layout_dialog(rows: Vec<Row>, window: &Window, cx: &App) -> (AnyElement, f32, f32) {
    let parts = layout_parts(rows, None, None, window, cx);
    let left = (-parts.extents.0).max(0.);
    let right = (parts.extents.1 - parts.width).max(0.);
    let (width, height) = (parts.width + left + right, parts.height);
    (parts.into_element(width, height, left), width, height)
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, div};

    use super::*;

    #[gpui::test]
    fn a_component_can_be_in_the_labels_column(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let head = |width: f32| Cell::new(div(), width, 20., Padding::default(), None);
            let field = || vec![Cell::new(div(), 100., 20., Padding::default(), None)];
            let width = |rows: Vec<Row>| layout_dialog(rows, window, cx).1;
            assert_eq!(width(vec![Row::headed(head(50.), field())]), 50. + SMALL_GAP + 100.);
            // The other rows' fields are at the same place.
            assert_eq!(width(vec![Row::labeled("A", field()), Row::headed(head(50.), field())]), 50. + SMALL_GAP + 100.);
            assert_eq!(width(vec![Row::headed(head(50.), field()), Row::headed(head(70.), field())]), 70. + SMALL_GAP + 100.);
        });
    }

    #[gpui::test]
    fn a_long_comment_is_as_wide_as_its_columns(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let lines = |row: &Row| row.comment.as_ref().map_or(0, |(text, _)| text.split('\n').count());
            let row = |text: &str| Row::comment_wrapped(text, 20, true, window, cx);
            let (short, long) = (row("Short"), row("Longer than twenty letters, so that it wraps"));
            assert_eq!((lines(&short), lines(&long)), (1, 3));
            assert!(short.comment_width < long.comment_width);
            // Its tags count, and make it as wide without wrapping it.
            let tagged = row("<nobr>First line<nobr/><br><nobr>Second<nobr/>");
            assert_eq!((lines(&tagged), tagged.comment_width), (2, long.comment_width));
            let width = long.comment_width;
            assert_eq!(layout_dialog(vec![long], window, cx).1, (INDENT + width).ceil());
        });
    }

    #[test]
    fn a_box_layout_has_the_middles_of_its_parts_on_a_line() {
        // The odd pixel of the tallest part is below the line, and so more of the row is.
        assert_eq!(box_layout_top(&[19, 10, 17], 17, 24), 3);
        assert_eq!(box_layout_top(&[20, 10, 17], 17, 24), 4);
        assert_eq!(box_layout_top(&[17], 17, 17), 0);
    }
}
