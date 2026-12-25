// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/list/targetPopup.kt
// - platform/platform-impl/src/com/intellij/ui/list/TargetPresentationRenderer.kt
// - platform/platform-impl/src/com/intellij/ui/list/TargetPresentationMainRenderer.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/GotoTargetRendererNew.kt
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/GotoTargetHandler.java

//! The list of places that a name leads to, when there are several.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{App, Context, Entity, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_editor::Editor;
use jolt_ui::colored_text::{CellFont, ICON_SIZE, ICON_TEXT_GAP, TEXT_BORDER};
use jolt_ui::form_layout::box_layout_top;
use jolt_ui::list_popup::{CustomRow, ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::text_metrics::{java_string_width, java_text_width};
use jolt_ui::title_panel::TitlePanel;
use jolt_ui::{ActiveTheme as _, FontMetrics};

use crate::editor_area::EditorArea;

/// `TargetPresentationRenderer.mySpacerComponent`: an empty panel, as wide as its border and its
/// `FlowLayout`'s gaps at both sides.
const SPACER: f32 = 2. * 2. + FLOW_GAPS;
/// 5 before and after, and above and below.
const FLOW_GAPS: f32 = 2. * 5.;
/// `LcrRow`'s gap between its cells (`DEFAULT_GAP`).
const LCR_GAP: f32 = 6.;
/// How much taller than its tallest cell a `listCellRenderer` row without a height is.
const LCR_ROW_EXTRA: i32 = 2;

/// Which renderer draws the rows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TargetRows {
    /// `TargetPresentationRenderer`, as `buildTargetPopup` uses it.
    Declarations,
    /// `GotoTargetRendererNew`.
    Implementations,
}

/// `TargetPresentation`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TargetPresentation {
    pub icon: &'static str,
    pub text: String,
    pub container: Option<String>,
    pub location: Option<String>,
    pub location_icon: Option<&'static str>,
}

/// Shows the list at `mouse`, or at the caret of `editor`; `choose` gets the place in `targets` of the one chosen,
/// or none for the button that opens them all in the Find tool window, which implementations have.
pub(crate) fn show(
    area: &mut EditorArea,
    editor: &Entity<Editor>,
    title: SharedString,
    rows: TargetRows,
    targets: &[TargetPresentation],
    mouse: Option<gpui::Point<gpui::Pixels>>,
    choose: impl Fn(&mut EditorArea, Option<usize>, &mut Window, &mut Context<EditorArea>) + 'static,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let (position, line_top) = {
        let editor = editor.read(cx);
        mouse.map_or_else(|| (editor.popup_position(cx), Some(editor.popup_line_top(cx).into())), |mouse| (mouse, None))
    };
    let could_pin = rows == TargetRows::Implementations;
    let style = ListStyle {
        speed_search: true,
        above: line_top,
        chooser: true,
        html_title: could_pin,
        movable: could_pin,
        could_pin,
        ..ListStyle::default()
    };
    let button = if could_pin { TitlePanel::button_width(window, cx) } else { 0. };
    let list_width = Rc::new(Cell::new(TitlePanel::new(title.clone(), true).html(could_pin).preferred_width(window, cx) + button));
    let entries = targets.iter().enumerate().map(|(index, target)| {
        // `speedSearchText`, and `GotoTargetHandler`'s filter without the container.
        let text = match &target.container {
            Some(container) if rows == TargetRows::Declarations => format!("{} {container}", target.text),
            _ => target.text.clone(),
        };
        ListEntry::Item(ListItem { custom: Some(row(target, rows, &list_width, window, cx)), ..ListItem::new(index.to_string(), text) })
    });
    let entries = entries.collect();
    let choose = move |area: &mut EditorArea, id: SharedString, window: &mut Window, cx: &mut Context<EditorArea>| {
        if id == jolt_ui::list_popup::PIN {
            choose(area, None, window, cx);
        } else if let Ok(index) = id.parse() {
            choose(area, Some(index), window, cx);
        }
    };
    ContextMenu::show_list_with(area, |area| &mut area.context_menu, Some(title), entries, position, style, choose, window, cx);
}

/// Where a row's parts are.
struct Layout {
    /// The name's font.
    font: CellFont,
    height: i32,
    /// The left insets of the name in its cell, and the room after it.
    text_x: f32,
    text_width: f32,
    width: f32,
    baseline: i32,
    location_baseline: i32,
    location_width: f32,
    /// The width of each part of the container's text, where they are components of their own.
    container: Option<[f32; 3]>,
    name: f32,
}

