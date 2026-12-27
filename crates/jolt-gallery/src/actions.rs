//! The names and shortcuts of actions, which components ask for by an action's id, as Jolt provides them.

use std::rc::Rc;

use gpui::{App, SharedString};
use jolt_actions::ActionSystem;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts};

pub fn init(cx: &mut App) {
    let system = Rc::new(ActionSystem::load_bundled(jolt_actions::default_keymap_name()));
    let keymap = system.clone();
    cx.set_global(ActionShortcuts(Rc::new(move |id| {
        let shortcuts = keymap.keymap.shortcuts(id).iter();
        let text = |shortcut: &jolt_actions::Shortcut| {
            let strokes = std::iter::once(&shortcut.first).chain(shortcut.second.as_ref());
            let strokes: Vec<_> = strokes.map(|stroke| (stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, stroke.key.as_str())).collect();
            SharedString::from(jolt_ui::keymap_text::shortcut_text(&strokes))
        };
        shortcuts.map(text).collect()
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
