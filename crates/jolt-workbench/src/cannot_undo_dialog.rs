// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/CannotUndoReportDialog.kt
// - platform/platform-api/src/com/intellij/ui/SimpleListCellRenderer.java
// - platform/platform-impl/src/com/intellij/ui/dsl/builder/impl/RowImpl.kt (scrollCell)

//! The Cannot Undo dialog: the files that keep a change of several files from being undone.

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render,
    SharedString, Size, Styled as _, WeakEntity, Window, div, px, size,
};
use jolt_ui::dialog::{ConfirmDialog, DialogButton, DialogOptions, DialogWrapper};
use jolt_ui::form_layout::{COMPONENT_GAP, Cell, MEDIUM_ROW_GAP};
use jolt_ui::jb_list::{JbList, ListRow};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::titled_separator::{SEPARATOR_LEFT_INSET, TitledSeparator};
use jolt_ui::{ActiveTheme as _, FontMetrics};
use jolt_util::machine_path::MachinePathBuf;

use crate::dialogs::MESSAGE_ICON as ICON;
use crate::editor_area::EditorArea;

const IDE: &str = "messages.IdeBundle";
/// `UIUtil.getListCellHPadding` and `getListCellVPadding`.
const CELL_X: f32 = 7.;
const CELL_Y: f32 = 1.;
/// A label's gap after its icon (`JLabel.getIconTextGap`).
const ICON_GAP: f32 = 4.;
/// `RowImpl.scrollCell`'s minimum.
const LIST_MINIMUM: Size<f32> = Size { width: 100., height: 60. };

struct CannotUndoDialog {
    /// A line of text, or two (`cannot.undo.error.contains.nonundoable.changes.message`).
    lines: Vec<SharedString>,
    group: SharedString,
    /// What each is called, and where it is.
    files: Vec<(String, MachinePathBuf)>,
    list: Entity<JbList>,
    area: WeakEntity<EditorArea>,
}

impl CannotUndoDialog {
    fn text_height(&self, cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        (metrics.height as usize * self.lines.len()) as f32
    }

    fn label_height(&self, cx: &App) -> f32 {
        COMPONENT_GAP + ICON.max(self.text_height(cx)) + COMPONENT_GAP
    }

    /// The dialog's preferred size, and its least.
    fn sizes(&self, window: &Window, cx: &App) -> (Size<f32>, Size<f32>) {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        let label = ICON + ICON_GAP + self.lines.iter().map(|line| width(line)).fold(0., f32::max);
        let widest = self.files.iter().map(|(name, _)| width(name) + 2. * CELL_X).fold(0., f32::max);
        // The scroll pane's border is a pixel wide.
        let (list_width, list_height) = self.list.read(cx).preferred_viewport_size(widest, cx);
        let group = MEDIUM_ROW_GAP + Cell::label(self.group.clone(), window, cx).height + 2. * COMPONENT_GAP;
        let around = self.label_height(cx) + group + 2. * COMPONENT_GAP;
        let preferred = size(label.max(list_width + 2.), around + (list_height + 2.).max(LIST_MINIMUM.height));
        (preferred, size(label.max(LIST_MINIMUM.width), around + LIST_MINIMUM.height))
    }

    /// `EditSourceOnDoubleClickHandler` and `EditSourceOnEnterKeyHandler`: opens the selected file and
    /// closes the dialog; whether there is one.
    fn open_selected(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((_, file)) = self.list.read(cx).selected().and_then(|row| self.files.get(row)).cloned() else { return false };
        let area = self.area.clone();
        window.remove_window();
        cx.defer(move |cx| {
            let Some(area) = area.upgrade() else { return };
            cx.with_window(area.entity_id(), |window, cx| {
                area.update(cx, |area, cx| area.navigate_to(file, 0, true, window, cx));
            });
        });
        true
    }
}