/// `TargetPresentationRenderer`'s row in a list that is no popup's.
pub(crate) struct TargetCell {
    target: TargetPresentation,
    layout: Layout,
    list_width: Rc<Cell<f32>>,
}

impl TargetCell {
    /// `list_width` tells the width of the rows, which a longer one is cut off at.
    pub fn new(target: TargetPresentation, list_width: &Rc<Cell<f32>>, window: &Window, cx: &App) -> Self {
        let layout = measure(&target, TargetRows::Declarations, CellFont::label(cx.theme().ui_font_size, cx), window, cx);
        Self { target, layout, list_width: list_width.clone() }
    }

    pub fn width(&self) -> f32 {
        self.layout.width
    }

    pub fn height(&self) -> f32 {
        self.layout.height as f32
    }

    pub fn painter(self: &Rc<Self>, row: &jolt_ui::jb_list::ListRow) -> jolt_ui::tree::CellPainter {
        let (cell, is_selected, is_focused) = (self.clone(), row.is_selected, row.is_focused);
        Rc::new(move |_, cx| {
            let selection = is_selected.then(|| jolt_ui::jb_list::selection_foreground(cx.theme(), is_focused));
            let width = cell.width().max(cell.list_width.get());
            let content = paint(&cell.target, TargetRows::Declarations, &cell.layout, (0., 0.), width, selection, cx);
            div().flex_none().w(px(width)).h(px(cell.height())).child(content).into_any_element()
        })
    }
}

/// `list_width` is made as wide as the row needs it to be.
fn row(target: &TargetPresentation, rows: TargetRows, list_width: &Rc<Cell<f32>>, window: &Window, cx: &App) -> CustomRow {
    let theme = cx.theme();
    // `JBUI.CurrentTheme.Popup.Selection`.
    let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
    let left_right = f32::from(theme.px("Popup.Selection.leftRightInset", 8));
    let sides = (left_right + f32::from(inner.left), left_right + f32::from(inner.right));
    let layout = measure(target, rows, CellFont::of_editors(cx), window, cx);
    let (target, width, height) = (target.clone(), sides.0 + layout.width + sides.1, layout.height as f32);
    list_width.set(list_width.get().max(width));
    let list_width = list_width.clone();
    let render = move |selected: bool, _: &mut Window, cx: &mut App| {
        let selection = selected.then(|| cx.theme().color_or("List.selectionForeground", 0xD1D3D9));
        paint(&target, rows, &layout, sides, list_width.get(), selection, cx)
    };
    CustomRow { height, width, selection: None, inset: None, background: None, render: Rc::new(render) }
}

fn measure(target: &TargetPresentation, rows: TargetRows, font: CellFont, window: &Window, cx: &App) -> Layout {
    let theme = cx.theme();
    let name_metrics = font.metrics(FontWeight::NORMAL, cx);
    let label = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let ui_font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let name_width = |text: &str| java_text_width(text, font.font(), font.size(), window);
    let location = target.location.as_deref().unwrap_or_default();
    let icon_after = if target.location_icon.is_some() { ICON_SIZE } else { 0. };
    let name = name_width(&target.text);
    let container = target.container.as_ref().map(|container| format!(" ({container})"));
    match rows {
        TargetRows::Declarations => {
            let height = f32::from(jolt_ui::current_theme::list::row_height(theme)) as i32;
            let text_x = ICON_SIZE + ICON_TEXT_GAP + TEXT_BORDER;
            // `SimpleColoredComponent.computePreferredSize`.
            let main = (ICON_SIZE as i32).max(name_metrics.height) + 2 * TEXT_BORDER as i32;
            let text_width = name + container.as_deref().map_or(0., name_width);
            let cell = (text_x + text_width + TEXT_BORDER).ceil();
            let location_width = f32::from(java_string_width(location, &ui_font, theme.ui_font_size, window));
            Layout {
                font,
                height,
                text_x,
                text_width: cell - text_x,
                width: cell + SPACER + location_width,
                baseline: name_metrics.colored_component_baseline(height),
                location_baseline: box_layout_top(&[main, FLOW_GAPS as i32, label.height], label.height, height) + label.ascent,
                location_width,
                container: None,
                name,
            }
        }
        TargetRows::Implementations => {
            // `PatchedSimpleColoredComponent`: without a border at its sides.
            // `WideSelectionListUI` makes no row lower than the list's usual ones.
            let least = f32::from(jolt_ui::current_theme::list::row_height(theme)) as i32;
            let height = ((ICON_SIZE as i32).max(name_metrics.height).max(label.height) + LCR_ROW_EXTRA).max(least);
            let parts = target.container.as_deref().map(|container| [" (", container, ")"].map(|part| name_width(part).ceil()));
            let text_width = name.ceil() + parts.map_or(0., |parts| parts.iter().sum());
            let location_width = java_text_width(location, &ui_font, theme.ui_font_size, window).ceil();
            let after = if target.location.is_some() { LCR_GAP + location_width } else { 0. };
            let icon = if target.location_icon.is_some() { LCR_GAP + icon_after } else { 0. };
            // Each text is a pixel lower than centered, on the baseline of the others.
            let cell_height = name_metrics.height + 2 * TEXT_BORDER as i32;
            let baseline = (height - cell_height + 1).div_euclid(2) + name_metrics.colored_component_baseline(cell_height);
            let text_x = ICON_SIZE + LCR_GAP;
            Layout {
                font,
                height,
                text_x,
                text_width,
                width: text_x + text_width + after + icon,
                baseline,
                location_baseline: baseline,
                location_width,
                container: parts,
                name: name.ceil(),
            }
        }
    }
}

