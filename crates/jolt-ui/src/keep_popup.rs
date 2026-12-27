// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/KeepPopupOnPerform.java
// - platform/platform-impl/src/com/intellij/openapi/actionSystem/impl/Utils.kt (isKeepPopupOpen)
// - platform/platform-impl/src/com/intellij/ui/popup/ActionPopupStep.java (updateStepItems)
// - platform/platform-impl/src/com/intellij/ui/plaf/beg/BegMenuItemUI.java (doClick, registerMultiChoiceSupport)

//! Menus and list popups that stay open while their toggles are turned on and off.

use std::rc::Rc;

use gpui::{App, Context, Modifiers, SharedString};

use crate::UiSettings;

/// Whether performing an action leaves its popup open (`KeepPopupOnPerform`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepPopup {
    Never,
    /// A click with Ctrl, or Command on macOS, held does.
    IfRequested,
    /// As [`KeepPopup::IfRequested`], and any choice while the option is on.
    IfPreferred,
}

impl KeepPopup {
    /// The mode of the action `id`: a toggle is `IfPreferred` (`ToggleAction`) unless its class says otherwise.
    pub fn of(id: &str, is_toggle: bool) -> Self {
        /// The toggles that call `setKeepPopupOnPerform(IfRequested)`.
        const IF_REQUESTED: &[&str] = &[
            "ToolWindowShowNamesAction",
            "ToggleContentUiTypeMode",
            "ToggleFindInSelection",
            "TogglePresentationAssistantAction",
            "ViewStatusBar",
            "ViewToolButtons",
            "ViewToolBar",
            "ViewNewToolbarAction",
            "ViewObsoleteNavBarAction",
            "ViewObsoleteToolbarAction",
            "NavBarLocationTop",
            "NavBarLocationBottom",
            "NavBarLocationHide",
            "ShowMembersInNavigationBar",
            "SearchContext.Anywhere",
            "SearchContext.InComments",
            "SearchContext.InStringLiterals",
            "SearchContext.ExceptComments",
            "SearchContext.ExceptStringLiterals",
            "SearchContext.ExceptCommentsAndStringLiterals",
        ];
        /// Those that call it with `Never` (`ToolWindowViewModeAction`, `AnnotateToggleAction`).
        const NEVER: &[&str] = &["Annotate", "DockPinnedMode", "DockUnpinnedMode", "UndockMode", "FloatMode", "WindowMode"];
        /// How the ids start of items with a check mark that aren't toggles (`TextDiffViewerUtil.ComboBoxSettingAction`).
        const CHOICES: &[&str] = &["Diff.IgnorePolicy.", "Diff.HighlightPolicy."];
        // `ChangeMainMenuModeAction`.
        let changes_menu = id.starts_with(crate::menu_bar::CHANGE_MODE);
        match id {
            _ if CHOICES.iter().any(|start| id.starts_with(start)) => Self::Never,
            _ if !is_toggle || NEVER.contains(&id) => Self::Never,
            _ if changes_menu || IF_REQUESTED.contains(&id) => Self::IfRequested,
            _ => Self::IfPreferred,
        }
    }

    /// `Utils.isKeepPopupOpen`, where `clicked` has the modifiers of the click that performs the action; none
    /// for a key.
    pub fn stays(self, clicked: Option<Modifiers>, cx: &App) -> bool {
        // `UIUtil.isControlKeyDown`.
        let requested = clicked.is_some_and(|modifiers| if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control });
        match self {
            Self::Never => false,
            Self::IfRequested => requested,
            Self::IfPreferred => requested || UiSettings::get(cx).keep_popups_for_toggles,
        }
    }
}

/// What a popup that stays open for its toggles needs from its owner: how an item is performed, and the entries as
/// they are afterwards, none once there is nothing to show them for. A popup without it closes as anything is chosen.
pub struct Toggles<E> {
    perform: Rc<dyn Fn(SharedString, &mut App)>,
    entries: Rc<dyn Fn(&mut App) -> Option<Vec<E>>>,
}

impl<E> Clone for Toggles<E> {
    fn clone(&self) -> Self {
        Self { perform: self.perform.clone(), entries: self.entries.clone() }
    }
}

impl<E: 'static> Toggles<E> {
    pub fn new(perform: impl Fn(SharedString, &mut App) + 'static, entries: impl Fn(&mut App) -> Option<Vec<E>> + 'static) -> Self {
        Self { perform: Rc::new(perform), entries: Rc::new(entries) }
    }

    /// Performs the item `id`, then hands the popup its entries once all that this changed is up to date.
    pub fn perform<P: 'static>(&self, id: SharedString, set: fn(&mut P, Vec<E>, &mut Context<P>), cx: &mut Context<P>) {
        let toggles = self.clone();
        cx.spawn(async move |popup, cx| {
            cx.update(|cx| (toggles.perform)(id, cx));
            cx.update(|cx| {
                if let Some(entries) = (toggles.entries)(cx) {
                    popup.update(cx, |popup, cx| set(popup, entries, cx)).ok();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_stay_as_their_actions_say() {
        assert_eq!(KeepPopup::of("ProjectView.ShowExcludedFiles", true), KeepPopup::IfPreferred);
        assert_eq!(KeepPopup::of("SearchContext.InComments", true), KeepPopup::IfRequested);
        assert_eq!(KeepPopup::of("FloatMode", true), KeepPopup::Never);
        // Not a toggle.
        assert_eq!(KeepPopup::of("$Paste", false), KeepPopup::Never);
    }
}
