// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/BundleBase.kt
// - platform/platform-api/src/com/intellij/openapi/ui/DialogWrapper.java
// - platform/platform-api/src/com/intellij/util/ui/DialogUtil.java
// - platform/platform-api/src/com/intellij/openapi/MnemonicHelper.java
// - platform/platform-api/src/com/intellij/openapi/MnemonicWrapper.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/LaFMnemonicDispatcher.kt
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/IdeKeyEventDispatcher.kt (hasMnemonicInWindow)

//! Mnemonics in bundle texts: `&Cancel`, `_Yes`, `&&Open` (a mnemonic that macOS keeps). A text
//! goes through `replaceMnemonicAmpersand` into an action's name, `extractMnemonic` into its
//! button's text, and `DialogUtil.setTextWithMnemonic` (once the button is in a window,
//! `MnemonicHelper`) into the text the button shows.
//!
//! A control given a text with [`MNEMONIC`] in it takes its mnemonic from there: Alt and the letter press the control, and a
//! label's go to the component after it ([`install`]). On macOS Ctrl may be held too (`ide.mac.alt.mnemonic.without.ctrl`).

use std::rc::Rc;

use gpui::{
    AnyWindowHandle, App, Div, ElementId, FocusHandle, Global, InteractiveElement as _, IntoElement, KeystrokeEvent, ParentElement as _,
    Pixels, RenderOnce, SharedString, Stateful, Styled as _, Subscription, WeakEntity, Window, div, px,
};

use crate::ActiveTheme as _;
use crate::ui_settings::UiSettings;

/// `BundleBase.MNEMONIC`: the character the mnemonic's letter follows.
pub const MNEMONIC: char = '\u{1B}';

/// `BundleBase.replaceMnemonicAmpersand`: the `&` before the mnemonic's letter becomes
/// [`MNEMONIC`] (on macOS only `&&` does, if the text has one), `\&` a plain `&`.
pub fn replace_mnemonic_ampersand(value: &str) -> String {
    replace_ampersand(value, cfg!(target_os = "macos"))
}

fn replace_ampersand(value: &str, mac: bool) -> String {
    if !value.contains('&') || value.contains(MNEMONIC) {
        return value.to_owned();
    }
    let chars: Vec<char> = value.chars().collect();
    let mac_mnemonic = value.contains("&&");
    let mut builder = String::new();
    let mut mnemonic_added = false;
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if chars.get(i + 1) == Some(&'&') => {
                builder.push('&');
                i += 1;
            }
            '&' if chars.get(i + 1) == Some(&'&') => {
                if mac && !mnemonic_added {
                    mnemonic_added = true;
                    builder.push(MNEMONIC);
                }
                i += 1;
            }
            '&' => {
                if (!mac || !mac_mnemonic) && !mnemonic_added {
                    mnemonic_added = true;
                    builder.push(MNEMONIC);
                }
            }
            c => builder.push(c),
        }
        i += 1;
    }
    builder
}

/// `DialogWrapper.extractMnemonic`'s text: each `_` or `&` dropped, the character after it kept
/// (a doubled one once). [`MNEMONIC`] is left in.
pub fn extract_mnemonic(text: &str) -> String {
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '_' || ch == '&' {
            match chars.next() {
                Some(next) => plain.push(next),
                None => break,
            }
        } else {
            plain.push(ch);
        }
    }
    plain
}

/// `DialogUtil.setTextWithMnemonic` with [`MNEMONIC`]: the text without the marker, if it has one
/// with a character after it.
pub fn without_marker(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let marked = chars.iter().enumerate().any(|(i, &ch)| ch == MNEMONIC && i + 1 < chars.len());
    if !marked {
        return text.to_owned();
    }
    chars.into_iter().filter(|&ch| ch != MNEMONIC).collect()
}

/// A control's text without its marker, and which of the text's characters is the mnemonic.
pub fn split(text: SharedString) -> (SharedString, Option<usize>) {
    match text.chars().position(|ch| ch == MNEMONIC) {
        Some(index) if text.chars().nth(index + 1).is_some() => (without_marker(&text).into(), Some(index)),
        _ => (text, None),
    }
}

