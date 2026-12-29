// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/AbstractToolbarCombo.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolbarComboButton.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolbarSplitButton.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/DefaultCutStrategy.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/AbstractToolbarComboUI.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/ToolbarComboButtonUI.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/ToolbarSplitButtonUI.kt

//! The main toolbar's wide buttons, an icon and a text with a chevron: one that opens a popup wherever it is clicked, such as the
//! project's (`ToolbarComboButton`), and one whose text does something and whose chevron opens the popup (`ToolbarSplitButton`).
//!
//! The owner opens the popup, under the bounds it is given, and tells the button while it shows.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Div, Edges, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, px,
};

use crate::current_theme::main_toolbar::{dropdown, split_dropdown};
use crate::current_theme::window as window_theme;
use crate::help_tooltip::HelpTooltip;
use crate::html::{self, HtmlStyle};
use crate::text_metrics::{integer_string_width, java_string_width};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme as _, FontMetrics, Theme, icon, icons};

const ICON_TEXT_GAP: i32 = 6;
const BEFORE_CHEVRON_GAP: i32 = 2;
/// `AllIcons.General.ChevronDown`'s size.
const CHEVRON: i32 = 16;
/// `TOOLBAR_SPLIT_BUTTON_SEPARATOR_WIDTH`.
const SEPARATOR: i32 = 1;

struct ComboIcon {
    element: AnyElement,
    size: i32,
}

type OnClick = Rc<dyn Fn(&Bounds<Pixels>, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Combo { chevron: bool },
    Split,
}

#[derive(IntoElement)]
pub struct ToolbarCombo {
    id: ElementId,
    kind: Kind,
    text: SharedString,
    left_icons: Vec<ComboIcon>,
    right_icons: Vec<ComboIcon>,
    icon_gap: i32,
    font_size: Option<Pixels>,
    foreground: Option<Hsla>,
    hover_background: Option<Hsla>,
    highlight: Option<Hsla>,
    border: Edges<Pixels>,
    least_height: i32,
    /// The height of the row it is in the middle of.
    row: Option<i32>,
    width: Option<i32>,
    enabled: bool,
    popup_shown: bool,
    takes_focus: bool,
    focus: Option<FocusHandle>,
    tooltip: Option<HelpTooltip>,
    on_click: Option<OnClick>,
    on_expand: Option<OnClick>,
}

