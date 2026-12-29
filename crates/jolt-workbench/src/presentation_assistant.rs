// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistant.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/ShortcutPresenter.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/TogglePresentationAssistantAction.kt

//! The Presentation Assistant: names each action that is done, with its shortcuts, in popups over the project's window.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Entity, Global, SharedString};
use jolt_actions::{ActionSystem, KeyStroke, MenuEntry, ResolvedKeymap, Shortcut};
use jolt_settings::presentation_assistant::{KeymapKind, PresentationAssistant};
use jolt_settings::{KeymapSchemes, Keymaps};
use jolt_ui::action_info_popup::{ActionInfo, ActionInfoEvent, ActionInfoPopups};
use jolt_ui::keymap_text::shortcut_text_on;
use jolt_ui::popup_menu::{ActionAvailability, ActionListener};

use crate::OpenProjects;
use crate::main_menu::message;

pub(crate) const TOGGLE: &str = "TogglePresentationAssistantAction";

/// `movingActions` and `typingActions`, too many to show.
const NOT_SHOWN: [&str; 26] = [
    "EditorLeft",
    "EditorRight",
    "EditorDown",
    "EditorUp",
    "EditorLineStart",
    "EditorLineEnd",
    "EditorPageUp",
    "EditorPageDown",
    "EditorPreviousWord",
    "EditorNextWord",
    "EditorScrollUp",
    "EditorScrollDown",
    "EditorTextStart",
    "EditorTextEnd",
    "EditorDownWithSelection",
    "EditorUpWithSelection",
    "EditorRightWithSelection",
    "EditorLeftWithSelection",
    "EditorLineStartWithSelection",
    "EditorLineEndWithSelection",
    "EditorPageDownWithSelection",
    "EditorPageUpWithSelection",
    "EditorBackSpace",
    "EditorEnter",
    "NextTemplateVariable",
    "UiInspector",
];

/// `parentGroupIds`: the groups whose names go before their actions'.
const PARENT_GROUPS: [&str; 4] = ["CodeCompletionGroup", "FoldingGroup", "GoToMenu", "IntroduceActionsGroup"];

/// `MacKeymapUtil.RIGHT`.
const ARROW: &str = "\u{2192}";

/// The popups and what they show (`ShortcutPresenter`).
#[derive(Default)]
struct Presenter {
    popups: Option<Entity<ActionInfoPopups>>,
    /// The action shown last and its text, to show again with other options (`lastPresentedActionData`).
    last: Option<(SharedString, SharedString)>,
    /// What a menu or a button said that it performs, whose text counts once the action comes.
    told: Option<(SharedString, SharedString)>,
    parents: Option<HashMap<String, SharedString>>,
}

impl Global for Presenter {}

/// Listens to the actions that are performed, and to the options.
pub(crate) fn init(cx: &mut App) {
    cx.default_global::<Presenter>();
    cx.set_global(ActionListener(std::rc::Rc::new(|id, text, cx| {
        // The entries of menus are not all actions.
        if is_on(cx)
            && let Some(known) = action_text(id, cx)
        {
            let text = text.unwrap_or(known);
            cx.global_mut::<Presenter>().told = Some((id.into(), text.clone()));
            present(id, text, cx);
        }
    })));
    let mut known = PresentationAssistant::get(cx);
    cx.observe_global::<PresentationAssistant>(move |cx| {
        let options = PresentationAssistant::get(cx);
        let before = std::mem::replace(&mut known, options.clone());
        if options.is_on != before.is_on {
            crate::main_menu::rebuild_soon(cx);
        }
        if !options.is_on {
            if let Some(popups) = cx.global_mut::<Presenter>().popups.take() {
                popups.update(cx, |popups, cx| popups.close(cx));
            }
        } else if !before.is_on {
            // `updatePresenter`: it starts with the action that turned it on.
            if let Some(text) = action_text(TOGGLE, cx) {
                present(TOGGLE, text, cx);
            }
        } else if let Some(popups) = cx.global::<Presenter>().popups.clone() {
            // `refreshPresentedPopupIfNeeded`.
            popups.update(cx, |popups, cx| popups.set_options(options.popups, cx));
            let has_other_texts = PresentationAssistant { popups: before.popups, ..options } != before;
            if has_other_texts
                && popups.read(cx).is_shown()
                && let Some((id, text)) = cx.global::<Presenter>().last.clone()
            {
                cx.defer(move |cx| show(id, text, cx));
            }
        }
    })
    .detach();
}