/// A dialog button's text from its option (`DialogWrapper.createJButtonForAction` after
/// `replaceMnemonicAmpersand`): what it is measured with when its size is taken, the marker in.
pub fn dialog_button_text(option: &str) -> String {
    extract_mnemonic(&replace_mnemonic_ampersand(option))
}

/// The text the dialog button shows once `MnemonicHelper` has taken its marker out.
pub fn dialog_button_label(option: &str) -> String {
    without_marker(&dialog_button_text(option))
}

/// The mnemonic of a menu's text (`TextWithMnemonic`): the text, and which of its characters it is. An item whose owner
/// gives it another text has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mnemonic {
    text: SharedString,
    index: usize,
}

impl Mnemonic {
    pub fn new(text: impl Into<SharedString>, index: usize) -> Self {
        Self { text: text.into(), index }
    }

    /// The character's place in `text`, if the mnemonic is of that text.
    pub fn index_in(&self, text: &str) -> Option<usize> {
        (self.text.as_ref() == text).then_some(self.index)
    }

    /// Its letter, in lower case.
    pub fn letter(&self) -> Option<char> {
        self.text.chars().nth(self.index)?.to_lowercase().next()
    }
}

/// Where the line under the character at `index` starts and how wide it is
/// (`BasicGraphicsUtils.drawStringUnderlineCharAt`, which puts it a pixel under the baseline).
pub fn underline(text: &str, index: usize, font: &gpui::Font, size: Pixels, window: &Window) -> Option<(f32, f32)> {
    underline_by(|text| crate::text_metrics::java_string_width(text, font, size, window), text, index)
}

/// The same with the font metrics of a graphics that isn't set up (`UISettings.setupAntialiasing`): not fractional, so it may be
/// some pixels off the letter.
pub(crate) fn unset_underline(text: &str, index: usize, font: &gpui::Font, size: Pixels, window: &Window) -> Option<(f32, f32)> {
    underline_by(|text| crate::text_metrics::integer_string_width(text, font, size, window), text, index)
}

fn underline_by(width: impl Fn(&str) -> Pixels, text: &str, index: usize) -> Option<(f32, f32)> {
    let before: String = text.chars().take(index).collect();
    let letter = text.chars().nth(index)?.to_string();
    Some((f32::from(width(&before)), f32::from(width(&letter))))
}

/// The line under the letter at `index` of an enabled button's text, which starts at `x` with its baseline at `baseline`, while
/// the letters show.
pub fn button_line(
    text: &str,
    index: usize,
    place: (f32, f32),
    (font, size, color): (&gpui::Font, Pixels, gpui::Hsla),
    window: &Window,
    cx: &App,
) -> Option<Div> {
    if !shows_letters(window, cx) {
        return None;
    }
    Some(line(underline(text, index, font, size, window)?, place, color))
}

/// The same of a check box, a radio button or a label, whose delegates don't set up the graphics.
pub(crate) fn label_line(
    text: &str,
    index: usize,
    place: (f32, f32),
    (font, size, color): (&gpui::Font, Pixels, gpui::Hsla),
    window: &Window,
) -> Option<Div> {
    Some(line(unset_underline(text, index, font, size, window)?, place, color))
}

fn line((start, width): (f32, f32), (x, baseline): (f32, f32), color: gpui::Hsla) -> Div {
    div().absolute().left(px(x + start)).top(px(baseline + 1.)).w(px(width)).h(px(1.)).bg(color)
}

/// Whether buttons and check boxes underline their letters now: while Alt is held (`LookAndFeelThemeAdapter.isAltPressed`).
pub(crate) fn shows_letters(window: &Window, cx: &App) -> bool {
    window.modifiers().alt && UiSettings::get(cx).mnemonics_in_controls
}

/// Whether labels do: always, but not on macOS (`DarculaLabelUI.getMnemonicIndex`).
pub(crate) fn shows_label_letters(cx: &App) -> bool {
    !cfg!(target_os = "macos") && UiSettings::get(cx).mnemonics_in_controls
}

/// For an `on_modifiers_changed` of a window's content: the letters show and hide with Alt.
pub fn keys_changed(window: &mut Window, cx: &App) {
    let handle = window.window_handle();
    let has_letters =
        |controls: &Controls| controls.all.iter().filter_map(WeakEntity::upgrade).any(|control| control.read(cx).window == handle);
    if cx.try_global::<Controls>().is_some_and(has_letters) {
        window.refresh();
    }
}