impl ToolbarCombo {
    /// One that does the same wherever it is clicked (`ToolbarComboButton`). A text that begins with `<html>` is shown as such.
    pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, text, Kind::Combo { chevron: true })
    }

    /// One whose chevron is a button of its own (`ToolbarSplitButton`).
    pub fn split(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, text, Kind::Split)
    }

    fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, kind: Kind) -> Self {
        Self {
            id: id.into(),
            kind,
            text: text.into(),
            left_icons: Vec::new(),
            right_icons: Vec::new(),
            icon_gap: 0,
            font_size: None,
            foreground: None,
            hover_background: None,
            highlight: None,
            border: Edges::default(),
            least_height: 0,
            row: None,
            width: None,
            enabled: true,
            popup_shown: false,
            takes_focus: false,
            focus: None,
            tooltip: None,
            on_click: None,
            on_expand: None,
        }
    }

    /// Adds a square icon before the text.
    pub fn left_icon(mut self, icon: impl IntoElement, size: i32) -> Self {
        self.left_icons.push(ComboIcon { element: icon.into_any_element(), size });
        self
    }

    /// Adds a square icon after the text.
    pub fn right_icon(mut self, icon: impl IntoElement, size: i32) -> Self {
        self.right_icons.push(ComboIcon { element: icon.into_any_element(), size });
        self
    }

    /// The gap between two icons (`betweenIconsGap`), none unless set.
    pub fn icon_gap(mut self, gap: i32) -> Self {
        self.icon_gap = gap;
        self
    }

    /// Whether a button that isn't split has a chevron (`showChevron`). One without it doesn't light up under the mouse.
    pub fn chevron(mut self, chevron: bool) -> Self {
        if let Kind::Combo { chevron: shown } = &mut self.kind {
            *shown = chevron;
        }
        self
    }

    pub fn font_size(mut self, size: Pixels) -> Self {
        self.font_size = Some(size);
        self
    }

    pub fn foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    /// The color under the mouse, `MainToolbar.Dropdown.transparentHoverBackground` unless set.
    pub fn hover_background(mut self, color: Hsla) -> Self {
        self.hover_background = Some(color);
        self
    }

    /// A color it always has behind it (`highlightBackground`).
    pub fn highlight(mut self, color: Hsla) -> Self {
        self.highlight = Some(color);
        self
    }

    /// The empty border around it, which belongs to it: the mouse is over the button there too.
    pub fn border(mut self, border: Edges<Pixels>) -> Self {
        self.border = border;
        self
    }

    /// Puts it in the middle of a flex row this high, at whole points (`HorizontalLayout`).
    pub fn in_row(mut self, height: i32) -> Self {
        self.row = Some(height);
        self
    }

    /// The least height without the border (`preferredHeightSupplier`).
    pub fn least_height(mut self, height: i32) -> Self {
        self.least_height = height;
        self
    }

    /// The width with the border, its preferred one unless set. A text that doesn't fit is cut.
    pub fn width(mut self, width: i32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Its popup shows, so it stays lit (`isPopupShown`).
    pub fn popup_shown(mut self, shown: bool) -> Self {
        self.popup_shown = shown;
        self
    }

    /// Takes the focus by Tab, with a ring. Down, Space and Enter then click it; those of a split one do what its text does, but for
    /// Down, which opens its popup.
    pub fn takes_focus(mut self) -> Self {
        self.takes_focus = true;
        self
    }

    ///
    /// The window's own Tab passes it over: whoever has the handle has the order as well.
    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    pub fn tooltip(mut self, tooltip: HelpTooltip) -> Self {
        self.tooltip = Some(tooltip);
        self
    }

    /// Told of a click, or of one on a split button's text, with the button's bounds.
    pub fn on_click(mut self, clicked: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(clicked));
        self
    }

    /// Told of a click on a split button's chevron, with the button's bounds.
    pub fn on_expand(mut self, clicked: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_expand = Some(Rc::new(clicked));
        self
    }

    /// What a button that isn't split is wide without its border and text, with a left icon this wide.
    pub fn frame_width(left_icon: i32, chevron: bool, theme: &Theme) -> i32 {
        let margins = Margins::new(Kind::Combo { chevron }, theme);
        margins.left + part_width(left_icon) + margins.after_icons + margins.right
    }

    /// Its size without the border (`getPreferredSize`).
    fn preferred_size(&self, window: &Window, cx: &App) -> (i32, i32) {
        let theme = cx.theme();
        let margins = Margins::new(self.kind, theme);
        let size = self.font_size.unwrap_or(theme.ui_font_size);
        let shown = self.plain_text(theme);
        let text = f32::from(java_string_width(&shown, &crate::fonts::ui_font(&theme.ui_font_family), size, window)) as i32;
        let line = if self.text.is_empty() { 0 } else { FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx).height };
        let icons = self.left_icons.iter().chain(&self.right_icons).map(|icon| icon.size).max().unwrap_or_default();
        let height = match self.kind {
            Kind::Combo { chevron } => {
                let content = icons.max(line).max(if chevron { CHEVRON } else { 0 });
                content.max(self.least_height - margins.top - margins.bottom) + margins.top + margins.bottom
            }
            // The text's line has no margins.
            Kind::Split => {
                let icons = if icons > 0 { icons + margins.top + margins.bottom } else { 0 };
                icons.max(line).max(CHEVRON + vertical(split_dropdown::right_part_margin(theme))).max(self.least_height)
            }
        };
        // An icon without a text has no gap to it.
        let gap = if self.text.is_empty() && !self.left_icons.is_empty() { ICON_TEXT_GAP } else { 0 };
        (self.others_width(&margins) - gap + text, height)
    }

    fn text_color(&self, theme: &Theme) -> Hsla {
        self.foreground.unwrap_or_else(|| dropdown::title_foreground(theme))
    }

    /// The parts of an HTML text (`BasicHTML.createHTMLView`).
    fn html_runs(&self, theme: &Theme) -> Option<Vec<Run>> {
        if !html::is_html(&self.text) {
            return None;
        }
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let style = HtmlStyle {
            bold: font.clone().bold(),
            font,
            color: self.text_color(theme),
            link: theme.color_or("Link.activeForeground", 0x548AF7),
        };
        let mut runs: Vec<Run> = html::runs(&self.text, &style).into_iter().map(|part| part.run).collect();
        if !self.enabled {
            // `GlyphView.paint`.
            runs.iter_mut().for_each(|run| run.color = theme.color_or("textInactiveText", 0x808080));
        }
        Some(runs)
    }

    /// `AbstractToolbarComboUI.getText`: an HTML text's without its tags.
    fn plain_text(&self, theme: &Theme) -> SharedString {
        match self.html_runs(theme) {
            Some(runs) => runs.iter().map(|run| run.text.replace('\n', " ")).collect::<String>().trim().to_owned().into(),
            None => self.text.clone(),
        }
    }

    /// What everything but the text takes.
    fn others_width(&self, margins: &Margins) -> i32 {
        let icons = |icons: &[ComboIcon]| part_width(icons_width(icons, self.icon_gap));
        margins.left + icons(&self.left_icons) + icons(&self.right_icons) + margins.after_icons + margins.right
    }
}

