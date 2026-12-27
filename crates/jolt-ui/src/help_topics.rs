// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/help/HelpManager.java
// - platform/platform-api/src/com/intellij/openapi/ui/DialogWrapper.java (createHelpButton, doHelpAction, registerKeyboardShortcuts)

//! The help of dialogs (`HelpManager`): each names its topic, whose page the help button, the keymap's Context Help and the Help key
//! open. Which page that is, or whether there are any, the application tells with [`HelpTopics`]; until it does, the buttons are
//! marked as doing nothing.

use std::rc::Rc;

use gpui::{AnyElement, App, Global, KeyDownEvent, SharedString};

use crate::button::HelpButton;
use crate::help_tooltip::HelpTooltip;
use crate::popup_menu::{ActionKeystrokes, ActionTexts};

/// Opens the page of a topic (`HelpManager.invokeHelp`).
#[derive(Clone)]
pub struct HelpTopics(pub Rc<dyn Fn(&str, &mut App)>);

impl Global for HelpTopics {}

impl HelpTopics {
    pub fn open(topic: &str, cx: &mut App) {
        if let Some(HelpTopics(open)) = cx.try_global::<Self>().cloned() {
            open(topic, cx);
        }
    }

    /// The help button for a topic (`createHelpButton`), with the button's own tooltip (`setHelpTooltip`).
    pub fn button(id: &'static str, topic: impl Into<SharedString>, cx: &App) -> AnyElement {
        let text = Self::description(cx);
        Self::button_with(id, topic, HelpTooltip::by_place(move |_, _| Some(text.clone())), cx)
    }

    pub fn button_with(id: &'static str, topic: impl Into<SharedString>, tooltip: HelpTooltip, cx: &App) -> AnyElement {
        let topic = topic.into();
        let button = HelpButton::new(id).tooltip(tooltip).on_click(move |_, _, cx| Self::open(&topic, cx));
        crate::unported::wrap(button, !cx.has_global::<Self>())
    }

    /// A key pressed in a dialog, which nothing in it took: whether it asked for the help and there is a topic.
    pub fn key(topic: Option<&str>, event: &KeyDownEvent, cx: &mut App) {
        let asks = event.keystroke.key == "help" || ActionKeystrokes::matches("ContextHelp", &event.keystroke, cx);
        if let Some(topic) = topic.filter(|_| asks) {
            Self::open(topic, cx);
            cx.stop_propagation();
        }
    }

    pub fn description(cx: &App) -> SharedString {
        ActionTexts::message("messages.ActionsBundle", "action.HelpTopics.description", &[], cx)
            .unwrap_or_else(|| "Show help contents".into())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, TestAppContext, VisualTestContext, div, size};

    use super::*;
    use crate::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
    use crate::dialog::{DialogButton, DialogOptions, DialogWrapper};

    struct Nothing;

    impl gpui::Render for Nothing {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            div()
        }
    }

    type Asked = Rc<RefCell<Vec<String>>>;

    /// Opens a dialog over an empty window, and what is asked for.
    fn opened(open: impl FnOnce(&gpui::Window, &mut App), cx: &mut TestAppContext) -> (VisualTestContext, Asked) {
        let asked = Asked::default();
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::dialog::bind_keys(cx);
            crate::alert_dialog::bind_keys(cx);
            cx.set_global(ActionKeystrokes(Rc::new(|id| if id == "ContextHelp" { vec!["f1".into()] } else { Vec::new() })));
            let asked = asked.clone();
            cx.set_global(HelpTopics(Rc::new(move |topic, _| asked.borrow_mut().push(topic.to_owned()))));
        });
        let owner = cx.add_window(|_, _| Nothing);
        owner.update(cx, |_, window, cx| open(window, cx)).expect("the window");
        cx.run_until_parked_with_frame();
        let dialog = cx.windows().into_iter().find(|window| *window != *owner).expect("the dialog");
        (VisualTestContext::from_window(dialog, cx), asked)
    }

    fn press_space(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("space");
        cx.simulate_event(gpui::KeyUpEvent { keystroke: gpui::Keystroke::parse("space").expect("a key") });
    }

    /// The help button comes after the others in a message (the reference build's order).
    #[gpui::test]
    fn a_message_has_its_help_last(cx: &mut TestAppContext) {
        let options = AlertOptions {
            title: "Trust?".into(),
            message: "A message".into(),
            options: vec!["Yes".into(), "No".into()],
            default: 0,
            icon: AlertIcon::Warning,
            do_not_ask: None,
            help: Some("trust"),
        };
        let (mut cx, asked) = opened(|window, cx| AlertDialog::show(options, window, |_, _| {}, cx), cx);
        cx.simulate_keystrokes("f1");
        assert_eq!(asked.take(), ["trust"]);
        // From the first of its two buttons, which has the focus, to the second, and on.
        cx.simulate_keystrokes("tab tab");
        press_space(&mut cx);
        assert_eq!(asked.take(), ["trust"]);
    }

    #[gpui::test]
    fn a_dialog_has_its_help_first(cx: &mut TestAppContext) {
        let open = |window: &gpui::Window, cx: &mut App| {
            let options = DialogOptions {
                buttons: vec![DialogButton::new("Cancel"), DialogButton::new("Apply").enabled_when(|_| false), DialogButton::default("OK")],
                help: Some("remotes"),
                ..DialogOptions::new("Remotes", cx.new(|_| Nothing), size(300., 100.))
            };
            DialogWrapper::open(options, window, |_, _| {}, cx);
        };
        let (mut cx, asked) = opened(open, cx);
        cx.simulate_keystrokes("help");
        assert_eq!(asked.take(), ["remotes"]);
        // OK has the focus. The arrows skip the disabled button and leave the help button out, and go to the first one here.
        let first = if cfg!(target_os = "macos") { "left" } else { "right right" };
        cx.simulate_keystrokes(first);
        cx.simulate_keystrokes("shift-tab");
        press_space(&mut cx);
        assert_eq!(asked.take(), ["remotes"]);
    }
}
