// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ParameterInfoController.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ParameterInfoControllerBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ShowParameterInfoHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/AutoPopupControllerImpl.java
// - platform/lsp-impl/src/impl/features/parameterInfo/LspParameterInfoTypedHandler.kt

//! Parameter info: what the call at the caret takes, over its line, asked for or a while after an opening parenthesis.

use jolt_ui::parameter_info::ParameterInfo;

use super::*;
use crate::settings::CompletionSettings;

/// `ParameterInfoControllerBase.DELAY`.
const UPDATE_DELAY: Duration = Duration::from_millis(200);

/// Knows what calls take.
pub trait ParameterInfoProvider {
    /// What the call at an offset takes, if there is anyone to ask.
    fn parameters(&self, offset: usize, cx: &mut App) -> Option<gpui::Task<Option<ParameterInfo>>>;
    /// Whether there is anyone to ask.
    fn is_available(&self, cx: &App) -> bool;
    /// Whether typing a character asks.
    fn asks_after(&self, character: char, cx: &App) -> bool;
}

#[derive(Default)]
pub(super) struct ParameterHint {
    provider: Option<Rc<dyn ParameterInfoProvider>>,
    shown: Option<Shown>,
    /// It will show by itself.
    automatic: Option<gpui::Task<()>>,
    request: Option<gpui::Task<()>>,
    /// The text has changed since the last question.
    pub(super) text_changed: bool,
}

struct Shown {
    info: ParameterInfo,
    /// The place it points at: the caret's at the last answer.
    offset: usize,
    /// The caret's place at the last question.
    asked_at: usize,
}

impl Editor {
    pub fn set_parameter_info_provider(&mut self, provider: Option<Rc<dyn ParameterInfoProvider>>) {
        self.parameters.provider = provider;
    }

    /// What shows now, for the debug port.
    /// Whether there is anyone to ask what a call takes.
    pub(super) fn has_parameter_info(&self, cx: &App) -> bool {
        !self.viewer && self.parameters.provider.as_ref().is_some_and(|provider| provider.is_available(cx))
    }

    pub fn parameter_info(&self) -> Option<&ParameterInfo> {
        self.parameters.shown.as_ref().map(|shown| &shown.info)
    }

    /// Shows what the call at the caret takes, or what it takes now (`ShowParameterInfoHandler.invoke`, `updateComponent`).
    pub(super) fn ask_for_parameters(&mut self, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(provider) = self.parameters.provider.clone() else { return };
        self.parameters.request = Some(cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            // What is asked hears of the text's last change first.
            let Ok((offset, asked)) = this.update(cx, |this, cx| {
                let offset = this.caret_offset();
                (offset, provider.parameters(offset, cx))
            }) else {
                return;
            };
            let info = match asked {
                Some(asked) => asked.await,
                None => None,
            };
            this.update(cx, |this, cx| {
                // The caret has moved on (`expireWhen`): asked again if it shows.
                if this.caret_offset() != offset {
                    return;
                }
                this.parameters.shown = info.map(|info| Shown { info, offset, asked_at: offset });
                cx.notify();
            })
            .ok();
        }));
    }

    /// `AutoPopupController.cancelAllRequests`.
    pub(super) fn cancel_automatic_parameters(&mut self) {
        self.parameters.automatic = None;
    }

    /// Shows it in a while if the caret, or the selected place to fill in, follows a character that asks
    /// (`autoPopupParameterInfo`).
    pub(super) fn show_parameters_automatically(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.parameters.automatic = None;
        let settings = CompletionSettings::get(cx);
        let Some(provider) = self.parameters.provider.clone().filter(|_| settings.parameter_info && !self.viewer) else { return };
        let before = self.selected_chars().0.checked_sub(1);
        let before = before.map(|before| self.position_of(before));
        let Some(typed) = before.and_then(|before| self.document.char_at(before.line, before.column)) else { return };
        if !provider.asks_after(typed, cx) {
            return;
        }
        self.parameters.automatic = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(settings.parameter_info_delay_ms)).await;
            this.update_in(cx, |_, window, cx| {
                // This task is done.
                cx.defer_in(window, |this, window, cx| this.ask_for_parameters(Duration::ZERO, window, cx));
            })
            .ok();
        }));
    }

    /// Hides what the editor's hints show, as another tab is selected.
    pub fn hide_hints(&mut self, cx: &mut Context<Self>) {
        self.cancel_automatic_parameters();
        self.hide_parameters(cx);
        self.hide_fragment(|_| true, cx);
        self.hide_selection_toolbar(cx);
        self.hint = None;
    }

    /// Hides it; whether it showed.
    pub(super) fn hide_parameters(&mut self, cx: &mut Context<Self>) -> bool {
        self.parameters.request = None;
        let shown = self.parameters.shown.take().is_some();
        if shown {
            cx.notify();
        }
        shown
    }

    /// Follows the caret and the text a while after they change (`rescheduleUpdate`), and hides it once its line has left
    /// the view.
    pub(super) fn watch_parameters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let caret = self.caret_offset();
        let changed = std::mem::take(&mut self.parameters.text_changed);
        let Some(shown) = &mut self.parameters.shown else { return };
        if changed || shown.asked_at != caret {
            shown.asked_at = caret;
            self.ask_for_parameters(UPDATE_DELAY, window, cx);
        }
    }

    pub(super) fn render_parameters(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let shown = self.parameters.shown.as_ref()?;
        let info = shown.info.clone();
        // `chooseBestHintPosition`: away from the list of suggestions.
        let position = if self.completion_is_above() { HintPosition::Below } else { HintPosition::Above };
        let line_height = self.metrics(cx).line_height as f32;
        let (x, y) = self.hint_place(shown.offset, cx);
        let origin = point(self.text_x(cx), px(0.)) - self.scroll;
        let this = cx.weak_entity();
        Some(jolt_ui::size_aware::with_allocation(move |bounds, window, cx| {
            let line = (f32::from(bounds.origin.x + origin.x) + x, f32::from(bounds.origin.y + origin.y) + y);
            let hide = move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.hide_parameters(cx)).ok();
            };
            // `updateScrollableHintPosition`.
            if line.1 + line_height <= f32::from(bounds.top()) || line.1 >= f32::from(bounds.bottom()) {
                window.defer(cx, hide);
                return div().into_any_element();
            }
            info.render(line, line_height, position, hide, window, cx)
        }))
    }
}