/// The room beside the content, in whole points.
struct Margins {
    left: i32,
    top: i32,
    bottom: i32,
    /// From the content to the chevron's end.
    after_icons: i32,
    right: i32,
}

impl Margins {
    fn new(kind: Kind, theme: &Theme) -> Self {
        let whole = |edges: Edges<Pixels>| edges.map(|edge| f32::from(*edge) as i32);
        match kind {
            Kind::Combo { chevron } => {
                let margin = whole(dropdown::border_insets(theme));
                let after_icons = if chevron { BEFORE_CHEVRON_GAP + CHEVRON } else { 0 };
                Self { left: margin.left, top: margin.top, bottom: margin.bottom, after_icons, right: margin.right }
            }
            Kind::Split => {
                let left = whole(split_dropdown::left_part_margin(theme));
                let separator = whole(split_dropdown::separator_margin(theme));
                let right = whole(split_dropdown::right_part_margin(theme));
                let after_icons = left.right + separator.left + SEPARATOR + separator.right + right.left + CHEVRON;
                Self { left: left.left, top: left.top, bottom: left.bottom, after_icons, right: right.right }
            }
        }
    }
}

fn vertical(edges: Edges<Pixels>) -> i32 {
    f32::from(edges.top + edges.bottom) as i32
}

/// Icons beside the text, with the gap to it.
fn part_width(icons: i32) -> i32 {
    if icons > 0 { icons + ICON_TEXT_GAP } else { 0 }
}

fn icons_width(icons: &[ComboIcon], gap: i32) -> i32 {
    icons.iter().map(|icon| icon.size + gap).sum::<i32>() - if icons.is_empty() { 0 } else { gap }
}

/// The fewest characters a cut text keeps (`MIN_TEXT_LENGTH`).
const CUT_MIN_LENGTH: usize = 4;

/// The narrowest a text can be cut to, four characters and "..." (`DefaultCutStrategy.calcMinTextWidth`).
pub fn least_text_width(text: &str, measure: &impl Fn(&str) -> i32) -> i32 {
    if text.chars().count() <= CUT_MIN_LENGTH {
        return measure(text);
    }
    measure(&format!("{}...", text.chars().take(CUT_MIN_LENGTH).collect::<String>()))
}

