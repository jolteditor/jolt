// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/actions/impl/SetEditorSettingsActionGroup.kt
// - platform/diff-impl/src/com/intellij/diff/impl/DiffRequestProcessor.java (ShowActionGroupPopupAction)
// - platform/diff-impl/src/com/intellij/diff/tools/util/text/TextDiffProviderBase.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/TextDiffViewerUtil.java

//! The popup of the settings button in a comparison's toolbar: what counts as a difference, what is marked in it, and
//! what its sides show. And the one of a shortcut, with most of the same.

use gpui::{App, Bounds, Context, Pixels, SharedString, WeakEntity, Window, point, px};
use jolt_settings::{BreadcrumbsPlacement, HighlightPolicy, IgnorePolicy, TextDiffSettings};
use jolt_ui::list_popup::{ListEntry, PopupChain, from_menu, shown_icons};
use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, MenuEntry, MenuIcon, MenuItem, present};

use super::ClipboardDiff;
use super::menus::{
    ACTIONS_BUNDLE, ALIGN_CHANGES, COLLAPSE_UNCHANGED, DIFF_BUNDLE, SYNCHRONIZE_SCROLLING, appearance_toggles, breadcrumbs_items, message,
    settings_items, toggle, two_side_items,
};

/// `ActionPlaces.DIFF_RIGHT_TOOLBAR`.
const PLACE: &str = "DiffRightToolbar";
/// `SetEditorSettingsActionGroup.AppearanceGroup`, which has no id there.
const APPEARANCE: &str = "Diff.Appearance";
/// `DiffRequestProcessor.DiffToolToggleAction` of `UnifiedDiffTool`, which has no id either.
const UNIFIED_VIEWER: &str = "Diff.UnifiedViewer";
/// What the ids of the policies' items start with (`ComboBoxSettingAction.MyAction`, which has none).
const IGNORE: &str = "Diff.IgnorePolicy.";
const HIGHLIGHT: &str = "Diff.HighlightPolicy.";
/// How far in from the button's left the popup is (`showUnderneathOf`).
const UNDERNEATH_X: Pixels = px(2.);

impl ClipboardDiff {
    /// Shows the popup of the comparison `diff` under its button.
    pub(super) fn show_settings(diff: &WeakEntity<Self>, button: &Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let origin = window.bounds().origin + point(button.left() + UNDERNEATH_X, button.bottom());
        let entries = Self::entries_of(diff, Self::settings_entries);
        let popup = PopupChain::open_groups(entries, origin, window, Self::chooser(diff), cx);
        diff.update(cx, |diff, _| diff.settings_popup = Some(popup)).ok();
    }

    /// `DiffRequestProcessor.ShowActionGroupPopupAction`: shows what can be chosen in the middle of the comparison.
    pub(super) fn show_actions(diff: &WeakEntity<Self>, window: &mut Window, cx: &mut App) {
        let Some(bounds) = diff.upgrade().map(|diff| diff.read(cx).bounds.get()) else { return };
        let owner = Bounds::new(window.bounds().origin + bounds.origin, bounds.size);
        let entries = Self::entries_of(diff, |diff, _, cx| diff.popup_entries(cx));
        let title = message(DIFF_BUNDLE, "diff.actions", &[], cx);
        let popup = PopupChain::open_groups_over(title, entries, owner, window, Self::chooser(diff), cx);
        diff.update(cx, |diff, _| diff.settings_popup = Some(popup)).ok();
    }

