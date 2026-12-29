// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ide/wizard/AbstractWizard.java
// - platform/platform-api/src/com/intellij/ide/wizard/Step.java
// - platform/platform-api/src/com/intellij/ide/wizard/StepAdapter.java

//! A dialog that asks for something in steps, with buttons that go to the next and the previous one.

use std::rc::Rc;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    Size, Styled, Subscription, Window, div, prelude::FluentBuilder as _, px, size,
};

use crate::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use crate::button::{self, Button};
use crate::dialog::{ConfirmDialog, DialogOptions, DialogResult, DialogWrapper, INSET_X, INSET_Y, is_mac_like};
use crate::help_topics::HelpTopics;
use crate::popup_menu::ActionTexts;
use crate::sliding_panel::{SlidingPanel, SwipeDirection};

/// The gaps of a `JPanel`'s own layout, between the buttons at the left and around them, and those of `createSouthPanel` between
/// the buttons at the right on macOS.
const MAC_GAP: f32 = 5.;
/// Between the buttons elsewhere (`GroupLayout`'s, of related components).
const GAP: f32 = 6.;

type Shown = Rc<dyn Fn(&mut Window, &mut App)>;
type Commit = Rc<dyn Fn(bool, &mut Window, &mut App) -> Result<(), SharedString>>;
type Order = Rc<dyn Fn(usize, &App) -> usize>;
type Watch = Box<dyn FnOnce(&mut Context<Wizard>) -> Subscription>;

/// `Step`.
pub struct WizardStep {
    content: AnyView,
    watch: Watch,
    focus: Option<FocusHandle>,
    shown: Option<Shown>,
    commit: Option<Commit>,
    can_go_on: Option<Rc<dyn Fn(&App) -> bool>>,
}

impl WizardStep {
    /// The buttons follow what `content` tells of its changes (`fireStateChanged`).
    pub fn new<V: Render>(content: Entity<V>) -> Self {
        let watched = content.clone();
        let watch: Watch = Box::new(move |cx| cx.observe(&watched, |_, _, cx| cx.notify()));
        Self { content: content.into(), watch, focus: None, shown: None, commit: None, can_go_on: None }
    }

    /// What has the focus as it shows (`getPreferredFocusedComponent`), the button to the next step otherwise.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// Runs before it shows (`_init`), each time.
    pub fn on_show(mut self, shown: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.shown = Some(Rc::new(shown));
        self
    }

    /// Runs as it is left for another one, or with `true` as the wizard ends (`_commit`). With an error, which shows, it stays.
    pub fn on_commit(mut self, commit: impl Fn(bool, &mut Window, &mut App) -> Result<(), SharedString> + 'static) -> Self {
        self.commit = Some(Rc::new(commit));
        self
    }

    /// Whether the next step can be shown, or the wizard ended (`canGoNext`).
    pub fn can_go_on(mut self, can: impl Fn(&App) -> bool + 'static) -> Self {
        self.can_go_on = Some(Rc::new(can));
        self
    }
}

pub struct WizardOptions {
    pub title: SharedString,
    pub steps: Vec<WizardStep>,
    /// The size of the largest step.
    pub step_size: Size<f32>,
    pub help: Option<&'static str>,
    /// Another order of the steps (`getNextStep`, `getPreviousStep`): what comes after and before one. One without a next one says
    /// itself, and is the last.
    pub next: Option<Order>,
    pub previous: Option<Order>,
}

pub struct Wizard {
    steps: Vec<WizardStep>,
    cards: Entity<SlidingPanel>,
    current: usize,
    help: Option<&'static str>,
    next: Option<Order>,
    previous: Option<Order>,
    cancel_focus: FocusHandle,
    previous_focus: FocusHandle,
    next_focus: FocusHandle,
    _watched: Vec<Subscription>,
}

fn message(key: &str, cx: &App) -> SharedString {
    let text = ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default();
    crate::mnemonic::replace_mnemonic_ampersand(&text).into()
}

impl Wizard {
    /// The dialog's view, for a dialog without buttons of its own; [`Wizard::open`] opens one.
    pub fn new(options: WizardOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let WizardOptions { mut steps, help, next, previous, .. } = options;
        let cards = cx.new(|_| SlidingPanel::default());
        let watched = steps.iter_mut().enumerate().map(|(index, step)| {
            let content = step.content.clone();
            cards.update(cx, |cards, cx| cards.add(index.to_string(), move |_, _| content.clone().into_any_element(), cx));
            std::mem::replace(&mut step.watch, Box::new(|_| Subscription::new(|| ())))(cx)
        });
        let watched = watched.collect();
        let focus = [(); 3].map(|_| cx.focus_handle());
        let [cancel_focus, previous_focus, next_focus] = focus;
        let wizard = Self { steps, cards, current: 0, help, next, previous, cancel_focus, previous_focus, next_focus, _watched: watched };
        wizard.update_step(window, cx);
        wizard
    }