/// Characters go from the end until the text and "..." fit, but for the first four (`DefaultCutStrategy.calcShownText`).
pub fn cut_text(text: &str, room: i32, measure: &impl Fn(&str) -> i32) -> String {
    if measure(text) <= room {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > CUT_MIN_LENGTH {
        chars.pop();
        if measure(&format!("{}...", chars.iter().collect::<String>())) <= room {
            break;
        }
    }
    format!("{}...", chars.iter().collect::<String>())
}

impl RenderOnce for ToolbarCombo {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = match self.focus.clone() {
            Some(focus) => self.enabled.then_some(focus),
            None => self.takes_focus.then(|| crate::button::take_focus(&self.id, None, self.enabled, window, cx)).flatten(),
        };
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window)) && window.is_window_active();
        let theme = cx.theme();
        let margins = Margins::new(self.kind, theme);
        let border = self.border.map(|edge| f32::from(*edge) as i32);
        let (preferred, height) = self.preferred_size(window, cx);
        let width = self.width.map_or(preferred, |width| width - border.left - border.right);
        let room = width - self.others_width(&margins);
        let size = self.font_size.unwrap_or(theme.ui_font_size);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let hover = self.hover_background.unwrap_or_else(|| dropdown::hover_background(theme, true));
        let radius = dropdown::radius(theme);
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let (runs, foreground) = (self.html_runs(theme), self.text_color(theme));

        let part = |x: i32, width: i32| div().absolute().top_0().h(px(height as f32)).left(px(x as f32)).w(px(width as f32));
        let group = SharedString::from(format!("toolbar combo {}", self.id));
        let click = |clicked: &Option<OnClick>| {
            let (clicked, bounds) = (clicked.clone().filter(|_| self.enabled), bounds.clone());
            move |window: &mut Window, cx: &mut App| {
                if let Some(clicked) = &clicked {
                    clicked(&bounds.get(), window, cx)
                }
            }
        };
        let (on_click, on_expand) = (click(&self.on_click), click(&self.on_expand));

        let mut inner = div().absolute().left(self.border.left).top(self.border.top).w(px(width as f32)).h(px(height as f32));
        match self.kind {
            Kind::Combo { chevron } => {
                inner = inner.children(self.highlight.map(|color| part(0, width).rounded(radius).bg(color)));
                if self.enabled && chevron {
                    let lit = part(0, width).rounded(radius).group_hover(group.clone(), move |s| s.bg(hover));
                    inner = inner.child(lit.when(self.popup_shown, |d| d.bg(hover)));
                }
            }
            Kind::Split => {
                let right = split_dropdown::right_part_margin(theme);
                let separator = split_dropdown::separator_margin(theme);
                let expand = f32::from(right.left + right.right) as i32 + CHEVRON;
                let action = width - expand - f32::from(separator.left + separator.right) as i32 - SEPARATOR;
                let zone = |name: &'static str, x: i32, width: i32, clicked: Rc<dyn Fn(&mut Window, &mut App)>| {
                    let zone = part(x, width).id(name).rounded(radius).on_click(move |_, window, cx| clicked(window, cx));
                    crate::popup_window::opens_popup(zone.when(self.enabled, |zone| zone.hover(move |s| s.bg(hover))))
                };
                inner = inner
                    .child(zone("action", 0, action, Rc::new(on_click.clone())))
                    .child(zone("expand", width - expand, expand, Rc::new(on_expand.clone())).when(self.popup_shown, |d| d.bg(hover)));
            }
        }
        if focused {
            inner = inner.child(crate::darcula::focus_ring(f32::from(radius) * 2., theme).top_0().left_0().size_full());
        }

        // What it shows, clipped to its margins: a split one's only at the left.
        let (top, bottom) = (margins.top, height - margins.bottom);
        let end = if self.kind == Kind::Split { width } else { width - margins.right };
        let clip = div().absolute().overflow_hidden().left(px(margins.left as f32)).top(px(top as f32));
        let mut content = clip.w(px((end - margins.left).max(0) as f32)).h(px((bottom - top).max(0) as f32));
        let middle = |size: i32| (bottom - top) / 2 - size / 2;
        let at = |x: i32, y: i32| div().absolute().left(px(x as f32)).top(px(y as f32));
        let mut x = 0;
        let mut gap = 0;
        for shown in self.left_icons {
            x += gap;
            content = content.child(at(x, middle(shown.size)).child(shown.element));
            x += shown.size;
            gap = self.icon_gap;
        }
        if !self.text.is_empty() && room > 0 {
            x += if x > 0 { ICON_TEXT_GAP } else { 0 };
            let measure = |text: &str| f32::from(java_string_width(text, &font, size, window)) as i32;
            let text = SharedString::from(cut_text(&self.text, room, &measure));
            // `drawText`: in the middle of its room, as wide as the graphics say, on the baseline of a label as high as the whole
            // component.
            let drawn = f32::from(integer_string_width(&text, &font, size, window));
            let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
            let left = x + ((room as f32 - drawn) / 2.).max(0.) as i32;
            content = content.child(match runs {
                // An HTML text is wrapped to the width that its source, cut as other texts are, would take. The baseline is that of
                // a label with its lines.
                Some(runs) => {
                    let least = wrapped_text::least_width(runs.iter().map(|run| (run.text.as_ref(), &run.font)), size, window);
                    let wide = drawn.max(least);
                    let lines = wrapped_text::layout(&runs, wide, size, false, window, cx);
                    // `SwingUtilities.layoutCompoundLabel`.
                    let y = (height + border.top + border.bottom) / 2 - wrapped_text::height(&lines) as i32 / 2;
                    at(left, y - border.top - top).child(WrappedText::new(runs, wide, size).laid_out(lines))
                }
                None => {
                    let baseline = metrics.label_baseline(0, height + border.top + border.bottom) - border.top - top;
                    at(left, 0)
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_size(size)
                        .text_color(if self.enabled { foreground } else { window_theme::disabled_foreground(theme) })
                        .child(text)
                }
            });
            x += room;
        }
        gap = ICON_TEXT_GAP;
        for shown in self.right_icons {
            x += gap;
            content = content.child(at(x, middle(shown.size)).child(shown.element));
            x += shown.size;
            gap = self.icon_gap;
        }
        let chevron = || icon(icons::general::CHEVRON_DOWN);
        match self.kind {
            Kind::Combo { chevron: true } => content = content.child(at(x + BEFORE_CHEVRON_GAP, middle(CHEVRON)).child(chevron())),
            Kind::Combo { chevron: false } => {}
            Kind::Split => {
                let whole = |edges: Edges<Pixels>| edges.map(|edge| f32::from(*edge) as i32);
                let separator = whole(split_dropdown::separator_margin(theme));
                let right = whole(split_dropdown::right_part_margin(theme));
                x += whole(split_dropdown::left_part_margin(theme)).right + separator.left;
                let color =
                    if self.enabled { split_dropdown::separator_color(theme) } else { Some(window_theme::disabled_foreground(theme)) };
                let line = at(x, separator.top - top).w(px(SEPARATOR as f32)).h(px((height - separator.top - separator.bottom) as f32));
                content = content.children(color.map(|color| line.bg(color)));
                x += SEPARATOR + separator.right + right.left;
                let y = right.top + (height - right.top - right.bottom) / 2 - CHEVRON / 2 - top;
                content = content.child(at(x, y).child(chevron()));
            }
        }

        let split = self.kind == Kind::Split;
        let whole: Stateful<Div> = div()
            .id(self.id.clone())
            .relative()
            .flex_none()
            .w(px((width + border.left + border.right) as f32))
            .h(px((height + border.top + border.bottom) as f32))
            .when_some(self.row, |whole, row| whole.self_start().mt(px(((row - height - border.top - border.bottom) / 2) as f32)))
            .group(group)
            .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .child(inner.child(content))
            // A click doesn't focus it, nor drag the window, if it does something.
            .when(self.on_click.is_some(), |whole| {
                whole
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_any_mouse_down(|_, window, _| window.prevent_default())
            })
            .when_some(focus.as_ref(), |whole, focus| {
                let (on_click, on_expand) = (on_click.clone(), on_expand);
                whole.track_focus(focus).on_key_down(move |event, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "down" if split => on_expand(window, cx),
                        "down" | "space" | "enter" => on_click(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                })
            })
            // gpui makes a click of a key that is let go, which was one as it was pressed.
            .when(!split, |whole| {
                crate::popup_window::opens_popup(whole.on_click(move |event, window, cx| {
                    if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                        on_click(window, cx)
                    }
                }))
            });
        match self.tooltip {
            Some(tooltip) => tooltip.install_on(whole, ElementId::from((self.id, "tooltip")), window, cx),
            None => whole,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Render, TestAppContext, point};

    use super::*;

    #[test]
    fn cut_keeps_four_characters() {
        let measure = |text: &str| text.chars().count() as i32 * 10;
        assert_eq!(cut_text("master", 100, &measure), "master");
        assert_eq!(cut_text("master", 50, &measure), "mast...");
        assert_eq!(cut_text("Current File", 90, &measure), "Curren...");
        assert_eq!((least_text_width("main", &measure), least_text_width("master", &measure)), (40, 70));
    }

    /// Both kinds in a column, enabled or not. Says what was clicked.
    struct Shown(Rc<RefCell<Vec<String>>>, bool);

    impl Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let say = |what: &'static str| {
                let said = self.0.clone();
                move |bounds: &Bounds<Pixels>, _: &mut Window, _: &mut App| {
                    said.borrow_mut().push(format!("{what} {}", f32::from(bounds.origin.y)))
                }
            };
            let border = Edges { left: px(5.), right: px(5.), top: px(4.), bottom: px(4.) };
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(ToolbarCombo::button("combo", "Jolt").width(100).border(border).enabled(self.1).takes_focus().on_click(say("combo")))
                .child(
                    ToolbarCombo::split("split", "Jolt")
                        .width(100)
                        .enabled(self.1)
                        .takes_focus()
                        .on_click(say("action"))
                        .on_expand(say("expand")),
                )
        }
    }

    #[gpui::test]
    fn an_html_text_takes_the_room_of_a_plain_one(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (_, mut cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, cx| {
            let [html, plain] = ["<HTML>jolt &amp;<br><b>main</b></HTML>", "jolt & main"].map(|text| ToolbarCombo::button("combo", text));
            assert_eq!(html.plain_text(cx.theme()), "jolt & main");
            assert_eq!(html.preferred_size(window, cx), plain.preferred_size(window, cx));
            assert_eq!(ToolbarCombo::button("combo", "a <b>").plain_text(cx.theme()), "a <b>");
        });
    }

    #[gpui::test]
    fn clicks_and_keys_do_what_their_part_does(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let said = Rc::new(RefCell::new(Vec::new()));
        let (shown, mut cx) = cx.add_window_view(|_, _| Shown(said.clone(), true));
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        let told = || std::mem::take(&mut *said.borrow_mut());
        let split = cx.update(|_, cx| {
            let line = FontMetrics::new(&cx.theme().ui_font_family, cx.theme().ui_font_size, FontWeight::NORMAL, cx).height;
            (CHEVRON.max(line) + 10 + 8) as f32
        });
        // Its border is the button's too; the separator and what is beside it are nothing's.
        for (x, y) in [(2., 2.), (50., 12.), (10., split + 5.), (90., split + 5.), (74., split + 5.)] {
            cx.simulate_click(point(px(x), px(y)), Default::default());
        }
        assert_eq!(told(), ["combo 0", "combo 0", &format!("action {split}"), &format!("expand {split}")]);
        cx.update(|window, cx| window.focus_next(cx));
        cx.simulate_keystrokes("down space enter");
        assert_eq!(told(), ["combo 0"; 3]);
        cx.update(|window, cx| window.focus_next(cx));
        cx.simulate_keystrokes("down space enter");
        assert_eq!(told(), [format!("expand {split}"), format!("action {split}"), format!("action {split}")]);
        shown.update(cx, |shown, cx| {
            shown.1 = false;
            cx.notify()
        });
        cx.run_until_parked_with_frame();
        cx.simulate_click(point(px(50.), px(12.)), Default::default());
        cx.simulate_click(point(px(90.), px(split + 5.)), Default::default());
        cx.simulate_keystrokes("down");
        assert!(told().is_empty(), "a disabled one does nothing");
    }
}
