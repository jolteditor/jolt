// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentWithBrowseButton.java
// - platform/platform-api/src/com/intellij/openapi/ui/FixedSizeButton.java
// - platform/platform-api/src/com/intellij/ui/TextFieldWithHistory.java
// - platform/platform-api/src/com/intellij/ui/TextFieldWithHistoryWithBrowseButton.java

//! A folder's path in a field with the ones used lately in its list and a button that opens the system's chooser
//! (`TextFieldWithHistoryWithBrowseButton`), completed as it is typed.

use std::path::Path;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, px,
};

use crate::ActiveTheme;
use crate::button::Button;
use crate::combo_box::ComboBox;
use crate::help_tooltip::HelpTooltip;
use crate::path_completion::PathCompletion;
use crate::text_field::{TextField, TextFieldEvent};
use crate::text_metrics::java_string_width;

/// `TextComponentAccessor`'s field width in characters (`setTextFieldPreferredWidth`), and what that adds to the size.
pub const EXTRA: f32 = 2.;

/// The path was changed.
pub struct PathChanged;

type Accepts = dyn Fn(&Path) -> bool + Send + Sync;

pub struct PathField {
    combo: Entity<ComboBox>,
    field: Entity<TextField>,
    /// Which folders to suggest, until the field shows in the window whose keys complete it.
    accepts: Option<Box<Accepts>>,
    completion: Option<Entity<PathCompletion>>,
    /// `setTextFieldPreferredWidth`: how many characters it has room for.
    characters: usize,
    /// The width its layout gives it.
    width: Option<f32>,
    /// The text of the system chooser's button.
    prompt: SharedString,
    _changes: Subscription,
}

impl EventEmitter<PathChanged> for PathField {}

impl Focusable for PathField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl PathField {
    /// A field for `path`, with `history` to choose from, that suggests the folders that `accepts` takes.
    pub fn new(
        history: Vec<SharedString>,
        path: &str,
        characters: usize,
        prompt: impl Into<SharedString>,
        accepts: impl Fn(&Path) -> bool + Send + Sync + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let combo = cx.new(|cx| {
            let mut combo = ComboBox::editable(history, path, cx);
            combo.set_swing_popup();
            combo
        });
        let field = combo.read(cx).editor().cloned().expect("an editable combo box has an editor");
        field.update(cx, |field, cx| field.move_to_end(cx));
        let changes = cx.subscribe(&field, |_, _, _: &TextFieldEvent, cx| cx.emit(PathChanged));
        Self {
            combo,
            field,
            accepts: Some(Box::new(accepts)),
            completion: None,
            characters,
            width: None,
            prompt: prompt.into(),
            _changes: changes,
        }
    }

    /// The path typed.
    pub fn text(&self, cx: &App) -> String {
        self.field.read(cx).text().to_owned()
    }

    /// The text's field.
    pub fn field(&self) -> &Entity<TextField> {
        &self.field
    }

    /// `setTextFieldPreferredWidth`: the characters' width, the button's and [`EXTRA`].
    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        // `GuiUtils.getSizeByChars`.
        let character = f32::from(java_string_width("a", &font, theme.ui_font_size, window));
        character * self.characters as f32 + crate::button::height(cx) + EXTRA
    }

    /// The field's height, the same way.
    pub fn height(cx: &App) -> f32 {
        crate::combo_box::height(cx) + EXTRA
    }

    /// The least width of the field and its button.
    pub fn minimum_width(cx: &App) -> f32 {
        crate::combo_box::minimum_width(cx) + crate::button::height(cx)
    }

    /// Its text's baseline, that of the combo box's editor.
    pub fn baseline(cx: &App) -> i32 {
        let theme = cx.theme();
        let metrics = crate::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        // `BasicComboBoxUI`'s editor, which the look and feel centers.
        (Self::height(cx) as i32 - metrics.height) / 2 + metrics.ascent
    }

    /// Makes it `width` wide (`setBounds`).
    pub fn lay_out(&mut self, width: f32) {
        self.width = Some(width);
    }

    /// `BrowseFolderRunnable`: the system's chooser of a folder, whose path goes into the field.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(self.prompt.clone()) };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| {
                this.field.update(cx, |field, cx| {
                    field.set_text(&path.display().to_string(), cx);
                    field.move_to_end(cx);
                });
                let focus = this.field.focus_handle(cx);
                window.focus(&focus, cx);
            })
            .ok();
        })
        .detach();
    }
}

impl Render for PathField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(accepts) = self.accepts.take() {
            let completion = cx.new(|cx| PathCompletion::new(self.field.clone(), accepts, window, cx));
            // An open completion leaves the history closed (IDEA-68711).
            let opened = completion.downgrade();
            self.combo.update(cx, |combo, _| {
                combo.set_may_open(move |cx| opened.upgrade().is_none_or(|completion| !completion.read(cx).is_open()));
            });
            self.completion = Some(completion);
        }
        let (width, height) = (self.width.unwrap_or_else(|| self.preferred_width(window, cx)), Self::height(cx));
        let button = crate::button::height(cx);
        self.combo.update(cx, |combo, _| {
            combo.set_height(height);
            combo.lay_out(width - button);
        });
        // `MyDoClickAction`: the button's shortcut, which its tooltip shows.
        let shortcut = if cfg!(target_os = "macos") {
            crate::popup_menu::mac_shortcut_text(&[(false, false, true, false, "enter")])
        } else {
            "Shift+Enter".to_owned()
        };
        let tooltip = HelpTooltip::new(shortcut);
        let browse = Button::browse("browse")
            .focusable(false)
            .laid_out_height(height)
            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx)));
        div()
            .w(px(width))
            .h(px(height))
            .flex()
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "enter" && key.modifiers == gpui::Modifiers::shift() {
                    this.browse(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.combo.clone())
            .child(tooltip.install_on(div().id("browse-tooltip").child(browse), "browse-tooltip", window, cx))
    }
}
