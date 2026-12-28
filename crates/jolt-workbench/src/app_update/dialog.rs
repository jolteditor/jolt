// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateInfoPanel.kt
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/PlatformUpdateDialog.java
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/NoUpdatesDialog.java

//! The dialog about a new version (`PlatformUpdateDialog`): what is new in it, and whether to get it.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, size,
};
use jolt_ui::dialog::{ButtonOrder, DialogButton, DialogOptions, DialogResult, DialogWrapper, SouthInsets};
use jolt_ui::documentation_pane::MarkdownText;
use jolt_ui::form_layout::{COMPONENT_GAP, Cell, SMALL_ROW_GAP};
use jolt_ui::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActiveTheme as _, FontMetrics};
use jolt_update::Update;

use super::popup::ide;

/// `DEFAULT_PREF_SIZE`.
const SIZE: (f32, f32) = (540., 460.);
/// `LEFT_RIGHT_GAP`, and the other gaps of `createUpdateInfoPanel`.
const SIDE: f32 = 20.;
const TOP: f32 = 20.;
const INFO_BOTTOM: f32 = 6.;
const INFO_RIGHT: f32 = 6.;
const BOTTOM: f32 = 12.;
/// The text pane's border (`JBUI.Borders.emptyRight(12)`).
const TEXT_RIGHT: f32 = 12.;
/// `JBFont.label().biggerOn(7f)`.
const TITLE_BIGGER: f32 = 7.;
/// The scroll pane's `minimumSize`.
const LEAST_TEXT: (f32, f32) = (200., 100.);
/// Between the heading's row and the text's, with its `BottomGap.SMALL`.
const HEADING_GAP: f32 = COMPONENT_GAP + SMALL_ROW_GAP + COMPONENT_GAP;
/// `createSouthPanel`'s border, with `V_COMPONENT_GAP`.
const SOUTH: SouthInsets = SouthInsets { top: 3., side: SIDE, bottom: 8. + 3., line: false };

/// What the user chose; closing the dialog leaves the update for later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Skip,
    Later,
    Download,
}

impl Choice {
    fn button(self, cx: &App) -> DialogButton {
        match self {
            Self::Skip => DialogButton::new(button("updates.skip.update.button", cx)),
            Self::Later => DialogButton::new(button("updates.remind.later.button", cx)),
            Self::Download => DialogButton::default(button("updates.download.patch.button", cx)),
        }
    }
}