    /// Opens it over `parent`; `on_close` hears whether it was ended by its last button.
    pub fn open(options: WizardOptions, parent: &mut Window, on_close: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
        let title = options.title.clone();
        let content = Self::size(options.step_size, cx);
        let wizard = cx.new(|cx| Self::new(options, parent, cx));
        let focus = wizard.read(cx).focus_of_step();
        let options = DialogOptions { content_border: false, focus: Some(focus), ..DialogOptions::new(title, wizard, content) };
        DialogWrapper::open(options, parent, move |result, cx| on_close(result != DialogResult::Cancel, cx), cx);
    }

    /// The size of the view with steps of `step`.
    pub fn size(step: Size<f32>, cx: &App) -> Size<f32> {
        size(step.width + 2. * INSET_X, step.height + 2. * INSET_Y + Self::south_height(cx))
    }

    fn south_height(cx: &App) -> f32 {
        button::height(cx) + if is_mac_like(cx) { 2. * MAC_GAP } else { 0. }
    }

    /// Shows a step at once.
    pub fn show(&mut self, step: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.current = step;
        self.update_step(window, cx);
        self.cards.update(cx, |cards, cx| cards.show(&step.to_string(), window, cx));
        cx.notify();
    }

    pub fn current(&self) -> usize {
        self.current
    }

    fn next_step(&self, cx: &App) -> usize {
        self.next.as_ref().map_or(self.current + 1, |next| next(self.current, cx)).min(self.steps.len().saturating_sub(1))
    }

    fn is_last(&self, cx: &App) -> bool {
        self.current + 1 == self.steps.len() || self.next_step(cx) == self.current
    }

    fn can_go_on(&self, cx: &App) -> bool {
        self.steps.get(self.current).and_then(|step| step.can_go_on.as_ref()).is_none_or(|can| can(cx))
    }

    fn focus_of_step(&self) -> FocusHandle {
        self.steps.get(self.current).and_then(|step| step.focus.clone()).unwrap_or_else(|| self.next_focus.clone())
    }

    /// Runs what the step does before it shows.
    fn update_step(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shown) = self.steps.get(self.current).and_then(|step| step.shown.clone()) {
            shown(window, cx);
        }
    }

    /// Whether the step can be left. Shows its error if not.
    fn commit(&self, ends: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(commit) = self.steps.get(self.current).and_then(|step| step.commit.clone()) else { return true };
        let Err(message) = commit(ends, window, cx) else { return true };
        let options = AlertOptions {
            title: ActionTexts::message("messages.CommonBundle", "title.error", &[], cx).unwrap_or_else(|| "Error".into()),
            message,
            options: vec!["OK".into()],
            default: 0,
            icon: AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        AlertDialog::show(options, window, |_, _| {}, cx);
        false
    }

    fn go(&mut self, to: usize, direction: SwipeDirection, window: &mut Window, cx: &mut Context<Self>) {
        self.current = to;
        self.update_step(window, cx);
        self.cards.update(cx, |cards, cx| cards.swipe(&to.to_string(), direction, |_, _| {}, window, cx));
        window.focus(&self.focus_of_step(), cx);
        cx.notify();
    }

    /// `proceedToNextStep`: to the next step, or from the last one to the end.
    pub fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_go_on(cx) {
            return;
        }
        let ends = self.is_last(cx);
        if !self.commit(ends, window, cx) {
            return;
        }
        match ends {
            true => window.defer(cx, |window, cx| DialogWrapper::close_window(DialogResult::Button(0), window, cx)),
            false => self.go(self.next_step(cx), SwipeDirection::Forward, window, cx),
        }
    }

    /// `doPreviousAction`.
    pub fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current == 0 || !self.commit(false, window, cx) {
            return;
        }
        let to = self.previous.as_ref().map_or(self.current - 1, |previous| previous(self.current, cx));
        self.go(to, SwipeDirection::Backward, window, cx);
    }

    /// `updateButtons`.
    fn next_text(&self, cx: &App) -> SharedString {
        let key = match (self.is_last(cx), self.steps.len() > 1) {
            (true, true) => "button.create",
            (true, false) => return "OK".into(),
            (false, _) => "button.wizard.next",
        };
        message(key, cx)
    }
}

