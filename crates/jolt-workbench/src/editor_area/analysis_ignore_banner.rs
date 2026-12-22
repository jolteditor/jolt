// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreEditorNotificationProvider.kt.

//! The banner over an `.analysisignore` file that says what the file does, until it is closed once.

use std::path::Path;

use gpui::{App, BorrowAppContext as _, IntoElement};
use jolt_settings::AppProperties;
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};

use crate::analysis_ignore::FILE_NAME;

const DISMISSED_KEY: &str = "analysis.ignore.banner.dismissed";

/// Whether the banner was closed, in any project (`BANNER_DISMISSED_KEY`).
pub(super) struct Dismissed(bool);

impl gpui::Global for Dismissed {}

/// Reads whether the banner was closed in an earlier run.
pub(super) fn init(cx: &mut App) {
    if !cx.has_global::<Dismissed>() {
        cx.set_global(Dismissed(AppProperties::get(DISMISSED_KEY).and_then(|value| value.as_bool()).unwrap_or(false)));
    }
}

pub(super) fn shows(path: &Path, cx: &App) -> bool {
    path.file_name().is_some_and(|name| name == FILE_NAME) && cx.try_global::<Dismissed>().is_some_and(|dismissed| !dismissed.0)
}

/// The banner over the editor of the group `side`, `tabs_above` it or not, below another unless it
/// is the `first`.
pub(super) fn render(side: usize, tabs_above: bool, first: bool) -> impl IntoElement + use<> {
    let text = format!("Patterns listed in {FILE_NAME} are excluded from analysis and search. Version control is not affected.");
    EditorNotificationPanel::new(format!("analysis-ignore-banner-{side}"), Status::Warning, text)
        .tabs_above(tabs_above)
        .place(first, true)
        .on_close(|_, _, cx| {
            AppProperties::set(DISMISSED_KEY, true.into());
            cx.update_global::<Dismissed, _>(|dismissed, _| dismissed.0 = true);
        })
}
