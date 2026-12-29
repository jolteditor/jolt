// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/MainFrame.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/FrameDiffPreview.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/CommitDetailsListPanel.kt (getMinimumSize)
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistoryPanel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/util/VcsLogUiUtil.java (expandToFitToolbar)

//! How the log and a file's history are split, and the least sizes that the dividers keep.

use gpui::prelude::*;
use gpui::{App, Div, Entity, Size, div, px};
use jolt_ui::action_toolbar::MINIMUM_BUTTON_SIZE;
use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use jolt_ui::splitter::{DIVIDER_WIDTH, Splitter};

use crate::change_preview::ChangePreview;
use crate::commit_details_list::CommitDetailsList;

/// The line over a table of commits (`ScrollableContentBorder`). The table itself has no least size: `JBLayeredPane` around it, with
/// the sign that it loads, tells of none.
pub(crate) const TABLE_LEAST_HEIGHT: f32 = 1.;
/// `CommitDetailsListPanel.MIN_SIZE`.
const DETAILS_LEAST: f32 = 20.;

/// The least width and height of a panel with a toolbar `height` high, which is wider (`expandToFitToolbar`).
pub(crate) fn least_with_toolbar(height: f32) -> f32 {
    (height * 1.5).round()
}

/// The least height of something at least `least` high with the commits' details below it if they show.
pub(crate) fn least_with_details(least: f32, shows_details: bool) -> f32 {
    if shows_details { least + DIVIDER_WIDTH + DETAILS_LEAST } else { least }
}

/// A table and the strip over it while its commits are read (`VcsLogUiUtil.installProgress`).
pub(crate) fn with_progress<V: Render>(table: &Entity<V>, progress: &Entity<LoadingDecorator>) -> Div {
    // The table takes the height left in a column.
    let table = div().size_full().flex().flex_col().child(table.clone());
    // Below the line over the table, which is the border around both.
    let progress = div().absolute().top(px(TABLE_LEAST_HEIGHT)).bottom_0().left_0().right_0().child(progress.clone());
    div().relative().flex_1().min_h_0().w_full().child(table).child(progress)
}

/// The strip for [`with_progress`].
pub(crate) fn progress(cx: &mut App) -> Entity<LoadingDecorator> {
    cx.new(|cx| LoadingDecorator::new(LoadingPlace::Top, cx).delay(DEFAULT_DELAY))
}

/// `above`, at least `least` high, and the commits' details (`myDetailsSplitter`).
pub(crate) fn with_details(id: &'static str, above: impl IntoElement, least: f32, details: &Entity<CommitDetailsList>) -> Splitter {
    const PROPORTION: f32 = 0.7;
    Splitter::new(id, true, PROPORTION, above, details.clone()).minimum_sizes(least, DETAILS_LEAST)
}

/// `main`, whose least size is `least`, with the comparison of a change under it or beside it (`FrameDiffPreview`).
pub(crate) fn with_preview(
    id: &'static str,
    at_the_bottom: bool,
    main: impl IntoElement,
    least: Size<f32>,
    preview: &Entity<ChangePreview>,
) -> Splitter {
    const PROPORTION: f32 = 0.7;
    let least = if at_the_bottom { least.height } else { least.width };
    Splitter::new(id, at_the_bottom, PROPORTION, main, preview.clone()).minimum_sizes(least, (MINIMUM_BUTTON_SIZE * 1.5).round())
}
