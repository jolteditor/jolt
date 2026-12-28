// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/MultilinePopupBuilder.java
// - platform/lang-impl/src/com/intellij/util/textCompletion/TextCompletionProviderBase.java
// - platform/lang-impl/src/com/intellij/util/textCompletion/ValuesCompletionProvider.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorTablessBorder.java

//! The popup the log's filters show for Select… (`MultilinePopupBuilder`): an editor of values,
//! one a line or separated by the given characters, with an ad telling how to finish. Cmd+Enter
//! (Ctrl+Enter) closes it with the values; Escape or a click outside cancels it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point,
    Render, Styled, Window, div, px,
};
use jolt_editor::{Document, Editor, EditorEvent, FieldValue, FieldValues, ValuesKind};
use jolt_ui::ActiveTheme;
use jolt_ui::window_mouse::{WindowMouse, resize_zones};

/// `MultilinePopupBuilder.SEPARATORS`.
pub const SEPARATORS: &[char] = &['|', '\n'];
/// The popup's least size (`setMinimumSize(new JBDimension(200, 90))`).
const MIN_WIDTH: f32 = 200.;
const MIN_HEIGHT: f32 = 90.;
/// `setupTextField`'s empty border around the field, and the editor's own border
/// (`EditorTablessBorder`, a `SideBorder` a pixel wide).
const FIELD_BORDER: f32 = 2.;
const EDITOR_BORDER: f32 = 1.;

/// `getSeparatorsText`: the separators by name, new lines as such, joined by "or".
fn separators_text(separators: &[char]) -> String {
    let mut text = String::new();
    for &separator in separators {
        let name = if separator == '\n' { "new lines".to_owned() } else { separator.to_string() };
        if text.is_empty() {
            text = name;
        } else {
            text.push_str(&format!(" or {name}"));
        }
    }
    text
}

/// The completion of these values (`MyCompletionProvider`). `typed` tells what is typed of one, else all since the last
/// separator is.
pub fn completion(values: Vec<String>, typed: Option<fn(&str) -> &str>) -> FieldValues {
    fn since_separator(before: &str) -> &str {
        before.rsplit(SEPARATORS).next().unwrap_or_default()
    }
    let values: Vec<FieldValue> = values.into_iter().map(|value| gpui::SharedString::from(value).into()).collect();
    // VcsLogBundle's `vcs.log.filter.popup.advertisement.text`.
    let tip = format!("Select one or more values separated with {}", separators_text(SEPARATORS)).into();
    FieldValues {
        values: Rc::new(move |_| values.clone()),
        typed: typed.unwrap_or(since_separator),
        kind: ValuesKind::Several { separators: SEPARATORS, tip, keeps_order: false, always_suggested: false },
    }
}

/// `getSelectedValues`: the text split at the separators, each value trimmed, empty ones left out.
pub fn values(text: &str, separators: &[char]) -> Vec<String> {
    text.split(|c| separators.contains(&c)).map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned).collect()
}

/// Gets the values when the popup closes, or none when it was cancelled.
type CloseHandler = Box<dyn FnOnce(Option<Vec<String>>, &mut App)>;

pub struct MultilinePopup {
    editor: Entity<Editor>,
    ad: gpui::SharedString,
    /// How wide the popup was as the ad was put in lines, which stay as they are.
    ad_width: f32,
    separators: &'static [char],
    mouse: Entity<WindowMouse>,
    on_close: Option<CloseHandler>,
}

impl Focusable for MultilinePopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.read(cx).focus_handle(cx)
    }
}

impl MultilinePopup {
    /// The ad (`getAdText`, VcsLogBundle `vcs.log.filter.popup.advertisement.with.key.text`).
    fn ad_text(separators: &[char]) -> String {
        let mac = cfg!(target_os = "macos");
        let shortcut = jolt_ui::keymap_text::shortcut_text(&[(!mac, false, false, mac, "enter")]);
        format!("Select one or more values separated with {}, use {shortcut} to finish", separators_text(separators))
    }