    fn entries_of(
        diff: &WeakEntity<Self>,
        entries: impl Fn(&Self, Option<&str>, &App) -> Vec<MenuEntry> + 'static,
    ) -> impl Fn(Option<&str>, &App) -> Vec<ListEntry> + 'static {
        let diff = diff.clone();
        move |group, cx| {
            let entries = diff.upgrade().map(|diff| entries(diff.read(cx), group, cx)).unwrap_or_default();
            shown_icons(from_menu(entries), cx)
        }
    }

    fn chooser(diff: &WeakEntity<Self>) -> impl Fn(SharedString, &mut App) + 'static {
        let diff = diff.clone();
        move |id, cx| {
            let Some(diff) = diff.upgrade() else { return };
            cx.with_window(diff.entity_id(), |window, cx| diff.update(cx, |diff, cx| diff.choose_setting(&id, window, cx)));
        }
    }

    /// `DiffRequestProcessor.collectPopupActions` with the viewers' `createPopupActions`.
    fn popup_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let viewer = self.viewer.read(cx);
        // `MyChangeDiffToolActionGroup`: the viewers but this one.
        let unified = MenuItem { unported: true, ..MenuItem::new(UNIFIED_VIEWER, message(DIFF_BUNDLE, "unified.viewer", &[], cx)) };
        let mut entries = vec![MenuEntry::Item(unified), MenuEntry::Separator];
        entries.extend(policy_items(viewer.highlight_policy(), viewer.settings(cx), cx));
        if !viewer.is_one_sided() {
            entries.push(MenuEntry::Separator);
            entries.extend(settings_items(true, viewer.settings(cx), cx));
        }
        // `ShowActionGroupPopupAction` has its popup leave out what can't be chosen now (`showDisabledActions`).
        entries.retain(|entry| !matches!(entry, MenuEntry::Item(item) if !item.enabled));
        entries
    }

    /// `SetEditorSettingsActionGroup.getChildren`, or those of its group `group`.
    fn settings_entries(&self, group: Option<&str>, cx: &App) -> Vec<MenuEntry> {
        let viewer = self.viewer.read(cx);
        let settings = viewer.shown_settings(cx);
        if group == Some(APPEARANCE) {
            let mut entries = appearance_toggles(settings, cx);
            entries.push(MenuEntry::Header(message(ACTIONS_BUNDLE, "group.EditorBreadcrumbsSettings.text", &[], cx)));
            entries.extend(breadcrumbs_items(settings, cx));
            return entries;
        }
        let mut entries = if viewer.is_one_sided() { Vec::new() } else { two_side_items(viewer.settings(cx), cx) };
        entries.extend(present(ActionGroups::entries_at("Diff.DiffModes", PLACE, cx), &|item| {
            // `MoveDiffEditorAction`: for a comparison in a tab.
            item.enabled = item.id == "Vcs.Diff.ShowDiffInNewWindow" && !self.in_dialog;
            item.enabled
        }));
        entries.extend(policy_items(viewer.highlight_policy(), viewer.settings(cx), cx));
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(MenuItem {
            submenu: Some(appearance_toggles(settings, cx)),
            ..MenuItem::new(APPEARANCE, message(DIFF_BUNDLE, "settings.appearance", &[], cx))
        }));
        let help = jolt_icons::action_icon("AllIcons.Actions.Help").map_or(MenuIcon::None, |icon| MenuIcon::Path(icon.into()));
        entries.push(MenuEntry::Item(MenuItem {
            icon: help,
            shortcut: ActionShortcuts::text("ContextHelp", cx).map(Into::into),
            unported: true,
            // `ContextHelpAction.update`: outside the main menu, the help buttons' text (CommonBundle `button.help`).
            ..MenuItem::new("ContextHelp", "Help")
        }));
        entries
    }

    /// Does what an item of this popup, or one of the settings in the context menus, says.
    pub(super) fn choose_setting(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let settings = self.viewer.read(cx).settings(cx);
        let changed = if id == SYNCHRONIZE_SCROLLING {
            TextDiffSettings { sync_scroll: !settings.sync_scroll, ..settings }
        } else if id == ALIGN_CHANGES {
            TextDiffSettings { align_changes: !settings.align_changes, ..settings }
        } else if id == COLLAPSE_UNCHANGED {
            // `ToggleExpandByDefaultAction.setSelected`: other comparisons don't follow.
            let expand_by_default = !settings.expand_by_default;
            self.viewer.update(cx, |viewer, cx| viewer.expand_unchanged(expand_by_default, cx));
            TextDiffSettings { expand_by_default, ..settings }
        } else if let Some(breadcrumbs) = BreadcrumbsPlacement::ALL.into_iter().find(|placement| placement.action() == id) {
            TextDiffSettings { breadcrumbs, ..settings }
        } else if let Some(name) = id.strip_prefix(IGNORE) {
            let ignore = IgnorePolicy::ALL.into_iter().find(|policy| policy.name() == name);
            TextDiffSettings { ignore: ignore.unwrap_or(settings.ignore), ..settings }
        } else if let Some(name) = id.strip_prefix(HIGHLIGHT) {
            let Some(highlight) = HighlightPolicy::ALL.into_iter().find(|policy| policy.name() == name) else { return };
            let is_new = self.viewer.update(cx, |viewer, cx| viewer.set_highlight_policy(highlight, cx));
            // `TextDiffSettings.highlightPolicy`'s setter: "do not persist confusing value as new default".
            let kept = if is_new && highlight != HighlightPolicy::DoNotHighlight { highlight } else { settings.highlight };
            TextDiffSettings { highlight: kept, ..settings }
        } else {
            self.viewer.update(cx, |viewer, cx| viewer.toggle_option(id, window, cx));
            return;
        };
        if changed != settings {
            changed.set(cx);
            jolt_settings::save(cx);
        }
        cx.notify();
    }
}

/// `TextDiffProviderBase.getDiffSettingsActions`.
fn policy_items(highlight: HighlightPolicy, settings: TextDiffSettings, cx: &App) -> Vec<MenuEntry> {
    let text = |key: &str| message(DIFF_BUNDLE, key, &[], cx);
    let chosen = settings.ignore;
    let mut entries = vec![MenuEntry::Header(text("option.ignore.policy.group.name"))];
    entries.extend(
        IgnorePolicy::ALL
            .map(|policy| MenuEntry::Item(toggle(format!("{IGNORE}{}", policy.name()), text(policy.text_key()), policy == chosen))),
    );
    entries.push(MenuEntry::Header(text("option.highlighting.policy.group.name")));
    entries.extend(
        HighlightPolicy::ALL
            .map(|policy| MenuEntry::Item(toggle(format!("{HIGHLIGHT}{}", policy.name()), text(policy.text_key()), policy == highlight))),
    );
    entries
}
