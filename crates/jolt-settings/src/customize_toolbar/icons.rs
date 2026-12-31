// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/customization/BrowseIconsComboBox.kt
// - platform/platform-impl/src/com/intellij/ide/ui/customization/ActionIconInfo.kt

//! The box an action's icon is chosen in: a few general icons, the user's own and those of all actions.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window, div,
};
use jolt_actions::ActionSystem;
use jolt_actions::customization::CustomActionsSchema;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::field_extensions::Extension;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::user_icon::{self, Fault};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_util::machine_path::MachinePath;

use super::ide_message;
use crate::customization::{action_icon, icon_by_reference, own_icon};

/// `getDefaultIcons`: the keys of their texts and the icons.
const DEFAULT_ICONS: [(&str, &str); 10] = [
    ("unknown", super::UNKNOWN_ICON),
    ("add", "expui/general/add.svg"),
    ("remove", "expui/general/remove.svg"),
    ("edit", "expui/general/edit.svg"),
    ("filter", "expui/general/filter.svg"),
    ("find", "expui/general/search.svg"),
    ("gear.plain", "expui/general/settings.svg"),
    ("list.files", "expui/general/listFiles.svg"),
    ("export", "expui/general/export.svg"),
    ("import", "expui/general/import.svg"),
];

/// `ActionIconInfo`.
#[derive(Clone, Debug, PartialEq)]
pub struct IconInfo {
    pub text: SharedString,
    /// `iconReference`: what the changes remember of it, an action's id or a path.
    pub reference: SharedString,
    pub icon: SharedString,
    is_action: bool,
}

/// `createIconList`: the general icons, the user's and the actions', of which none is there twice.
fn icon_list(schema: &CustomActionsSchema, system: &ActionSystem, cx: &App) -> Vec<IconInfo> {
    let mut icons: Vec<IconInfo> = DEFAULT_ICONS
        .iter()
        .map(|(key, path)| {
            let text = ide_message(&format!("default.icons.{key}.text"), &[], cx);
            IconInfo { text, reference: (*path).into(), icon: (*path).into(), is_action: false }
        })
        .collect();
    let mut seen: HashSet<SharedString> = icons.iter().map(|info| info.icon.clone()).collect();
    // `getCustomIcons`: those that aren't another action's.
    for reference in schema.icons().values().filter(|reference| system.registry.get(reference).is_none()) {
        if seen.contains(reference.as_str()) {
            continue;
        }
        if let Some(icon) = icon_by_reference(reference, system) {
            seen.insert(icon.clone());
            icons.push(IconInfo { text: file_name(reference), reference: reference.clone().into(), icon, is_action: false });
        }
    }
    let mut actions: Vec<_> = system.registry.actions().filter(|def| !def.is_anonymous()).collect();
    actions.sort_by(|a, b| a.id.cmp(&b.id));
    let of_actions = actions.into_iter().filter_map(|def| {
        let icon = SharedString::from(own_icon(&def.id, system)?);
        let text = Some(system.action_name(&def.id)).filter(|name| !name.is_empty()).unwrap_or_else(|| def.id.clone());
        seen.insert(icon.clone()).then(|| IconInfo { text: text.into(), reference: def.id.clone().into(), icon, is_action: true })
    });
    let mut of_actions: Vec<_> = of_actions.collect();
    of_actions.sort_by_key(|info| info.text.to_lowercase());
    icons.append(&mut of_actions);
    icons
}

fn file_name(path: &str) -> SharedString {
    let name = MachinePath::new(path).file_name().and_then(|name| name.to_str());
    name.unwrap_or(path).to_owned().into()
}

/// `BrowseIconsComboBox`.
pub struct IconChooser {
    icons: Vec<IconInfo>,
    combo: Entity<ComboBox>,
    system: Rc<ActionSystem>,
    /// What is wrong with the icon, once it was asked for (`ComponentValidator.revalidate`).
    error: Option<SharedString>,
    tooltip: ValidationTooltip,
    _keys: Subscription,
}

impl Focusable for IconChooser {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.combo.focus_handle(cx)
    }
}

