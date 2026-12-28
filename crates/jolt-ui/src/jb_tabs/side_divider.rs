// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-api/src/com/intellij/ui/tabs/impl/TabSideSplitter.java in intellij-community.

//! The invisible divider at the edge of a column of tabs, which changes how wide the column can get.

use gpui::{App, ElementId};

use crate::current_theme::editor_tabs;
use crate::splitter::{DividerMove, DividerZone};

/// `TabSideSplitter`, for a column `column` wide at the left or right of something `room` wide. `set_limit` is told how wide the column
/// may be (`setSideTabsLimit`).
pub fn side_divider(
    id: impl Into<ElementId>,
    column: f32,
    room: f32,
    at_right: bool,
    set_limit: impl Fn(f32, DividerMove, &mut App) + 'static,
) -> DividerZone {
    // `JBTabsImpl.doLayout`: where the labels' rectangle ends, a pixel before the left ones do.
    let x = if at_right { room - column } else { column - f32::from(editor_tabs::TOP_BORDER) };
    let minimum = editor_tabs::SIDE_TABS_MINIMUM.min(room / 2.);
    DividerZone::beside(id, gpui::px(x), minimum, move |proportion, by, cx| set_limit(limit(proportion, room, at_right), by, cx))
}

/// `setProportion`.
fn limit(proportion: f32, room: f32, at_right: bool) -> f32 {
    let first = (proportion * room).max(editor_tabs::SIDE_TABS_MINIMUM).floor();
    if at_right { room - first } else { first }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neither_the_tabs_nor_the_rest_get_too_narrow() {
        assert_eq!((limit(0.301, 400., false), limit(0.301, 400., true)), (120., 280.));
        assert_eq!((limit(0.1, 400., false), limit(0.1, 400., true)), (75., 325.));
    }
}
