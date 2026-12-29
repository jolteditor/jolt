// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/ForcedSoftWrapsNotificationProvider.java.

//! The banner over a file whose lines are wrapped because some are very long.

use gpui::{App, BorrowAppContext as _, Entity};
use jolt_editor::Editor;
use jolt_settings::AppProperties;
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_ui::popup_menu::ActionTexts;

const DISABLED_KEY: &str = "disable.forced.soft.wraps.notification";

/// Whether it isn't to show again (`DISABLED_NOTIFICATION_KEY`).
pub(super) struct Disabled(bool);

impl gpui::Global for Disabled {}

/// Reads what was chosen in an earlier run.
pub(super) fn init(cx: &mut App) {
    if !cx.has_global::<Disabled>() {
        cx.set_global(Disabled(AppProperties::get(DISABLED_KEY).is_some_and(|value| value == true)));
    }
}

pub(super) fn shows(editor: &Entity<Editor>, cx: &App) -> bool {
    cx.try_global::<Disabled>().is_some_and(|disabled| !disabled.0) && editor.read(cx).wraps_by_force(cx)
}

/// The banner over `editor` in the group `side`.
pub(super) fn banner(editor: &Entity<Editor>, side: usize, cx: &App) -> EditorNotificationPanel {
    let text = |key: &str| ActionTexts::message("messages.EditorBundle", key, &[], cx).unwrap_or_default();
    let editor = editor.downgrade();
    EditorNotificationPanel::new(format!("forced-wraps-banner-{side}"), Status::Warning, text("forced.soft.wrap.message"))
        .link(text("notification.hide.message"), move |_, _, cx| _ = editor.update(cx, Editor::forget_forced_wraps))
        .link(text("notification.dont.show.again.message"), |_, _, cx| {
            AppProperties::set(DISABLED_KEY, true.into());
            cx.update_global::<Disabled, _>(|disabled, _| disabled.0 = true);
        })
}