/// What a control does when its mnemonic's key is let go.
pub type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// A control with a mnemonic, as long as it shows.
struct Control {
    window: AnyWindowHandle,
    letter: Option<char>,
    focus: Option<FocusHandle>,
    press: Option<Press>,
    is_label: bool,
    /// Its key is down (`ButtonModel.setArmed`).
    is_armed: bool,
}

#[derive(Default)]
struct Controls {
    all: Vec<WeakEntity<Control>>,
    keys: Option<(Subscription, Option<Subscription>)>,
}

impl Global for Controls {}

/// Gives a button or a check box its mnemonic: the key takes the focus to it, and presses it once let go
/// (`BasicButtonListener`'s `pressed` and `released`). One that can't have the focus is pressed at once.
/// `press` is none for a disabled one.
pub fn install(
    control: Stateful<Div>,
    id: &ElementId,
    (text, index): (&str, Option<usize>),
    focus: Option<&FocusHandle>,
    press: Option<Press>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let letter = index.and_then(|index| letter(text, index)).filter(|_| press.is_some());
    let Some(state) = registered(id, letter, focus, press, false, window, cx) else { return control };
    control.on_key_up(move |event, window, cx| {
        let press = state.update(cx, |control, _| {
            let is_let_go = control.is_armed && single(&event.keystroke.key) == control.letter;
            control.is_armed &= !is_let_go;
            control.press.clone().filter(|_| is_let_go)
        });
        if let Some(press) = press {
            cx.stop_propagation();
            press(window, cx);
        }
    })
}

/// A label with a mnemonic, whose key takes the focus to the component after the label (`BasicLabelUI`, `JLabel.setLabelFor`).
/// `label` has the text at `place`: where it starts, and its baseline. None if the label draws the line under the letter itself.
#[derive(IntoElement)]
pub(crate) struct LetterLabel {
    pub label: Div,
    pub text: SharedString,
    pub index: usize,
    pub place: Option<(f32, f32)>,
    pub color: gpui::Hsla,
    /// Whether the component after it is enabled.
    pub is_enabled: bool,
}

impl RenderOnce for LetterLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ElementId::from(SharedString::from(format!("label-{}", self.text)));
        let focus = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(false)).read(cx).clone();
        registered(&id, letter(&self.text, self.index).filter(|_| self.is_enabled), Some(&focus), None, true, window, cx);
        let theme = cx.theme();
        let look = (&crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, self.color);
        // `paintDisabledText` leaves it out.
        let shows = self.is_enabled && shows_label_letters(cx);
        let line = self.place.filter(|_| shows).and_then(|place| label_line(&self.text, self.index, place, look, window));
        self.label.track_focus(&focus).children(line)
    }
}

