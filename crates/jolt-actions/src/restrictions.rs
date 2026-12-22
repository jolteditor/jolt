// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ShortcutRestrictions.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ActionShortcutRestrictionsImpl.java

/// Which shortcuts an action can be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutRestrictions {
    pub allow_changing: bool,
    pub allow_keyboard_shortcut: bool,
    pub allow_keyboard_second_stroke: bool,
}

impl ShortcutRestrictions {
    /// `getForActionId`.
    pub fn for_action(id: &str) -> Self {
        let restrict = |allow_changing, allow_keyboard_shortcut, allow_keyboard_second_stroke| Self {
            allow_changing,
            allow_keyboard_shortcut,
            allow_keyboard_second_stroke,
        };
        match id {
            id if id.starts_with("Swing-") => restrict(true, true, false),
            // A single click of the mouse only.
            "EditorAddOrRemoveCaret"
            | "EditorCreateRectangularSelection"
            | "EditorAddRectangularSelectionOnMouseDrag"
            | "EditorCreateRectangularSelectionOnMouseDrag" => restrict(true, false, false),
            "ExpandLiveTemplateByTab" => restrict(false, false, false),
            _ => restrict(true, true, true),
        }
    }
}