struct UpdateInfo {
    title: SharedString,
    notes: String,
    /// The versions and the download's size.
    versions: SharedString,
    configure: SharedString,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

/// A size in megabytes as the feed's sizes are shown, at least 1.
pub(crate) fn megabytes(bytes: u64) -> String {
    (bytes >> 20).max(1).to_string()
}

/// A bundle's button text, its mnemonic marked.
pub(super) fn button(key: &str, cx: &App) -> SharedString {
    jolt_ui::mnemonic::replace_mnemonic_ampersand(&ide(key, &[], cx)).into()
}

pub(crate) fn show(
    product: &str,
    version: &str,
    update: &Update,
    parent: &Window,
    on_close: impl FnOnce(Choice, &mut App) + 'static,
    cx: &mut App,
) {
    let new = update.version.to_string();
    let scroll = ScrollHandle::new();
    let content = cx.new(|cx| UpdateInfo {
        title: ide("updates.new.title", &[&new], cx),
        notes: update.notes.clone(),
        versions: ide("updates.from.to.size", &[version, &new, &megabytes(update.size())], cx),
        configure: ide("updates.configure.updates.label", &[], cx),
        scrollbar: scrollbar::for_handle(&scroll, cx),
        scroll,
    });
    // The cancel button is the left one on macOS (`DialogWrapper.sortActionsOnMac`).
    let mut choices = [Choice::Skip, Choice::Later, Choice::Download];
    if jolt_ui::dialog::is_mac_like(cx) {
        choices.swap(0, 1);
    }
    // Jolt has no updates of plugins, which `updates.dialog.title` names too.
    let title = format!("{product} {}", ide("updates.settings.title", &[], cx));
    let options = DialogOptions {
        buttons: choices.iter().map(|choice| choice.button(cx)).collect(),
        button_order: ButtonOrder::AsGiven,
        content_border: false,
        south_insets: SOUTH,
        content_min_size: Some(least_size(cx)),
        ..DialogOptions::new(title, content, size(SIZE.0, SIZE.1))
    };
    let closed = move |result: DialogResult, cx: &mut App| {
        on_close(if let DialogResult::Button(index) = result { choices[index] } else { Choice::Later }, cx);
    };
    DialogWrapper::open(options, parent, closed, cx);
}

/// The metrics of the heading's font and of the labels'.
fn metrics(cx: &App) -> (FontMetrics, FontMetrics) {
    let theme = cx.theme();
    let of = |size| FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
    (of(theme.ui_font_size + px(TITLE_BIGGER)), of(theme.ui_font_size))
}

/// The panel's least size: its rows with the text's least.
fn least_size(cx: &App) -> gpui::Size<f32> {
    let (title, label) = metrics(cx);
    let info = TOP + COMPONENT_GAP + title.height as f32 + HEADING_GAP + LEAST_TEXT.1 + COMPONENT_GAP + INFO_BOTTOM;
    let additional = 2. * (COMPONENT_GAP + label.height as f32) + BOTTOM;
    size(LEAST_TEXT.0 + SIDE + INFO_RIGHT, info + 1. + additional)
}

impl Render for UpdateInfo {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.color_or("Panel.background", 0x2B2D30);
        let bar = if scrollbar::style(cx) == scrollbar::Style::Legacy { f32::from(scrollbar::THICKNESS) } else { 0. };
        let width = f32::from(window.viewport_size().width) - SIDE - INFO_RIGHT - TEXT_RIGHT - bar;
        let title_size = theme.ui_font_size + px(TITLE_BIGGER);
        let (title, label) = metrics(cx);
        let line = |text: &SharedString, metrics: &FontMetrics, size: gpui::Pixels, color: gpui::Hsla| {
            let top = metrics.top_for_baseline(metrics.ascent);
            let line = div().absolute().left_0().top(top).line_height(metrics.line_height()).text_size(size).text_color(color);
            div().relative().flex_none().h(px(metrics.height as f32)).child(line.whitespace_nowrap().child(text.clone()))
        };
        let notes = MarkdownText::new(self.notes.clone(), width.max(0.), background);
        let notes =
            div().id("update-notes").size_full().overflow_y_scroll().restrict_scroll_to_axis().track_scroll(&self.scroll).child(notes);
        let pane = scrollbar::vertical_pane(notes, &self.scroll, &self.scrollbar, cx).size_full();
        // The rows of the panel: each with its component gap, and the title's `BottomGap.SMALL`.
        let info = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .pt(px(TOP + COMPONENT_GAP))
            .pl(px(SIDE))
            .pr(px(INFO_RIGHT))
            .pb(px(COMPONENT_GAP + INFO_BOTTOM))
            .child(line(&self.title, &title, title_size, theme.color_or("Label.foreground", 0xD1D3D9)))
            .child(div().flex_1().min_h_0().mt(px(HEADING_GAP)).child(pane));
        let separator = theme.color_or("Separator.separatorColor", 0x393B40);
        let faint = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x868A91);
        let configure = LinkLabel::new("update-configure", self.configure.clone()).action().on_click(|_, window, cx| {
            DialogWrapper::close_window(DialogResult::Cancel, window, cx);
            jolt_settings::open_at(None, jolt_settings::UPDATES, cx);
        });
        div().size_full().flex().flex_col().child(info).child(div().flex_none().h(px(1.)).w_full().bg(separator)).child(
            div()
                .flex_none()
                .px(px(SIDE))
                .pt(px(COMPONENT_GAP))
                .pb(px(BOTTOM))
                .child(line(&self.versions, &label, theme.ui_font_size, faint))
                .child(div().mt(px(COMPONENT_GAP)).px(px(ACTION_FOCUS_INSET)).flex().child(configure)),
        )
    }
}

/// The message area's insets above it, and the spacer under it: a panel without a component, so its flow layout's two gaps.
const MESSAGE_GAP: f32 = 10.;
const SPACER: f32 = 2. * 5.;

/// `NoUpdatesDialog`, as the settings page has it: without the link to that page.
pub(crate) fn show_no_updates(title: SharedString, text: SharedString, parent: &Window, cx: &mut App) {
    let label = Cell::label(text.clone(), parent, cx);
    let (width, height) = (label.width, label.height + MESSAGE_GAP + SPACER);
    let content = cx.new(|_| NoUpdates { text });
    let options =
        DialogOptions { buttons: vec![DialogButton::default("Close")], ..DialogOptions::new(title, content, size(width, height)) };
    DialogWrapper::open(options, parent, |_, _| {}, cx);
}

/// `NoUpdatesPanel`: the message area under the label is empty.
struct NoUpdates {
    text: SharedString,
}

impl Render for NoUpdates {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(Cell::label(self.text.clone(), window, cx).element)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_are_whole_megabytes() {
        assert_eq!(super::megabytes(44 * 1024 * 1024 + 900_000), "44");
        assert_eq!(super::megabytes(10), "1");
    }
}