/// The control's state, kept from frame to frame. None without a mnemonic.
fn registered(
    id: &ElementId,
    letter: Option<char>,
    focus: Option<&FocusHandle>,
    press: Option<Press>,
    is_label: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<gpui::Entity<Control>> {
    letter?;
    let state = window.use_keyed_state(ElementId::from((id.clone(), "mnemonic")), cx, |window, cx| {
        let control = cx.weak_entity();
        let controls = cx.default_global::<Controls>();
        controls.all.retain(|control| control.upgrade().is_some());
        controls.all.push(control);
        if controls.keys.is_none() {
            // With Alt they go before the keymap's actions (`IdeKeyEventDispatcher.hasMnemonicInWindow`).
            let keys = cx.intercept_keystrokes(|event, window, cx| {
                if key_pressed(event, gpui::Modifiers::alt(), window, cx) {
                    cx.stop_propagation();
                }
            });
            // With Ctrl too, on macOS, after them.
            let late_keys = cfg!(target_os = "macos").then(|| {
                App::observe_keystrokes(cx, |event, window, cx| {
                    if event.action.is_none() {
                        key_pressed(event, gpui::Modifiers { alt: true, control: true, ..Default::default() }, window, cx);
                    }
                })
            });
            cx.default_global::<Controls>().keys = Some((keys, late_keys));
        }
        Control { window: window.window_handle(), letter: None, focus: None, press: None, is_label, is_armed: false }
    });
    state.update(cx, |control, _| {
        (control.letter, control.focus, control.press) = (letter, focus.cloned(), press);
    });
    Some(state)
}

fn letter(text: &str, index: usize) -> Option<char> {
    text.chars().nth(index)?.to_lowercase().next()
}

fn single(key: &str) -> Option<char> {
    let mut letters = key.chars();
    letters.next().filter(|_| letters.next().is_none())
}

/// A key pressed with `held`: whether a control has it for its mnemonic, which it then does. The control that was shown last goes
/// first (`KeyboardManager.fireKeyboardAction`).
fn key_pressed(event: &KeystrokeEvent, held: gpui::Modifiers, window: &mut Window, cx: &mut App) -> bool {
    let is_held = event.keystroke.modifiers == held && UiSettings::get(cx).mnemonics_in_controls;
    let Some(letter) = single(&event.keystroke.key).filter(|_| is_held) else { return false };
    let handle = window.window_handle();
    let controls = cx.default_global::<Controls>().all.clone();
    let has = |control: &Control| control.window == handle && control.letter == Some(letter);
    let Some(control) = controls.iter().rev().filter_map(WeakEntity::upgrade).find(|control| has(control.read(cx))) else { return false };
    let (focus, press, is_label) = control.update(cx, |control, _| {
        control.is_armed = !control.is_label;
        (control.focus.clone(), control.press.clone(), control.is_label)
    });
    match (focus, press) {
        (Some(focus), _) => {
            window.focus(&focus, cx);
            if is_label {
                window.focus_next(cx);
            }
        }
        (None, Some(press)) => press(window, cx),
        (None, None) => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_the_mnemonic() {
        for mac in [false, true] {
            assert_eq!(replace_ampersand("&Cancel", mac), "\u{1B}Cancel");
            assert_eq!(replace_ampersand("Rebase onto Remote", mac), "Rebase onto Remote");
            assert_eq!(replace_ampersand("Save \\& Close", mac), "Save & Close");
        }
        // `&&` is dropped where it isn't the mnemonic, the spaces around it kept.
        assert_eq!(replace_ampersand("&Open && Close", false), "\u{1B}Open  Close");
        assert_eq!(replace_ampersand("&Open && Close", true), "Open \u{1B} Close");
    }

    #[test]
    fn button_text_keeps_the_marker() {
        assert_eq!(extract_mnemonic("_Yes"), "Yes");
        assert_eq!(extract_mnemonic("a__b"), "a_b");
        assert_eq!(dialog_button_text("&Cancel"), "\u{1B}Cancel");
        assert_eq!(dialog_button_label("&Cancel"), "Cancel");
        assert_eq!(dialog_button_text("_Yes"), "Yes");
        assert_eq!(dialog_button_label("Cancel"), "Cancel");
    }

    use std::cell::{Cell, RefCell};

    use gpui::{Context, Render, TestAppContext, VisualTestContext};

    use crate::button::Button;
    use crate::checkbox::CheckBox;

    /// A label and what it is for, a check box, two radio buttons and two buttons, the second one disabled.
    struct Panel {
        field: FocusHandle,
        checked: Rc<Cell<bool>>,
        way: Rc<Cell<usize>>,
        presses: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let marked = replace_mnemonic_ampersand;
            let (text, index) = split(marked("&Name:").into());
            let color = gpui::black();
            let (checked, presses, off) = (self.checked.clone(), self.presses.clone(), self.presses.clone());
            let radio = |id: usize, text: &str| {
                let way = self.way.clone();
                CheckBox::radio(("way", id), marked(text), way.get() == id).on_toggle(move |_, window, _| {
                    way.set(id);
                    window.refresh();
                })
            };
            div()
                .on_modifiers_changed(|_, window, cx| keys_changed(window, cx))
                .track_focus(&cx.focus_handle())
                .child(LetterLabel { label: div(), text, index: index.expect("a letter"), place: Some((0., 13.)), color, is_enabled: true })
                .child(div().id("field").track_focus(&self.field))
                .child(CheckBox::new("case", marked("&Case sensitive"), checked.get()).on_toggle(move |on, window, _| {
                    checked.set(on);
                    window.refresh();
                }))
                .children([radio(1, "&First"), radio(2, "Seco&nd way")])
                .child(Button::new("press", marked("&Press")).on_click(move |_, _, _| presses.borrow_mut().push("Press")))
                .child(Button::new("off", marked("&Off")).enabled(false).on_click(move |_, _, _| off.borrow_mut().push("Off")))
        }
    }

    /// What the reference's panel does with the same keys.
    #[gpui::test]
    fn letters_press_controls(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Light", cx).expect("the theme"));
        let (panel, mut cx) = cx.add_window_view(|window, cx| {
            let field = cx.focus_handle().tab_stop(true);
            window.focus(&field, cx);
            Panel { field, checked: Rc::default(), way: Rc::default(), presses: Rc::default() }
        });
        let cx: &mut VisualTestContext = &mut cx;
        cx.run_until_parked_with_frame();
        let (checked, way, presses) = panel.read_with(cx, |panel, _| (panel.checked.clone(), panel.way.clone(), panel.presses.clone()));
        let press = |key: &'static str, cx: &mut VisualTestContext| {
            let keystroke = gpui::Keystroke::parse(key).expect("a key");
            cx.simulate_event(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false });
        };
        let let_go = |key: &'static str, cx: &mut VisualTestContext| {
            let keystroke = gpui::Keystroke::parse(key).expect("a key");
            cx.run_until_parked_with_frame();
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
            cx.run_until_parked_with_frame();
        };
        let in_field = |cx: &mut VisualTestContext| {
            let field = panel.read_with(cx, |panel, _| panel.field.clone());
            cx.update(|window, _| field.is_focused(window))
        };
        press("alt-c", cx);
        assert!(!checked.get(), "it waits for the key to be let go");
        let_go("alt-c", cx);
        assert!(checked.get() && !in_field(cx), "the check box has the focus");
        press("alt-f", cx);
        let_go("alt-f", cx);
        assert_eq!(way.get(), 1);
        press("alt-f", cx);
        let_go("alt-f", cx);
        assert_eq!(way.get(), 1);
        // The control shown last has a letter that two have.
        press("alt-n", cx);
        let_go("alt-n", cx);
        assert_eq!(way.get(), 2);
        // Alt may be let go first, and a disabled button does nothing.
        press("alt-p", cx);
        let_go("p", cx);
        press("alt-o", cx);
        let_go("alt-o", cx);
        assert_eq!(*presses.borrow(), ["Press"]);
        // Ctrl too on macOS, no other keys.
        press("ctrl-alt-c", cx);
        let_go("ctrl-alt-c", cx);
        assert_eq!(checked.get(), cfg!(not(target_os = "macos")));
        let before = checked.get();
        cx.simulate_keystrokes("alt-shift-c c cmd-c");
        assert_eq!(checked.get(), before);
        // The setting turns them off.
        cx.update(|window, cx| {
            cx.set_global(UiSettings { mnemonics_in_controls: false, ..Default::default() });
            window.refresh();
        });
        press("alt-c", cx);
        let_go("alt-c", cx);
        assert_eq!(checked.get(), before);
    }

    #[gpui::test]
    fn a_labels_letter_leads_to_its_component(cx: &mut TestAppContext) {
        struct Form(FocusHandle, FocusHandle);
        impl Render for Form {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let label = |text: &str| {
                    let (text, index) = split(replace_mnemonic_ampersand(text).into());
                    let color = gpui::black();
                    LetterLabel { label: div(), text, index: index.expect("a letter"), place: Some((0., 13.)), color, is_enabled: true }
                };
                let field = |id: &'static str, focus: &FocusHandle| div().id(id).track_focus(focus);
                div().child(label("&Name:")).child(field("name", &self.0)).child(label("&Path:")).child(field("path", &self.1))
            }
        }
        cx.update(|cx| crate::init("Islands Light", cx).expect("the theme"));
        let (form, mut cx) = cx.add_window_view(|_, cx| Form(cx.focus_handle().tab_stop(true), cx.focus_handle().tab_stop(true)));
        let cx: &mut VisualTestContext = &mut cx;
        cx.run_until_parked_with_frame();
        let (name, path) = form.read_with(cx, |form, _| (form.0.clone(), form.1.clone()));
        cx.simulate_keystrokes("alt-p");
        assert!(cx.update(|window, _| path.is_focused(window)));
        cx.simulate_keystrokes("alt-n");
        assert!(cx.update(|window, _| name.is_focused(window)));
    }
}