impl IconChooser {
    pub fn new(schema: &CustomActionsSchema, system: Rc<ActionSystem>, cx: &mut Context<Self>) -> Self {
        let icons = icon_list(schema, &system, cx);
        let browse = {
            let text = jolt_ui::popup_menu::ActionTexts::message(
                "messages.UIBundle",
                "component.with.browse.button.browse.button.tooltip.text",
                &[],
                cx,
            );
            let shortcut = jolt_ui::keymap_text::shortcut_text(&[(false, false, true, false, "enter")]);
            let this = cx.weak_entity();
            Extension::action(
                "expui/inline/browse.svg",
                HelpTooltip::new(format!("{} ({shortcut})", text.unwrap_or_default())),
                move |_, cx| _ = this.update(cx, |this, cx| this.browse(cx)),
            )
        };
        let combo = cx.new(|cx| {
            let mut combo = ComboBox::new(Vec::new(), 0, cx);
            combo.set_list_popup();
            combo.set_speed_search();
            combo.set_separators(vec![(DEFAULT_ICONS.len(), SharedString::default())]);
            combo.set_fixed_field(browse);
            combo
        });
        cx.subscribe(&combo, |this, _, _: &ComboBoxEvent, cx| {
            // `updateInfo(null)`.
            this.error = None;
            this.combo.update(cx, |combo, cx| combo.set_error(false, cx));
            cx.notify();
        })
        .detach();
        cx.on_release(|this, cx| this.tooltip.close(cx)).detach();
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let is_shift_enter = event.keystroke.key == "enter" && event.keystroke.modifiers == gpui::Modifiers::shift();
            let Some(this) = this.upgrade().filter(|this| is_shift_enter && this.focus_handle(cx).is_focused(window)) else { return };
            cx.stop_propagation();
            this.update(cx, |this, cx| this.browse(cx));
        });
        let mut chooser = Self { icons, combo, system, error: None, tooltip: ValidationTooltip::default(), _keys: keys };
        chooser.show_icons(0, cx);
        chooser
    }

    fn show_icons(&mut self, selected: usize, cx: &mut Context<Self>) {
        let texts = self.icons.iter().map(|info| info.text.clone()).collect();
        let icons = self.icons.iter().map(|info| Some(info.icon.clone())).collect();
        self.combo.update(cx, |combo, cx| {
            combo.set_items(texts, selected, cx);
            combo.set_icons(icons, cx);
        });
    }

    pub fn combo(&self) -> &Entity<ComboBox> {
        &self.combo
    }

    pub fn selected(&self, cx: &App) -> Option<&IconInfo> {
        self.icons.get(self.combo.read(cx).selected())
    }

    /// `selectIconForNode`: the icon chosen for the action, its own, or one that looks the same.
    pub fn select_for(&mut self, id: Option<&str>, schema: &CustomActionsSchema, cx: &mut Context<Self>) {
        let index = id.and_then(|id| {
            let icon = action_icon(id, schema, &self.system)?;
            let place = |is: &dyn Fn(&IconInfo) -> bool| self.icons.iter().position(is);
            let chosen = schema.icon(id).and_then(|reference| place(&|info| info.reference == reference));
            chosen.or_else(|| place(&|info| info.is_action && info.reference == id)).or_else(|| place(&|info| info.icon == icon))
        });
        self.combo.update(cx, |combo, cx| combo.set_selected(index.unwrap_or_default(), cx));
    }

    /// `browseIconAndSelect`.
    fn browse(&mut self, cx: &mut Context<Self>) {
        if !self.combo.read(cx).is_enabled() {
            return;
        }
        let current = self.selected(cx).map(|info| MachinePath::new(info.reference.as_ref()).to_owned()).filter(|path| path.is_absolute());
        let directory = current.and_then(|path| path.parent().map(MachinePath::to_owned));
        let prompt = Some(ide_message("title.browse.icon", &[], cx));
        let options = gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt,
            directory: directory.and_then(|folder| folder.as_local().map(Into::into)),
        };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| this.add_file(MachinePath::new(&path), cx)).ok();
        })
        .detach();
    }

    /// Adds the icon in a file before the other ones after the line, and selects it.
    pub fn add_file(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        let Some(path) = path.to_str() else { return };
        let icon = match user_icon::check(path) {
            Ok(()) => path.to_owned().into(),
            // `PlatformIcons.Stub`.
            Err(fault) => {
                log::warn!("no icon in {path}: {fault:?}");
                super::UNKNOWN_ICON.into()
            }
        };
        let info = IconInfo { text: file_name(path), reference: path.to_owned().into(), icon, is_action: false };
        self.icons.insert(DEFAULT_ICONS.len(), info);
        self.show_icons(DEFAULT_ICONS.len(), cx);
        self.error = None;
        cx.notify();
    }

    /// `ComponentValidator.revalidate`: whether the file of the user's that is selected is an icon.
    pub fn validate(&mut self, cx: &mut Context<Self>) -> bool {
        let path = self.selected(cx).map(|info| info.reference.clone()).filter(|path| MachinePath::new(path.as_ref()).is_absolute());
        let key = match path.map(|path| user_icon::check(&path)) {
            Some(Err(Fault::NotFound)) => Some("icon.validation.message.not.found"),
            Some(Err(Fault::Format)) => Some("icon.validation.message.format"),
            _ => None,
        };
        self.error = key.map(|key| ide_message(key, &[], cx));
        let is_wrong = self.error.is_some();
        self.combo.update(cx, |combo, cx| combo.set_error(is_wrong, cx));
        cx.notify();
        !is_wrong
    }
}

impl Render for IconChooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wrong = self.error.as_ref().map(|error| (error.to_string(), false));
        let shown = self.selected(cx).map(|info| info.reference.to_string()).unwrap_or_default();
        let tooltip = self.tooltip.over(wrong, self.combo.focus_handle(cx), &shown, 0.);
        div().relative().child(self.combo.clone()).child(tooltip)
    }
}
