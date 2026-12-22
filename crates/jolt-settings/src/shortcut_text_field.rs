// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutTextField.java.

//! A text field that takes the next key pressed as its value and shows it as a shortcut. The keys
//! that do something else in a dialog (Enter, Escape, Tab) come from the menu of its plus icon.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Pixels, Render,
    Styled as _, Subscription, Window, canvas, div, point, px,
};
use jolt_actions::KeyStroke;
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::BorderedField;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, ItemLook, MenuEntry, MenuItem, mac_shortcut_text};
use jolt_ui::text_field::TextField;

/// A text field's insets (`DarculaTextBorder`), which the menu opens inside of.
const FIELD_INSET: f32 = 3.;

/// The field's stroke changed (its `keyStroke` property).
pub(crate) struct StrokeChanged;

pub(crate) struct ShortcutTextField {
    field: Entity<TextField>,
    stroke: Option<KeyStroke>,
    enabled: bool,
    /// A search field (`JTextField.variant`), which takes every key, those of the focus traversal too
    /// (`isFocusTraversalKeysEnabled` off).
    search: bool,
    width: f32,
    bounds: Bounds<Pixels>,
    menu: ContextMenu,
    _keys: Subscription,
}

impl EventEmitter<StrokeChanged> for ShortcutTextField {}

impl Focusable for ShortcutTextField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

/// `KeymapUtil.getKeystrokeText`.
fn stroke_text(stroke: &KeyStroke) -> String {
    mac_shortcut_text(&[(stroke.ctrl, stroke.alt, stroke.shift, stroke.meta, stroke.key.as_str())])
}

/// `getKeyStrokes`: Enter and Escape, then the keys that move the focus on and back.
fn special_strokes() -> [KeyStroke; 6] {
    [
        (false, false, "enter"),
        (false, false, "escape"),
        (false, false, "tab"),
        (true, false, "tab"),
        (true, true, "tab"),
        (false, true, "tab"),
    ]
    .map(|(ctrl, shift, key)| KeyStroke { ctrl, alt: false, shift, meta: false, key: key.to_owned() })
}

fn ide_message(key: &str, argument: &str, cx: &App) -> gpui::SharedString {
    ActionTexts::message("messages.IdeBundle", key, &[argument], cx).unwrap_or_default()
}

impl ShortcutTextField {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.hide_caret();
            field
        });
        let this = cx.weak_entity();
        // `processKeyEvent`: before the dialog and the keymap see the key.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = this.update(cx, |this, cx| this.key(&event.keystroke, window, cx)).unwrap_or(false);
            if taken {
                cx.stop_propagation();
            }
        });
        Self {
            field,
            stroke: None,
            enabled: true,
            search: false,
            width: 0.,
            bounds: Bounds::default(),
            menu: ContextMenu::default(),
            _keys: keys,
        }
    }

    /// The field of the Find Shortcut popup (`ShortcutFilteringPanel`).
    pub(crate) fn search(cx: &mut Context<Self>) -> Self {
        Self { search: true, ..Self::new(cx) }
    }

    pub(crate) fn stroke(&self) -> Option<&KeyStroke> {
        self.stroke.as_ref()
    }

    /// Shows a stroke without telling the owner, which set it.
    pub(crate) fn show_stroke(&mut self, stroke: Option<KeyStroke>, cx: &mut Context<Self>) {
        let text = stroke.as_ref().map(stroke_text).unwrap_or_default();
        self.stroke = stroke;
        self.field.update(cx, |field, cx| field.show_text(&text, cx));
        cx.notify();
    }

    /// `setKeyStroke`.
    fn set_stroke(&mut self, stroke: KeyStroke, cx: &mut Context<Self>) {
        self.show_stroke(Some(stroke), cx);
        cx.emit(StrokeChanged);
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        self.field.update(cx, |field, cx| field.set_enabled(enabled, cx));
        cx.notify();
    }

    pub(crate) fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    /// Whether the field takes the key: any but Tab, Escape and, once it has a stroke, Enter.
    fn key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.enabled || self.menu.is_open() || !self.field.read(cx).is_focused(window) {
            return false;
        }
        let modifiers = key.modifiers;
        let (plain, ctrl) = (!modifiers.modified(), modifiers.control);
        match key.key.as_str() {
            _ if self.search => {}
            // The focus traversal keys: the dialog has Tab and Shift+Tab, and with Ctrl they do the same.
            "tab" if !modifiers.alt && !modifiers.platform => {
                if ctrl && modifiers.shift {
                    window.focus_prev(cx);
                } else if ctrl {
                    window.focus_next(cx);
                }
                return ctrl;
            }
            "escape" if plain => return false,
            "enter" if plain && self.stroke.is_some() => return false,
            _ => {}
        }
        let stroke = KeyStroke::typed(modifiers.control, modifiers.alt, modifiers.shift, modifiers.platform, &key.key);
        let Some(stroke) = stroke else { return false };
        self.set_stroke(stroke, cx);
        true
    }

    /// `showPopup`: the keys the field can't take, from inside its top right corner.
    fn show_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let strokes = special_strokes();
        let item = |(index, stroke): (usize, &KeyStroke)| {
            MenuEntry::Item(MenuItem::new(index.to_string(), ide_message("button.set.0", &stroke_text(stroke), cx)))
        };
        let entries = strokes.iter().enumerate().map(item).collect();
        let position = point(self.bounds.right() - px(FIELD_INSET), self.bounds.top() + px(FIELD_INSET));
        let choose = move |this: &mut Self, id: gpui::SharedString, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(stroke) = id.parse().ok().and_then(|index: usize| strokes.get(index)) {
                this.set_stroke(stroke.clone(), cx);
            }
        };
        ContextMenu::show_with_look(self, |this| &mut this.menu, entries, ItemLook::Swing, position, choose, window, cx);
    }
}

impl Render for ShortcutTextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `getPopupTooltip`: the keys without modifiers.
        let keys: Vec<_> = special_strokes().iter().filter(|stroke| !stroke.ctrl && !stroke.shift).map(stroke_text).collect();
        let tooltip = HelpTooltip::new(ide_message("tooltip.text.add.shortcut.with.special.keys", &keys.join(", "), cx));
        let this = cx.weak_entity();
        // `ClearExtension`: `setText(null)`.
        let clear = Extension::clear(self.stroke.is_some(), move |_, cx| {
            this.update(cx, |this, cx| {
                this.show_stroke(None, cx);
                cx.emit(StrokeChanged);
            })
            .ok();
        });
        let this = cx.weak_entity();
        let mut add = Extension::action("expui/inline/inlineAdd.svg", tooltip, move |window, cx| {
            this.update(cx, |this, cx| this.show_menu(window, cx)).ok();
        });
        if !self.enabled {
            add.on_click = None;
        }
        let this = cx.weak_entity();
        div()
            .relative()
            .child({
                let field = BorderedField::new(self.field.clone(), self.width).enabled(self.enabled);
                if self.search { field.with_extension(Extension::search(true)).with_extension(clear) } else { field.with_extension(add) }
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, cx| {
                        this.update(cx, |this, _| this.bounds = bounds).ok();
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(self.menu.render(window))
    }
}