pub(crate) fn is_on(cx: &App) -> bool {
    PresentationAssistant::get(cx).is_on
}

/// `TogglePresentationAssistantAction.setSelected`.
pub(crate) fn toggle(cx: &mut App) {
    PresentationAssistant::change(cx, |options| options.is_on = !options.is_on);
}

/// An action that came to the workbench is about to be performed (`beforeActionPerformed`). `tool` is the title of the tool window
/// that it activates.
pub(crate) fn before_action(id: &str, tool: Option<SharedString>, cx: &mut App) {
    let told = cx.global_mut::<Presenter>().told.take().filter(|(told, _)| told == id);
    let text = match told {
        Some((_, text)) => Some(text),
        None => tool.or_else(|| is_enabled(id, cx).then(|| action_text(id, cx)).flatten()),
    };
    if let Some(text) = text {
        present(id, text, cx);
    }
}

fn is_enabled(id: &str, cx: &App) -> bool {
    match crate::main_menu::present_by_keyboard(id, "", cx) {
        Some(presentation) => presentation.visible && presentation.enabled,
        None => jolt_editor::ACTIONS.contains(&id) || ActionAvailability::state(id, "", cx).enabled,
    }
}

/// The action's text as it is now (`event.presentation.text`), if it is an action.
fn action_text(id: &str, cx: &App) -> Option<SharedString> {
    let text = {
        let system = &cx.try_global::<Keymaps>()?.active;
        let action = system.registry.get(id)?;
        action.text.as_deref().map(jolt_actions::strip_mnemonic).unwrap_or_default()
    };
    let text = match crate::main_menu::own_text(id, cx) {
        // `GotoClassAction`'s constructor.
        Some(class) if id == "GotoClass" => message("messages.IdeBundle", "go.to.class.title.prefix", &[&class.text], cx).into(),
        Some(own) => own.text,
        None => text,
    };
    let presentation = crate::main_menu::present_by_keyboard(id, &text, cx);
    Some(presentation.map_or(text, |presentation| jolt_actions::strip_mnemonic(&presentation.text)).into())
}

/// Shows the action a bit later, not to be in the way of what it does.
fn present(id: &str, text: SharedString, cx: &mut App) {
    if NOT_SHOWN.contains(&id) {
        return;
    }
    let id = SharedString::from(id.to_owned());
    // As a coroutine for `Dispatchers.UI` without a modality does, it waits for the dialog to close that the action opens.
    jolt_ui::dialog::later_not_modal(move |cx| show(id, text, cx), cx);
}

fn show(id: SharedString, text: SharedString, cx: &mut App) {
    let options = PresentationAssistant::get(cx);
    let Some(project) = OpenProjects::find(cx.active_window().map(|window| window.window_id()), cx).filter(|_| options.is_on) else {
        return;
    };
    let window = cx.windows().into_iter().find(|window| window.window_id() == project.window);
    let infos = infos(&id, &text, &options, cx);
    cx.global_mut::<Presenter>().last = Some((id, text));
    let popups = match cx.global::<Presenter>().popups.clone() {
        Some(popups) => popups,
        None => {
            let popups = cx.new(|cx| ActionInfoPopups::new(options.popups, cx));
            cx.subscribe(&popups, |_, event, cx| match event {
                ActionInfoEvent::OptionsChanged(popups) => {
                    let popups = *popups;
                    PresentationAssistant::change(cx, |options| options.popups = popups);
                }
                ActionInfoEvent::SettingsChosen => {
                    let project = OpenProjects::find(cx.active_window().map(|window| window.window_id()), cx);
                    let project = project.map(|project| (project.name, project.root));
                    jolt_settings::open_at(project, jolt_settings::PRESENTATION_ASSISTANT, cx);
                }
            })
            .detach();
            cx.global_mut::<Presenter>().popups = Some(popups.clone());
            popups
        }
    };
    if let Some(window) = window {
        window.update(cx, |_, window, cx| popups.update(cx, |popups, cx| popups.show(infos, window, cx))).ok();
    }
}

