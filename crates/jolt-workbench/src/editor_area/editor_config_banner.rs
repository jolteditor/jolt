// Copyright 2000-2022 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// plugins/editorconfig/backend/src/configmanagement/editor/EditorConfigEditorNotificationProvider.java in intellij-community.

//! The banner over an `.editorconfig` file of a project that doesn't use them.

use gpui::App;
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_config::{self, FILE_NAME};

pub(super) fn shows(path: &MachinePath, root: &MachinePath) -> bool {
    path.file_name().is_some_and(|name| name == FILE_NAME) && !editor_config::is_enabled(root)
}

/// The banner over the editor of the group `side`, for the project in `root`.
pub(super) fn banner(root: MachinePathBuf, side: usize) -> EditorNotificationPanel {
    let text = "EditorConfig support is disabled for the project";
    EditorNotificationPanel::new(format!("editor-config-banner-{side}"), Status::Warning, text)
        .link("Enable", move |_, _, cx: &mut App| editor_config::set_enabled(&root, true, cx))
        // The Code Style page, which is empty.
        .unported_link("Open settings")
}
