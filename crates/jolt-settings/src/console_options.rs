// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/ide-core-impl/src/com/intellij/openapi/editor/ex/EditorSettingsExternalizable.java (isUseSoftWraps of a place).

//! The options that all consoles have together.

use gpui::App;

use crate::app_flags::{self, AppFlag};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleOption {
    /// `SoftWrapAppliancePlaces.CONSOLE`: long lines go on in the next row.
    SoftWraps,
}

impl AppFlag for ConsoleOption {
    const ALL: &'static [Self] = &[Self::SoftWraps];

    fn key(self) -> &'static str {
        match self {
            Self::SoftWraps => "USE_SOFT_WRAPS.CONSOLE",
        }
    }

    fn is_on_at_first(self) -> bool {
        false
    }
}

impl ConsoleOption {
    pub fn is_on(self, cx: &App) -> bool {
        app_flags::is_on(self, cx)
    }

    pub fn toggle(self, cx: &mut App) {
        app_flags::set(self, !self.is_on(cx), cx);
    }
}
