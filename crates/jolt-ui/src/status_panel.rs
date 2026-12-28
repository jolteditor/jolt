// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/StatusPanel.java.

//! What came of something a form does, such as trying a connection: a turning icon while it goes on, then a line that says it went
//! well or what went wrong (`StatusPanel`).

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div, px,
};

use crate::error_label::ErrorLabel;
use crate::spinning_icon::SpinningIcon;
use crate::text_metrics::centered;
use crate::{ActiveTheme as _, FontMetrics, icon};

const ICON_SIZE: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_GAP: f32 = 4.;
/// The label's border at the top, the left and the right (`EmptyBorder(4, 10, 0, 2)`).
const INSETS: (f32, f32, f32) = (4., 10., 2.);

#[derive(Default)]
enum Shown {
    #[default]
    Nothing,
    Progress(Entity<SpinningIcon>),
    Message {
        text: SharedString,
        is_error: bool,
    },
}

/// The panel, which takes no room while there is nothing to say.
#[derive(Default)]
pub struct StatusPanel {
    shown: Shown,
    /// Counts what was begun: only the last one's outcome shows.
    begun: usize,
}

/// Something that goes on, which is told how it ended (`StatusPanel.Action`). Only the first outcome counts, and none once
/// something else began.
pub struct StatusAction {
    panel: WeakEntity<StatusPanel>,
    begun: usize,
}

impl StatusPanel {
    /// Something begins. The panel shows a turning icon, unless the form has one of its own (`progress`).
    pub fn progress(&mut self, shows_icon: bool, cx: &mut Context<Self>) -> StatusAction {
        self.begun += 1;
        self.shown = if shows_icon { Shown::Progress(cx.new(|_| SpinningIcon::default())) } else { Shown::Nothing };
        cx.notify();
        StatusAction { panel: cx.weak_entity(), begun: self.begun }
    }

    /// Shows nothing, whatever still goes on (`resetState`).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.begun += 1;
        self.shown = Shown::Nothing;
        cx.notify();
    }

    /// What went wrong last, if anything did (`getError`).
    pub fn error(&self) -> Option<&SharedString> {
        match &self.shown {
            Shown::Message { text, is_error: true } => Some(text),
            _ => None,
        }
    }
}

impl StatusAction {
    /// It is over, with nothing to say.
    pub fn done(self, cx: &mut gpui::App) {
        self.end(Shown::Nothing, cx);
    }

    /// It went well.
    pub fn done_with(self, message: impl Into<SharedString>, cx: &mut gpui::App) {
        self.end(Shown::Message { text: message.into(), is_error: false }, cx);
    }

    pub fn failed(self, message: impl Into<SharedString>, cx: &mut gpui::App) {
        self.end(Shown::Message { text: message.into(), is_error: true }, cx);
    }

    fn end(self, shown: Shown, cx: &mut gpui::App) {
        let end = |panel: &mut StatusPanel, cx: &mut Context<StatusPanel>| {
            if panel.begun == self.begun {
                panel.shown = shown;
                cx.notify();
            }
        };
        self.panel.update(cx, end).ok();
    }
}

impl Render for StatusPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (text, is_error) = match &self.shown {
            Shown::Nothing => return div().into_any_element(),
            Shown::Progress(icon) => return div().w_full().h(px(ICON_SIZE)).flex().justify_center().child(icon.clone()).into_any_element(),
            Shown::Message { text, is_error } => (text.clone(), *is_error),
        };
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let (picture, color) = if is_error {
            ("expui/actions/lightning.svg", ErrorLabel::red(cx))
        } else {
            // `JBColor.DARK_GRAY`.
            let gray = if theme.is_dark() { 0xC0C0C0 } else { 0x404040 };
            ("expui/general/inspections/inspectionsOK.svg", gpui::Hsla::from(gpui::rgb(gray)))
        };
        let (top, left, right) = INSETS;
        let height = (metrics.height as f32).max(ICON_SIZE);
        let baseline = metrics.label_baseline(0, height as i32);
        let text = crate::form::text_at(text, 0., baseline, theme.ui_font_size, color, cx);
        div()
            .id("status")
            .w_full()
            .pt(px(top))
            .pl(px(left))
            .pr(px(right))
            .child(
                div()
                    .relative()
                    .h(px(height))
                    .child(div().absolute().left_0().top(px(centered(height, ICON_SIZE))).child(icon(picture)))
                    .child(div().absolute().top_0().bottom_0().right_0().left(px(ICON_SIZE + ICON_GAP)).overflow_hidden().child(text)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn only_the_last_thing_begun_ends_with_a_message(cx: &mut TestAppContext) {
        let panel = cx.new(|_| StatusPanel::default());
        let begin = |cx: &mut TestAppContext| panel.update(cx, |panel, cx| panel.progress(true, cx));
        let error = |cx: &mut TestAppContext| panel.read_with(cx, |panel, _| panel.error().cloned());
        let (first, second) = (begin(cx), begin(cx));
        cx.update(|cx| first.failed("No server there", cx));
        assert_eq!(error(cx), None);
        assert!(panel.read_with(cx, |panel, _| matches!(panel.shown, Shown::Progress(_))));
        cx.update(|cx| second.failed("Wrong password", cx));
        assert_eq!(error(cx).as_deref(), Some("Wrong password"));
        let third = begin(cx);
        assert_eq!(error(cx), None);
        panel.update(cx, |panel, cx| panel.reset(cx));
        cx.update(|cx| third.done_with("Connected", cx));
        assert!(panel.read_with(cx, |panel, _| matches!(panel.shown, Shown::Nothing)));
    }
}
