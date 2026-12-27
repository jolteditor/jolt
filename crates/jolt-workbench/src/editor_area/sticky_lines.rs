// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/ui/StickyLineComponent.kt (its menu)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/actions/StickyLinesConfigureAction.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/actions/StickyLinesDisableAction.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/stickyLines/actions/StickyLinesDisableForLangAction.kt

//! The menu of an editor's sticky lines.

use gpui::{Context, Entity, Pixels, Point, SharedString, Window};
use jolt_editor::{Editor, EditorSettings};
use jolt_syntax::Language;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType};
use jolt_ui::popup_menu::{ActionGroups, ActionTexts, ContextMenu, present};

use super::{EditorArea, TabContent};

const APPLICATION: &str = "messages.ApplicationBundle";
/// The notifications' group.
const GROUP: &str = "Sticky Lines";

const CONFIGURE: &str = "EditorStickyConfigure";
const DISABLE_FOR_LANGUAGE: &str = "EditorStickyLinesDisableForLang";
const DISABLE: &str = "EditorStickyLinesDisable";
pub(super) const ACTIONS: [&str; 3] = [CONFIGURE, DISABLE_FOR_LANGUAGE, DISABLE];

/// `StickyLinesLanguageSupport.supportedLang`: the language to turn them off for.
fn language_of(editor: &Entity<Editor>, cx: &gpui::App) -> Option<&'static Language> {
    editor.read(cx).document().syntax()?.language().of_scopes()
}

impl EditorArea {
    /// The name of the open file's language, if its editor can have sticky lines.
    pub(crate) fn sticky_language(&self, cx: &gpui::App) -> Option<&'static str> {
        let TabContent::Editor(editor) = &self.tabs.get(self.active?)?.content else { return None };
        Some(language_of(editor, cx)?.display_name())
    }

    /// `ActionManager.createActionPopupMenu("StickyLine", EditorStickyLinesSettings)`.
    pub(super) fn show_sticky_lines_popup(
        &mut self,
        editor: Entity<Editor>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let language = language_of(&editor, cx);
        let entries = present(ActionGroups::entries_at("EditorStickyLinesSettings", "StickyLine", cx), &|item| {
            if item.id == DISABLE_FOR_LANGUAGE {
                let Some(language) = language else { return false };
                let key = "action.EditorStickyLinesDisableForLang.for.lang.text";
                item.text = ActionTexts::message("messages.ActionsBundle", key, &[language.display_name()], cx).unwrap_or_default().into();
            }
            item.set_enabled(true);
            true
        });
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            this.perform_sticky_lines(&id, &editor, window, cx);
        };
        ContextMenu::show(self, |this| &mut this.context_menu, entries, position, choose, window, cx);
    }

    pub(super) fn perform_sticky_lines(&mut self, id: &str, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let mut settings = EditorSettings::get(cx);
        match id {
            CONFIGURE => self.open_settings(jolt_settings::STICKY_LINES, cx),
            DISABLE if settings.sticky_lines => {
                settings.sticky_lines = false;
                jolt_settings::set_editor_settings(settings, cx);
                self.notify_sticky_lines_disabled(window, cx);
            }
            DISABLE_FOR_LANGUAGE if settings.sticky_lines => {
                if let Some(language) = language_of(editor, cx) {
                    settings.languages_without_sticky_lines.insert(language.name.to_owned());
                    jolt_settings::set_editor_settings(settings, cx);
                }
            }
            _ => {}
        }
    }

    fn notify_sticky_lines_disabled(&self, window: &Window, cx: &mut Context<Self>) {
        let text = |key: &str| ActionTexts::message(APPLICATION, key, &[], cx).unwrap_or_default();
        let (title, content) = (text("settings.editor.sticky.lines.disabled.title"), text("settings.editor.sticky.lines.disabled.text"));
        let mut notification = Notification::new(GROUP, title, content, NotificationType::Information);
        let area = cx.weak_entity();
        let show_settings = move |_: &mut Window, cx: &mut gpui::App| {
            area.update(cx, |area, cx| area.open_settings(jolt_settings::STICKY_LINES, cx)).ok();
        };
        notification.actions.push(NotificationAction::expiring(text("settings.editor.general.appearance"), show_settings));
        crate::workbench::notify(window, notification, cx);
    }
}