/// `getActionFragments`: the action's name, and its shortcuts in the keymaps that are shown.
fn infos(id: &str, text: &str, options: &PresentationAssistant, cx: &mut App) -> Vec<ActionInfo> {
    let Some(system) = cx.try_global::<Keymaps>().map(|keymaps| keymaps.bundled.clone()) else { return Vec::new() };
    let schemes = KeymapSchemes::get(cx);
    if cx.global::<Presenter>().parents.is_none() {
        cx.global_mut::<Presenter>().parents = Some(parent_names(&system));
    }
    let parent = cx.global::<Presenter>().parents.as_ref().and_then(|parents| parents.get(id));
    let name = parent.map(|parent| format!("{parent} {ARROW} ")).unwrap_or_default() + text.strip_suffix("...").unwrap_or(text);
    let mut infos = Vec::new();
    if !name.is_empty() {
        infos.push(ActionInfo::new(name.clone(), None));
    }
    // `getShortcutTextData`; `shown` is what stands there already.
    let mut add = |keymap: &str, label: SharedString, shown: &str| {
        let kind = KeymapKind::of(keymap, cx);
        let text = first_shortcut(id, keymap, kind.is_mac, &schemes, &system).unwrap_or_default();
        if !text.is_empty() && text != shown {
            infos.push(ActionInfo::new(text.clone(), Some(label).filter(|label| !label.is_empty())));
        }
        text
    };
    let shown = add(&options.keymap.name, options.label(cx), &name);
    if options.shows_additional {
        add(&options.additional.name, options.additional_label(cx), &shown);
    }
    infos
}

/// The text of the action's first shortcut in a keymap.
fn first_shortcut(id: &str, keymap: &str, is_mac: bool, schemes: &KeymapSchemes, system: &ActionSystem) -> Option<String> {
    let keymap = resolved(keymap, schemes, system)?;
    let made_up = || clone_caret_shortcut(id, is_mac);
    let shortcut = keymap.shortcuts(id).first().cloned().or_else(made_up)?;
    Some(shortcut_text_on(&jolt_settings::keymap::strokes(&shortcut), is_mac))
}

/// `KeymapManager.getKeymap`: a bundled one, or the user's own with its changes.
fn resolved(name: &str, schemes: &KeymapSchemes, system: &ActionSystem) -> Option<ResolvedKeymap> {
    match schemes.custom(name) {
        Some(custom) => Some(custom.edits.applied_to(&system.with_keymap(&custom.parent)).keymap),
        None => system.has_keymap(name).then(|| system.with_keymap(name).keymap),
    }
}

/// `getCustomShortcut`: Control, or Option, pressed twice and an arrow, which no keymap has.
fn clone_caret_shortcut(id: &str, is_mac: bool) -> Option<Shortcut> {
    let key = match id {
        "EditorCloneCaretBelow" => "down",
        "EditorCloneCaretAbove" => "up",
        _ => return None,
    };
    let stroke =
        |key: &str, held: bool| KeyStroke { ctrl: held && !is_mac, alt: held && is_mac, shift: false, meta: false, key: key.to_owned() };
    Some(Shortcut { first: stroke(if is_mac { "alt" } else { "ctrl" }, false), second: Some(stroke(key, true)) })
}

