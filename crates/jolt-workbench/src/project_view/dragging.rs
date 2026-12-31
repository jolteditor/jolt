// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/AbstractProjectViewPane.java (MyDragSource)
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewDragImageUtil.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewDropTarget.java (update)

//! Dragging files and folders in the Project view.

use super::*;
use gpui::IntoElement as _;
use jolt_ui::text_metrics::{FontMetrics, java_string_width};
use jolt_ui::tree::{CellPainter, Dragging, TreeRow, paint_element};

/// `createDragImageRows`: from this many files on, not all are shown.
const SHOWN_FROM: usize = 20;
const SHOWN: usize = 10;

/// How many of the dragged rows the image has, and how many more it says there are. It checks the count only after a row was added:
/// one more is shown than it takes off.
fn shown_rows(count: usize) -> (usize, Option<usize>) {
    if count < SHOWN_FROM { (count, None) } else { (SHOWN + 1, Some(count - SHOWN)) }
}

/// `EmptyIcon.ICON_16` and a `JLabel`'s gap after it.
const ICON: f32 = 16.;
const ICON_GAP: f32 = 4.;

/// `MoreFilesRow`.
fn more_files(count: usize, window: &Window, cx: &App) -> (CellPainter, gpui::Size<f32>) {
    // `label.more.files`, never of a single one here.
    let text: gpui::SharedString = format!("and {count} more files").into();
    let theme = cx.theme();
    let (family, font_size, color) = (theme.ui_font_family.clone(), theme.ui_font_size, tree_theme::foreground(theme));
    let metrics = FontMetrics::new(&family, font_size, gpui::FontWeight::NORMAL, cx);
    let width = f32::from(java_string_width(&text, &jolt_ui::fonts::ui_font(&family), font_size, window));
    let height = (metrics.height as f32).max(ICON);
    let baseline = metrics.label_baseline(0, height as i32);
    let paint: CellPainter = std::rc::Rc::new(move |_, cx| {
        jolt_ui::form::text_at(text.clone(), ICON + ICON_GAP, baseline, font_size, color, cx).into_any_element()
    });
    (paint, gpui::size(ICON + ICON_GAP + width.ceil(), height))
}

/// What can be dragged in the project's tree, and where to. `cell` is a row's cell, whose first fragment is the name.
pub(super) fn dragging(cell: impl Fn(&TreeRow<MachinePathBuf>, f32, &App) -> ColoredCell + 'static) -> Dragging<MachinePathBuf> {
    // The node of the scratches is no folder of the project.
    let is_file = |path: &MachinePathBuf| !path.as_os_str().is_empty();
    Dragging::new(move |mut rows, _| rows.any(is_file), |sources, target, _| !sources.contains(target))
        .with_image(move |rows, window, cx| {
            let height = TreeLayout::from_theme(cx).row_height.max(ColoredCell::preferred_height(cx));
            let (shown, more) = shown_rows(rows.len());
            let mut lines: Vec<_> = rows
                .iter()
                .take(shown)
                .map(|row| {
                    // `setGrayedTextPaintingEnabled(false)`: without the location and the details.
                    let cell = cell(row, height, cx).first_fragments(1);
                    let width = cell.preferred_width(window, cx);
                    (paint_element(cell), gpui::size(width, height))
                })
                .collect();
            lines.extend(more.map(|count| more_files(count, window, cx)));
            lines
        })
        .with_outlined_target()
        .with_files(move |path| is_file(path).then(|| path.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_rows_are_summed_up() {
        assert_eq!(shown_rows(1), (1, None));
        assert_eq!(shown_rows(19), (19, None));
        assert_eq!(shown_rows(20), (11, Some(10)));
        assert_eq!(shown_rows(45), (11, Some(35)));
    }
}