impl Render for CannotUndoDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let label_height = self.label_height(cx);
        // `layoutCompoundLabel` halves the icon's and the text's height each as an integer.
        let text_top = COMPONENT_GAP as i32 + ICON as i32 / 2 - self.text_height(cx) as i32 / 2;
        let title = Cell::label(self.group.clone(), window, cx);
        let title_height = title.height + 2. * COMPONENT_GAP;
        let line_x = title.width + SEPARATOR_LEFT_INSET;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .h(px(label_height))
                    .flex_none()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(((label_height - ICON) / 2.).floor()))
                            .child(jolt_ui::icon("expui/general/errorDialog.svg").size(px(ICON))),
                    )
                    .children(self.lines.iter().enumerate().map(|(index, line)| {
                        div()
                            .absolute()
                            .left(px(ICON + ICON_GAP))
                            .top(metrics.top_for_baseline(text_top + index as i32 * metrics.height + metrics.ascent))
                            .line_height(metrics.line_height())
                            .whitespace_nowrap()
                            .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                            .child(line.clone())
                    })),
            )
            .child(
                div()
                    .relative()
                    .mt(px(MEDIUM_ROW_GAP))
                    .h(px(title_height))
                    .flex_none()
                    .child(div().absolute().left_0().top(px(COMPONENT_GAP)).child(title.element))
                    .child(
                        div()
                            .absolute()
                            .left(px(line_x))
                            .right_0()
                            .top(px(COMPONENT_GAP + TitledSeparator::line_offset(cx)))
                            .h(px(1.))
                            .bg(theme.color_or("Group.separatorColor", 0x33353B)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .py(px(COMPONENT_GAP))
                    .on_action(cx.listener(|this, _: &ConfirmDialog, window, cx| {
                        if !this.open_selected(window, cx) {
                            cx.propagate();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            if event.click_count == 2 {
                                this.open_selected(window, cx);
                            }
                        }),
                    )
                    .child(self.list.clone()),
            )
    }
}

/// Shows `text` with the `files` it is about, each with what it is called.
pub(crate) fn show(text: &str, files: Vec<(String, MachinePathBuf)>, area: WeakEntity<EditorArea>, window: &mut Window, cx: &mut App) {
    let lines = text.trim_start_matches("<html>").split("<br>").map(|line| line.trim().to_owned().into()).collect();
    let message = |key: &str, cx: &App| ActionTexts::message(IDE, key, &[], cx).unwrap_or_default();
    let (title, group) = (message("cannot.undo.title", cx), message("border.title.problem.files", cx).into());
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let names: Vec<SharedString> = files.iter().map(|(name, _)| name.clone().into()).collect();
    let rows = files.len();
    // `updateListRowHeight` makes the renderer's label as tall as a row, which centers its text.
    let height = (metrics.height as f32 + 2. * CELL_Y).max(f32::from(jolt_ui::current_theme::list::row_height(theme)));
    let (top, line_height) = (metrics.top_for_baseline(metrics.label_baseline(0, height as i32)), metrics.line_height());
    let list = cx.new(|cx| {
        let shown = names.clone();
        let renderer = move |row: &ListRow, _: &mut Window, cx: &mut App| {
            let selected = row.is_selected;
            let Some(name) = shown.get(row.row).cloned() else { return jolt_ui::tree::paint_nothing() };
            let theme = cx.theme();
            let color =
                if selected { jolt_ui::jb_list::list_selection_foreground(theme) } else { theme.color_or("List.foreground", 0xDFE1E5) };
            std::rc::Rc::new(move |_: &mut Window, _: &mut App| {
                let text = div().absolute().left(px(CELL_X)).top(top).line_height(line_height).whitespace_nowrap();
                div().relative().size_full().child(text.text_color(color).child(name.clone())).into_any_element()
            }) as jolt_ui::tree::CellPainter
        };
        let copied = names.clone();
        let mut list = JbList::new(rows, height, renderer, cx).with_default_border().with_text(move |item| copied[item].to_string());
        list.set_cell_width(move |row, window, cx| {
            let row = row.row;
            let theme = cx.theme();
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            names.get(row).map_or(0., |name| f32::from(java_string_width(name, &font, theme.ui_font_size, window)) + 2. * CELL_X)
        });
        list
    });
    let focus = list.read(cx).focus_handle(cx);
    let content = CannotUndoDialog { lines, group, files, list, area };
    let (content_size, minimum) = content.sizes(window, cx);
    let options = DialogOptions {
        content_min_size: Some(minimum),
        buttons: vec![DialogButton::default("OK")],
        focus: Some(focus),
        ..DialogOptions::new(title, cx.new(|_| content), content_size)
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}