/// `loadParentNames`.
fn parent_names(system: &ActionSystem) -> HashMap<String, SharedString> {
    let mut names = HashMap::new();
    for group in PARENT_GROUPS {
        let text = system.registry.get(group).and_then(|group| group.text.as_deref()).map(jolt_actions::strip_mnemonic).unwrap_or_default();
        let name = SharedString::from(text);
        for entry in system.registry.menu(group) {
            if let MenuEntry::Action { id, .. } = entry {
                names.insert(id, name.clone());
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use jolt_actions::{DEFAULT_KEYMAP, MAC_KEYMAP};
    use jolt_settings::presentation_assistant::ShownKeymap;

    use super::*;

    fn start(cx: &mut App) {
        let bundled = std::rc::Rc::new(ActionSystem::load_bundled(MAC_KEYMAP));
        cx.set_global(Keymaps { active: bundled.clone(), bundled });
        cx.set_global(Presenter::default());
        jolt_ui::init("Islands Dark", cx).expect("the theme");
    }

    /// The texts of the popups, those below after a line.
    fn shown(id: &str, options: &PresentationAssistant, cx: &mut App) -> Vec<String> {
        let name = action_text(id, cx).expect("an action");
        let text = |info: &ActionInfo| match &info.subtitle {
            Some(subtitle) => format!("{}|{subtitle}", info.title),
            None => info.title.to_string(),
        };
        infos(id, &name, options, cx).iter().map(text).collect()
    }

    #[gpui::test]
    fn names_actions_with_their_shortcuts(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            start(cx);
            let keymap = |name: &str, label: &str| ShownKeymap { name: name.into(), label: Some(label.into()) };
            let (keymap_here, additional) = (keymap(MAC_KEYMAP, "macOS"), keymap(DEFAULT_KEYMAP, "Win/Linux"));
            let mut options = PresentationAssistant { keymap: keymap_here, additional, ..Default::default() };
            // The group's name goes before an action's of some groups.
            assert_eq!(shown("GotoLine", &options, cx), ["Navigate \u{2192} Go to Line:Column\u{2026}", "\u{2318}L|macOS"]);
            options.shows_additional = true;
            assert_eq!(shown("ReformatCode", &options, cx), ["Reformat Code", "\u{2325}\u{2318}L|macOS", "Ctrl+Alt+L|Win/Linux"]);
            // The same key in both is shown once, a keymap without one not at all.
            assert_eq!(shown("ShowIntentionActions", &options, cx).len(), 3);
            assert_eq!(shown("EditorChooseLookupItem", &options, cx).len(), if cfg!(target_os = "macos") { 2 } else { 3 });
            assert_eq!(shown("CloseProject", &options, cx), ["Close Project"]);
            // Shortcuts that no keymap has.
            assert_eq!(shown("EditorCloneCaretAbove", &options, cx)[1], "\u{2325}, \u{2325}\u{2191}|macOS");
            // Without a label there is nothing below.
            options.keymap.label = Some(String::new());
            assert_eq!(shown("SaveAll", &options, cx)[1], "\u{2318}S");
        });
    }

    #[gpui::test]
    fn has_the_shortcuts_of_the_users_own_keymap(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            start(cx);
            let system = cx.global::<Keymaps>().bundled.clone();
            let mut schemes = KeymapSchemes { active: MAC_KEYMAP.into(), custom: Vec::new() };
            let mine = schemes.mutable(&system);
            let stroke = KeyStroke { ctrl: true, alt: false, shift: false, meta: false, key: "f5".into() };
            mine.edits.0.insert("SaveAll".into(), vec![Shortcut { first: stroke, second: None }]);
            let name = mine.name.clone();
            assert_eq!(first_shortcut("SaveAll", &name, true, &schemes, &system).as_deref(), Some("\u{2303}F5"));
            assert_eq!(first_shortcut("GotoLine", &name, true, &schemes, &system).as_deref(), Some("\u{2318}L"));
            assert_eq!(first_shortcut("GotoLine", "No such keymap", true, &schemes, &system), None);
        });
    }
}