    /// Shows the popup with its top left at `origin` on the screen, holding `initial`, its caret
    /// at the end; `on_close` gets the values, or none when it was cancelled.
    pub fn open(
        initial: String,
        separators: &'static [char],
        completed: Option<FieldValues>,
        origin: Point<Pixels>,
        parent: &Window,
        on_close: impl FnOnce(Option<Vec<String>>, &mut App) + 'static,
        cx: &mut App,
    ) {
        let ad = Self::ad_text(separators);
        // `setAdText`: the text goes into lines before the editor is there, so as wide as it is.
        let ad_width = jolt_ui::list_popup::ad_width(&ad, MIN_WIDTH, parent, cx).ceil();
        let ad_height = jolt_ui::list_popup::ad_height(&ad.clone().into(), ad_width, parent, cx);
        // The content's preferred size, at least `setMinimumSize`'s, and not more than the screen has room for.
        let field = jolt_editor::metrics::field_size(&initial, parent, cx).map(|side| side + 2. * (FIELD_BORDER + EDITOR_BORDER));
        let screen = jolt_ui::popup_window::allowed_bounds(parent, cx).map(|screen| screen.size.map(f32::from));
        let most = screen.unwrap_or(gpui::size(f32::MAX, f32::MAX));
        let width = ad_width.max(MIN_WIDTH).max(field.width).min(most.width);
        let height = MIN_HEIGHT.max(field.height + ad_height).min(most.height);
        let origin = jolt_ui::popup_window::fitted(origin, gpui::size(width, height), parent, cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(gpui::Bounds::new(origin, gpui::size(px(width), px(height))))),
            titlebar: None,
            focus: true,
            kind: jolt_ui::popup_window::kind(parent),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        let owned = jolt_ui::popup_window::Owned::by(parent);
        cx.open_window(options, move |window, cx| {
            let border = jolt_ui::popup_window::default_border(cx);
            jolt_ui::popup_window::configure(window, jolt_ui::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            let popup = cx.new(|cx| {
                let editor = cx.new(|cx| {
                    let mut editor = Editor::new(Arc::new(Document::from_text(&initial)), window, cx);
                    editor.set_embedded("", cx);
                    // `EditorTextField.setupEditorFont`: the component's font (`myInheritSwingFont`),
                    // laid out as editors lay text out, with fractional metrics.
                    let theme = cx.theme();
                    let font = jolt_ui::fonts::fractional_ui_font(&theme.ui_font_family);
                    let size = theme.ui_font_size;
                    editor.set_editor_field_font(font, size, cx);
                    // `SoftWrapsEditorCustomization.ENABLED`.
                    editor.set_soft_wraps(true, cx);
                    editor.set_line_cursor_width(1., cx);
                    let end = initial.len();
                    editor.set_text(&initial, end, cx);
                    editor.scroll_to_caret_once_shown(cx);
                    editor.set_completion_values(completed.map(Rc::new));
                    editor
                });
                cx.observe(&editor, |_, _, cx| cx.notify()).detach();
                cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
                    if let EditorEvent::OpenSettings(page) = event {
                        jolt_settings::open_at(None, page, cx);
                    }
                })
                .detach();
                Self {
                    editor,
                    ad: ad.into(),
                    ad_width,
                    separators,
                    mouse: cx.new(|_| WindowMouse::default()),
                    on_close: Some(Box::new(on_close)),
                }
            });
            // A click outside cancels it (`setCancelOnClickOutside`).
            popup.update(cx, |_, cx| {
                owned.hold_in(window, cx);
                let id = window.window_handle().window_id();
                let has_focus = move |_: &Self, _: &mut App| jolt_ui::popup_window::owns_popup(id);
                let handle = window.window_handle();
                let close = move |_: &mut Self, cx: &mut Context<Self>| {
                    let popup = cx.entity();
                    cx.defer(move |cx| {
                        handle.update(cx, |_, window, cx| popup.update(cx, |popup, cx| popup.close(false, window, cx))).ok();
                    });
                };
                jolt_ui::popup_window::close_unless_focused(window, cx, has_focus, close).detach();
            });
            let focus = popup.read(cx).editor.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            popup
        })
        .detach();
    }

    /// Closes the popup, with the values when `ok` (`closeOk`).
    fn close(&mut self, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on_close) = self.on_close.take() else { return };
        let values = ok.then(|| values(&self.editor.read(cx).text(), self.separators));
        cx.defer(move |cx| on_close(values, cx));
        let handle = window.window_handle();
        cx.defer(move |cx| {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        });
    }
}

impl Render for MultilinePopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.color_or("Panel.background", 0x191A1C);
        // `EditorTextField.getBackground` (`UIUtil.getTextFieldBackground`).
        let field = theme.color_or("TextField.background", 0x191A1C);
        let border = theme.color_or("Borders.color", 0x26282C);
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(background)
            // `CommonShortcuts.getCtrlEnter` (the menu shortcut key with Enter) finishes; Escape
            // cancels (`AbstractPopup`'s cancel key).
            // The shortcut registered on the popup's content runs before the editor's keymap
            // actions on the same keys (`IdeKeyEventDispatcher`).
            .capture_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                let mac = cfg!(target_os = "macos");
                let finish = gpui::Keystroke::parse(if mac { "cmd-enter" } else { "ctrl-enter" }).expect("a keystroke");
                if jolt_ui::popup_menu::ActionKeystrokes::matches(&action.id, &finish, cx) {
                    cx.stop_propagation();
                    this.close(true, window, cx);
                }
            }))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let menu_key = if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control };
                match event.keystroke.key.as_str() {
                    "enter" if menu_key && !modifiers.alt && !modifiers.shift => {
                        cx.stop_propagation();
                        this.close(true, window, cx);
                    }
                    "escape" if !modifiers.modified() => {
                        cx.stop_propagation();
                        this.close(false, window, cx);
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p(px(FIELD_BORDER))
                    .child(div().size_full().bg(field).border(px(EDITOR_BORDER)).border_color(border).child(self.editor.clone())),
            )
            .child(jolt_ui::list_popup::render_ad(self.ad.clone(), self.ad_width, window, cx))
            .child(resize_zones(&self.mouse, gpui::size(MIN_WIDTH, MIN_HEIGHT)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_split_at_the_separators() {
        assert_eq!(values(" main | feature\n\n -x ", SEPARATORS), vec!["main", "feature", "-x"]);
        assert_eq!(separators_text(SEPARATORS), "| or new lines");
        assert_eq!(separators_text(&['\n']), "new lines");
    }
}