impl Render for Wizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let texts = [message("button.wizard.previous", cx), self.next_text(cx), "Cancel".into()];
        let mac = is_mac_like(cx);
        // `linkSize`, of those that show.
        let linked = texts.iter().skip(usize::from(self.current == 0)).map(|text| Button::width(text, window, cx)).fold(0., f32::max);
        let width = |button: Button| if mac { button } else { button.min_width(linked) };
        let [previous, next, cancel] = texts;
        let previous = (self.current > 0).then(|| {
            let button = Button::new("wizard-previous", previous).focus_handle(self.previous_focus.clone());
            width(button).on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))
        });
        let next = Button::new("wizard-next", next).focus_handle(self.next_focus.clone()).default_button(true);
        let next = width(next).enabled(self.can_go_on(cx)).on_click(cx.listener(|this, _, window, cx| this.go_on(window, cx)));
        let cancel = Button::new("wizard-cancel", cancel).focus_handle(self.cancel_focus.clone());
        let cancel = width(cancel).on_click(|_, window, cx| DialogWrapper::close_window(DialogResult::Cancel, window, cx));
        let help = self.help.map(|topic| HelpTopics::button("wizard-help", topic, cx));
        let row = div().flex_none().flex().h(px(Self::south_height(cx)));
        let row = match mac {
            true => {
                let left = div().flex().items_center().px(px(MAC_GAP)).gap(px(MAC_GAP)).children(help).child(cancel);
                row.items_center().child(left).child(div().flex_1()).child(div().flex().gap(px(MAC_GAP)).children(previous).child(next))
            }
            false => row.children(help).child(div().flex_1()).child(div().flex().gap(px(GAP)).children(previous).child(next).child(cancel)),
        };
        let help = self.help;
        div()
            .size_full()
            .flex()
            .flex_col()
            .px(px(INSET_X))
            .py(px(INSET_Y))
            .on_action(cx.listener(|this, _: &ConfirmDialog, window, cx| this.go_on(window, cx)))
            .when(help.is_some(), |wizard| wizard.on_key_down(move |event, _, cx| HelpTopics::key(help, event, cx)))
            .child(div().flex_1().min_h_0().child(self.cards.clone()))
            .child(row)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;

    struct Page(FocusHandle);

    impl Page {
        fn new(cx: &mut Context<Self>) -> Self {
            Self(cx.focus_handle())
        }
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().track_focus(&self.0)
        }
    }

    #[gpui::test]
    fn goes_through_the_steps(cx: &mut TestAppContext) {
        go_through_the_steps(cx);
    }

    #[gpui::test]
    fn goes_through_the_steps_with_the_buttons_of_other_systems(cx: &mut TestAppContext) {
        cx.update(|cx| crate::window_header::imitate(None, Default::default(), cx));
        go_through_the_steps(cx);
    }

    fn go_through_the_steps(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        cx.update(crate::dialog::bind_keys);
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let ready = Rc::new(std::cell::Cell::new(false));
        let (_, mut main) = cx.add_window_view(|_, cx| Page::new(cx));
        main.update(|window, cx| {
            let step = |name: &'static str, cx: &mut App| {
                let (shown, left) = (log.clone(), log.clone());
                WizardStep::new(cx.new(Page::new))
                    .on_show(move |_, _| shown.borrow_mut().push(format!("show {name}")))
                    .on_commit(move |ends, _, _| Ok(left.borrow_mut().push(format!("leave {name} {ends}"))))
            };
            let can = ready.clone();
            // The button of a step that can't be left yet can't have the focus.
            let page = cx.new(Page::new);
            let focus = page.read(cx).0.clone();
            let mut second = step("b", cx).focus(focus).can_go_on(move |_| can.get());
            second.content = page.into();
            let steps = vec![step("a", cx), second, step("skipped", cx), step("c", cx)];
            let options = WizardOptions {
                title: "Wizard".into(),
                steps,
                step_size: size(200., 100.),
                help: None,
                next: Some(Rc::new(|step, _| if step == 1 { 3 } else { step + 1 })),
                previous: Some(Rc::new(|step, _| if step == 3 { 1 } else { step - 1 })),
            };
            let closed = log.clone();
            Wizard::open(options, window, move |ended, _| closed.borrow_mut().push(format!("closed {ended}")), cx);
        });
        cx.run_until_parked();
        let window = *cx.windows().last().expect("the dialog");
        let mut dialog = VisualTestContext::from_window(window, cx);
        let said = || std::mem::take(&mut *log.borrow_mut()).join(", ");
        assert_eq!(said(), "show a");
        // The button to the next step has the focus, and Enter presses it.
        dialog.simulate_keystrokes("enter");
        assert_eq!(said(), "leave a false, show b");
        dialog.simulate_keystrokes("enter");
        assert_eq!(said(), "");
        ready.set(true);
        dialog.simulate_keystrokes("enter");
        assert_eq!(said(), "leave b false, show c");
        let content =
            window.downcast::<DialogWrapper>().and_then(|window| window.read_with(&dialog, |dialog, _| dialog.content_view()).ok());
        let wizard = content.and_then(|content| content.downcast::<Wizard>().ok()).expect("a wizard");
        dialog.update(|window, cx| wizard.update(cx, |wizard, cx| wizard.go_back(window, cx)));
        assert_eq!((said().as_str(), wizard.read_with(&dialog, |wizard, _| wizard.current())), ("leave c false, show b", 1));
        dialog.simulate_keystrokes("enter enter");
        dialog.run_until_parked();
        assert_eq!(said(), "leave b false, show c, leave c true, closed true");
    }
}
