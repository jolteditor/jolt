// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewImpl.java
// - platform/projectView/shared/resources/intellij.platform.projectView.xml
// - platform/platform-impl/src/com/intellij/ide/actions/speedSearch/SpeedSearchAction.kt
// - platform/platform-impl/src/com/intellij/ui/TreeSpeedSearch.java

use super::*;
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuIcon, MenuItem, present};
use jolt_ui::speed_search::SpeedSearchHost as _;

/// The options that turn something on and off.
const TOGGLES: [&str; 13] = [
    "ProjectView.OpenInPreviewTab",
    "ProjectView.AutoscrollToSource",
    "ProjectView.OpenDirectoriesWithSingleClick",
    "ProjectView.AutoscrollFromSource",
    "ProjectView.FoldersAlwaysOnTop",
    "ProjectView.ShowScratchesAndConsoles",
    "ProjectView.CompactDirectories",
    "ViewInplaceComments",
    "ProjectView.ShowExcludedFiles",
    "ProjectView.SortByName",
    "ProjectView.SortByType",
    "ProjectView.SortByTimeDescending",
    "ProjectView.SortByTimeAscending",
];

impl ProjectView {
    /// Whether an option is on; none for one the view doesn't have now.
    fn option_state(&self, id: &str, cx: &App) -> Option<bool> {
        Some(match id {
            "ProjectView.OpenInPreviewTab" => Self::preview_enabled(cx),
            "ProjectView.AutoscrollToSource" => self.single_files,
            "ProjectView.OpenDirectoriesWithSingleClick" => self.single_dirs,
            "ProjectView.AutoscrollFromSource" => self.follow,
            "ProjectView.FoldersAlwaysOnTop" => self.folders_first(),
            "ProjectView.ShowScratchesAndConsoles" if self.pane() == Pane::Project => !self.model.hide_scratches,
            "ProjectView.CompactDirectories" => self.model.compact,
            "ViewInplaceComments" => self.model.details,
            "ProjectView.ShowExcludedFiles" => self.show_excluded(),
            "ProjectView.SortByName" => self.sort() == Sort::Name,
            "ProjectView.SortByType" => self.sort() == Sort::Type,
            "ProjectView.SortByTimeDescending" => self.sort() == Sort::Newest,
            "ProjectView.SortByTimeAscending" => self.sort() == Sort::Oldest,
            _ => return None,
        })
    }

    /// The options the view has now, and whether each is on.
    pub fn toggles(&self, cx: &App) -> Vec<(&'static str, bool)> {
        TOGGLES.into_iter().filter_map(|id| Some((id, self.option_state(id, cx)?))).collect()
    }

    pub fn options(&self, cx: &App) -> Vec<MenuEntry> {
        let mut entries = present(ActionGroups::entries("ProjectView.ToolWindow.SecondaryActions", cx), &|item| {
            let selected = match item.id.as_ref() {
                "ProjectView.FileNesting" if self.pane() == Pane::Project => {
                    item.set_enabled(true);
                    return true;
                }
                "ProjectView.CustomizeTrees" => {
                    item.set_enabled(true);
                    return true;
                }
                _ if item.submenu.is_some() => {
                    item.set_enabled(true);
                    return true;
                }
                id => match self.option_state(id, cx) {
                    Some(selected) => selected,
                    None => return false,
                },
            };
            // ToolwindowPopup override texts from ActionsBundle.
            if let Some(text) = item.text.strip_prefix("Sort by ").or_else(|| item.text.strip_prefix("Show ")) {
                item.text = text.to_owned().into()
            }
            item.set_enabled(true);
            item.icon = if selected { MenuIcon::Checked } else { MenuIcon::Unchecked };
            true
        });
        entries.push(MenuEntry::Separator);
        let mut search = MenuItem::new("SpeedSearch", "Speed Search");
        search.icon = MenuIcon::Path("expui/general/search.svg".into());
        // SpeedSearchAction.update appends ActionsBundle's shortcutTextSuffix to Find.
        search.shortcut = jolt_ui::popup_menu::ActionShortcuts::text("Find", cx).map(|key| format!("{key} or any symbol").into());
        search.enabled = !self.is_empty(cx);
        entries.push(MenuEntry::Item(search));
        entries.push(MenuEntry::Separator);
        entries
    }
    pub fn option(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "ProjectView.FileNesting" => return self.open_nesting(window, cx),
            "SpeedSearch" => return self.tree.update(cx, |tree, cx| tree.start_search("", window, cx)),
            "ProjectView.OpenInPreviewTab" => {
                let enabled = !Self::preview_enabled(cx);
                cx.set_global(jolt_settings::PreviewTabs(enabled));
                jolt_settings::save(cx);
                return;
            }
            "ProjectView.AutoscrollToSource" => self.single_files = !self.single_files,
            "ProjectView.OpenDirectoriesWithSingleClick" => self.single_dirs = !self.single_dirs,
            "ProjectView.AutoscrollFromSource" => {
                self.follow = !self.follow;
                if self.follow
                    && let Some(path) = self.last_active.clone()
                {
                    self.select(&path, cx)
                }
            }
            "ProjectView.FoldersAlwaysOnTop" => self.model.mix_folders = !self.model.mix_folders,
            "ProjectView.ShowScratchesAndConsoles" => {
                self.model.hide_scratches = !self.model.hide_scratches;
                self.save_presentation();
            }
            "ProjectView.CompactDirectories" => {
                if self.model.compact {
                    // Restore the intermediate directories hidden behind each
                    // compact row before resolving its selected descendant.
                    let rows = self.rows.borrow();
                    self.tree.update(cx, |tree, cx| tree.expand_all_of(rows.compacted.keys().cloned(), cx));
                }
                self.model.compact = !self.model.compact;
                self.save_presentation();
            }
            "ViewInplaceComments" => {
                let mut settings = cx.try_global::<jolt_settings::TreePresentation>().cloned().unwrap_or_default();
                settings.file_details = !settings.file_details;
                cx.set_global(settings);
                jolt_settings::save(cx);
                return;
            }
            "ProjectView.ShowExcludedFiles" => self.model.hide_excluded = !self.model.hide_excluded,
            "ProjectView.SortByName" => self.model.sort = Sort::Name,
            "ProjectView.SortByType" => self.model.sort = Sort::Type,
            "ProjectView.SortByTimeDescending" => self.model.sort = Sort::Newest,
            "ProjectView.SortByTimeAscending" => self.model.sort = Sort::Oldest,
            _ => return,
        }
        self.tree.update(cx, |tree, _| tree.set_single_click_dirs(self.single_dirs));
        self.rebuild(cx);
        self.tree.read(cx).reveal_selection(false);
        cx.notify();
    }
}
