//! The names and shortcuts of actions, which components ask for by an action's id, as Jolt provides them.

use std::rc::Rc;

use gpui::{App, SharedString};
use jolt_actions::{ActionSystem, Shortcut};
use jolt_ui::help_topics::HelpTopics;
use jolt_ui::keymap_text;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTextKeys, ActionTexts};

fn strokes(shortcut: &Shortcut) -> Vec<keymap_text::Stroke<'_>> {
    let strokes = std::iter::once(&shortcut.first).chain(shortcut.second.as_ref());
    strokes.map(|stroke| (stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, stroke.key.as_str())).collect()
}

pub fn init(cx: &mut App) {
    cx.set_global(HelpTopics(Rc::new(|topic, cx| crate::gallery::say(format!("Asked for help on {topic}"), cx))));
    let system = Rc::new(ActionSystem::load_bundled(jolt_actions::default_keymap_name()));
    let keymap = system.clone();
    cx.set_global(ActionShortcuts(Rc::new(move |id| {
        let shortcuts = keymap.keymap.shortcuts(id).iter();
        shortcuts.map(|shortcut| SharedString::from(keymap_text::shortcut_text(&strokes(shortcut)))).collect()
    })));
    let keymap = system.clone();
    cx.set_global(ActionTextKeys(Rc::new(move |id| {
        keymap.keymap.shortcut_in_texts(id, &keymap.keymap).map(|shortcut| keymap_text::text_keys(&strokes(shortcut)))
    })));
    let keymap = system.clone();
    cx.set_global(ActionKeystrokes(Rc::new(move |id| {
        let shortcuts = keymap.keymap.shortcuts(id).iter().filter(|shortcut| shortcut.second.is_none());
        shortcuts.flat_map(|shortcut| shortcut.typed_forms()).collect()
    })));
    let (texts, descriptions, messages) = (system.clone(), system.clone(), system);
    cx.set_global(ActionTexts {
        text: Rc::new(move |id, place| {
            texts.registry.get(id).and_then(|def| def.text_at(place)).map(|text| jolt_actions::strip_mnemonic(text).into())
        }),
        description: Rc::new(move |id| descriptions.registry.get(id)?.description.clone().map(Into::into)),
        message: Rc::new(move |bundle, key| messages.bundles.get(bundle, key).map(|text| text.to_owned().into())),
    });
}