/// The row in a list `list_width` wide, inside the insets `left` and `right`; `selection` is its color when it is selected.
fn paint(
    target: &TargetPresentation,
    rows: TargetRows,
    layout: &Layout,
    (left, right): (f32, f32),
    list_width: f32,
    selection: Option<gpui::Hsla>,
    cx: &App,
) -> gpui::AnyElement {
    let theme = cx.theme();
    let width = left + layout.width + right;
    let list = theme.color_or("List.foreground", 0xD1D3D9);
    // `NamedColorUtil.getInactiveTextColor`.
    let gray = theme.color_or("Component.infoForeground", 0x868A91);
    let font = &layout.font;
    let name_metrics = font.metrics(FontWeight::NORMAL, cx);
    let label = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let foreground = selection.unwrap_or(list);
    let location_color = selection.filter(|_| rows == TargetRows::Declarations).unwrap_or(gray);
    let icon_y = ((layout.height as f32 - ICON_SIZE) / 2.).floor();
    let container = target.container.as_ref().map(|container| {
        let parts = [" (", container, ")"].map(str::to_owned);
        let part = |(index, text)| {
            let width = layout.container.map(|widths| widths[index]);
            div().flex_none().when_some(width, |part, width| part.w(px(width))).child(text)
        };
        div().flex().text_color(gray).children(parts.into_iter().enumerate().map(part).collect::<Vec<_>>())
    });
    let location_end = match rows {
        TargetRows::Implementations if target.location_icon.is_some() => right + ICON_SIZE + LCR_GAP,
        // `BoxLayout` shares the room left between the name and the spacer, each of which loses
        // its fraction: together a pixel, at the end.
        TargetRows::Declarations if width < list_width => right + 1.,
        _ => right,
    };
    div()
        .relative()
        .size_full()
        .whitespace_nowrap()
        .child(div().absolute().left(px(left)).top(px(icon_y)).child(jolt_ui::icon(target.icon)))
        .child(
            div()
                .absolute()
                .left(px(left + layout.text_x))
                .top(name_metrics.top_for_baseline(layout.baseline))
                .w(px(layout.text_width))
                .flex()
                .font(font.font().clone())
                .text_size(font.size())
                .line_height(name_metrics.line_height())
                .text_color(foreground)
                .child(div().flex_none().w(px(layout.name)).child(target.text.clone()))
                .children(container),
        )
        .children(target.location.clone().map(|location| {
            div()
                .absolute()
                .right(px(location_end))
                .w(px(layout.location_width))
                .top(label.top_for_baseline(layout.location_baseline))
                .line_height(label.line_height())
                .text_color(location_color)
                .child(location)
        }))
        .children(target.location_icon.map(|icon| div().absolute().right(px(right)).top(px(icon_y)).child(jolt_ui::icon(icon))))
        .into_any_element()
}
