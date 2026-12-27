// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/openapi/fileTypes/impl/IgnoredFilesAndFoldersPanel.java.

//! A sorted list of patterns to add to, edit and remove from: a toolbar, a field over the list
//! while a pattern is edited, and a hint under it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, actions, canvas, div, point, prelude::FluentBuilder as _, px,
};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::jb_list::{JbList, ListSelectionChanged, list_selection_foreground};
use jolt_ui::label_balloon::LabelBalloons;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::toolbar_decorator::{BORDER, DecoratorButton, TOOLBAR_LINE, ToolbarDecorator};
use jolt_ui::{ActiveTheme as _, FontMetrics, PerformAction};

use crate::text::message;

actions!(patterns_panel, [EditPattern, RemovePattern]);

/// The list's context, in which `CommonActionsPanel` registers its buttons' shortcuts.
pub const LIST_CONTEXT: &str = "PatternsList";
/// The keymap's actions the list takes: Add's (`CommonShortcuts.getNewForDialogs`).
pub const LIST_ACTIONS: [&str; 1] = ["NewElement"];
/// `UIUtil.getListCellHPadding`: a `ColoredListCellRenderer`'s ipad at the sides.
const CELL_PADDING: f32 = 7.;
/// The edit field's border's sides.
const FIELD_BORDER: f32 = 1.;
/// `DarculaTextFieldUI.getDefaultMargins` for a field with a border of its own: at the sides.
const FIELD_MARGIN: f32 = 6.;
/// `TitledSeparator.createEmptyBorder`: `TOP_INSET` and `BOTTOM_INSET`.
const HINT_INSETS: (f32, f32) = (7., 5.);
/// `setFadeoutTime`.
const ERROR_TIME: Duration = Duration::from_millis(1000);

/// The list's keys: Edit's Enter, Remove's shortcut (`getCommonShortcut`) and its other keys
/// (`registerDeleteHook`).
pub fn bind_keys(cx: &mut App) {
    let remove = if cfg!(target_os = "macos") { "cmd-backspace" } else { "alt-delete" };
    cx.bind_keys([
        KeyBinding::new("enter", EditPattern, Some(LIST_CONTEXT)),
        KeyBinding::new(remove, RemovePattern, Some(LIST_CONTEXT)),
        KeyBinding::new("delete", RemovePattern, Some(LIST_CONTEXT)),
        KeyBinding::new("backspace", RemovePattern, Some(LIST_CONTEXT)),
    ]);
}

/// What the list's renderer reads.
#[derive(Default)]
struct Model {
    patterns: Vec<String>,
    /// `myHighlightedPattern`: drawn as a match of the Settings search.
    highlighted: Option<String>,
}

/// `PatternEditField`'s state while it shows.
struct Editing {
    /// `myOldValue`: none for a new pattern.
    old: Option<String>,
    valid: bool,
    /// Whether the field is still as tall as the invalid border makes it. A text field is its own
    /// validate root, so a new border changes its height only when something else lays the window
    /// out: a balloon coming or going.
    tall: bool,
}

pub struct PatternsPanel {
    hint: SharedString,
    validator: fn(&str) -> bool,
    invalid_message: SharedString,
    model: Rc<RefCell<Model>>,
    list: Entity<JbList>,
    field: Entity<TextField>,
    editing: Option<Editing>,
    field_bounds: Rc<Cell<Bounds<Pixels>>>,
    errors: LabelBalloons<Self>,
    error_showing: bool,
}

/// `String.compareTo`, by which `Stream.sorted` orders: UTF-16 units.
fn sort(patterns: &mut [String]) {
    patterns.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

impl PatternsPanel {
    /// `hint` is the grey text below the list, `validator` accepts what the list can hold, and
    /// `invalid_message` is the error for what it rejects.
    pub fn new(hint: SharedString, validator: fn(&str) -> bool, invalid_message: SharedString, cx: &mut Context<Self>) -> Self {
        let model = Rc::new(RefCell::new(Model::default()));
        let cell = |model: &Model, row: usize, selected: bool, height: f32, cx: &App| {
            let pattern = model.patterns.get(row)?;
            let theme = cx.theme();
            let color = if selected { list_selection_foreground(theme) } else { theme.color_or("List.foreground", 0xDFE1E5) };
            let highlighted = model.highlighted.as_ref() == Some(pattern);
            let text = Fragment::new(pattern.clone(), color).search_match(highlighted);
            Some(ColoredCell::new(height).ipad(CELL_PADDING, CELL_PADDING).append(text))
        };
        let row_height = ColoredCell::preferred_height(cx);
        let list = cx.new(|cx| {
            let (rows, widths, copied) = (model.clone(), model.clone(), model.clone());
            let mut list = JbList::new(
                0,
                row_height,
                move |row, _, cx| {
                    let height = row_height.max(f32::from(jolt_ui::current_theme::list::row_height(cx.theme())));
                    let Some(cell) = cell(&rows.borrow(), row.row, row.is_selected, height, cx) else {
                        return jolt_ui::tree::paint_nothing();
                    };
                    jolt_ui::tree::paint_once(cell.into_any_element())
                },
                cx,
            )
            .without_top_border()
            .with_text(move |item| copied.borrow().patterns.get(item).map(ToString::to_string).unwrap_or_default());
            list.set_cell_width(move |row, window, cx| {
                let row = row.row;
                cell(&widths.borrow(), row, false, row_height, cx).map_or(0., |cell| cell.preferred_width(window, cx))
            });
            list
        });
        cx.subscribe(&list, |_, _, _: &ListSelectionChanged, cx| cx.notify()).detach();
        let field = cx.new(TextField::new);
        // `ValueEditor.Listener.valueChanged`.
        cx.subscribe(&field, |this, field, _: &TextFieldEvent, cx| {
            // Only a valid text gets here in IntelliJ (`parseValue` throws for others before
            // `fireValueChanged`): an invalid one turns the border red at Enter.
            if (this.validator)(field.read(cx).text())
                && let Some(editing) = &mut this.editing
            {
                editing.valid = true;
            }
            cx.notify();
        })
        .detach();
        let errors = LabelBalloons::new(|this: &mut Self| &mut this.errors);
        Self {
            hint,
            validator,
            invalid_message,
            model,
            list,
            field,
            editing: None,
            field_bounds: Default::default(),
            errors,
            error_showing: false,
        }
    }

    pub fn patterns(&self) -> Vec<String> {
        self.model.borrow().patterns.clone()
    }

    pub fn set_patterns(&mut self, patterns: Vec<String>, cx: &mut Context<Self>) {
        self.fill(patterns, None, cx);
    }

    /// `highlightPattern`: selects the pattern and paints it with the highlight of the Settings
    /// search, until the user edits or removes it.
    pub fn highlight(&mut self, pattern: &str, cx: &mut Context<Self>) {
        self.model.borrow_mut().highlighted = Some(pattern.to_owned());
        if let Some(row) = self.row_of(pattern) {
            self.show_row(row, cx);
        }
        cx.notify();
    }

    fn row_of(&self, pattern: &str) -> Option<usize> {
        self.model.borrow().patterns.iter().position(|other| other == pattern)
    }

    fn show_row(&self, row: usize, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| {
            list.select(Some(row), cx);
            list.ensure_visible(row, cx);
        });
    }

    /// `fillList`, with a row selected after it.
    fn fill(&mut self, mut patterns: Vec<String>, selected: Option<usize>, cx: &mut Context<Self>) {
        sort(&mut patterns);
        let count = patterns.len();
        self.model.borrow_mut().patterns = patterns;
        self.list.update(cx, |list, cx| {
            list.set_rows(count, cx);
            list.select(selected, cx);
        });
        cx.notify();
    }

    fn selected(&self, cx: &App) -> Option<(usize, String)> {
        let row = self.list.read(cx).selected()?;
        Some((row, self.model.borrow().patterns.get(row)?.clone()))
    }

    fn forget_highlight(&mut self, pattern: &str) {
        self.model.borrow_mut().highlighted.take_if(|highlighted| highlighted == pattern);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some((row, pattern)) = self.selected(cx) else { return };
        self.forget_highlight(&pattern);
        let mut patterns = self.patterns();
        patterns.remove(row);
        let next = (!patterns.is_empty()).then(|| row.min(patterns.len() - 1));
        self.fill(patterns, next, cx);
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, pattern)) = self.selected(cx) else { return };
        self.forget_highlight(&pattern);
        self.start_edit(Some(pattern), window, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_edit(None, window, cx);
    }

    fn start_edit(&mut self, old: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = old.clone().unwrap_or_default();
        self.field.update(cx, |field, cx| {
            field.set_text(&text, cx);
            field.move_to_end(cx);
        });
        self.editing = Some(Editing { old, valid: true, tall: false });
        self.list.update(cx, |list, cx| list.set_enabled(false, cx));
        TextField::focus(&self.field, window, cx);
        cx.notify();
    }

    fn stop_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        let focus = self.list.update(cx, |list, cx| {
            list.set_enabled(true, cx);
            list.focus_handle(cx)
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// `trySave`.
    fn try_save(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.field.read(cx).text().to_owned();
        let Some(editing) = &mut self.editing else { return true };
        if editing.old.as_ref() == Some(&text) {
            return true;
        }
        let error = if !(self.validator)(&text) {
            Some(self.invalid_message.clone())
        } else if self.model.borrow().patterns.contains(&text) {
            Some(message("messages.FileTypesBundle", "filetype.ignore.error.already.exists", cx))
        } else {
            None
        };
        if let Some(error) = error {
            editing.valid = false;
            editing.tall = true;
            self.show_error(error, window, cx);
            return false;
        }
        let old = editing.old.clone();
        let mut patterns = self.patterns();
        patterns.retain(|pattern| Some(pattern) != old.as_ref());
        patterns.push(text.clone());
        self.fill(patterns, None, cx);
        if let Some(row) = self.row_of(&text) {
            self.show_row(row, cx);
        }
        true
    }

    /// `showError`: a balloon under the field, where its text ends.
    fn show_error(&mut self, error: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = jolt_ui::text_metrics::java_string_width(self.field.read(cx).text(), &font, theme.ui_font_size, window);
        let bounds = self.field_bounds.get();
        let style = LabelBalloons::<Self>::error_style(theme);
        self.errors.show(error, point(bounds.left() + width, bounds.bottom()), style, ERROR_TIME, window, cx);
        cx.notify();
    }

    /// The field's keys. Escape goes on to the dialog, which closes: the dialog's own action takes
    /// it before the field's listener would (see `docs/fork-candidates.md`).
    fn field_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if action.id.as_ref() != "EditorEnter" {
            cx.propagate();
        } else if self.try_save(window, cx) {
            self.stop_edit(window, cx);
        }
    }

    fn list_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // `CommonShortcuts.getNewForDialogs`.
        if action.id.as_ref() == "NewElement" && self.editing.is_none() {
            self.add(window, cx);
        } else {
            cx.propagate();
        }
    }

    fn render_field(&self, editing: &Editing, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let dark = theme.is_dark();
        // `JBColor.LIGHT_GRAY`, `JBColor.RED`: the invalid border has a line on top too.
        let color = if editing.valid {
            gpui::rgb(if dark { 0x404040 } else { 0xC0C0C0 })
        } else {
            gpui::rgb(if dark { 0xFF6464 } else { 0xFF0000 })
        };
        let top = if editing.tall { FIELD_BORDER } else { 0. };
        let height = f32::from(theme.size("TextField.minimumSize", jolt_ui::Size::new(49, 24)).height);
        let bounds = self.field_bounds.clone();
        let field = self.field.clone();
        div()
            .relative()
            .flex_none()
            .h(px(height + top + FIELD_BORDER))
            .border(px(FIELD_BORDER))
            .when(editing.valid, |field| field.border_t_0().pt(px(top)))
            .border_color(color)
            .bg(theme.color_or("TextField.background", 0x191A1C))
            .px(px(FIELD_MARGIN))
            .on_action(cx.listener(Self::field_action))
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| TextField::focus(&field, window, cx))
            .child(self.field.clone())
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .top(px(if editing.valid { 0. } else { -FIELD_BORDER }))
                    .left(px(-FIELD_BORDER))
                    .right(px(-FIELD_BORDER))
                    .bottom(px(-FIELD_BORDER)),
            )
    }
}

impl Render for PatternsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A disabled list disables the buttons.
        let enabled = self.editing.is_none();
        let selected = enabled && self.list.read(cx).selected().is_some();
        let toolbar = ToolbarDecorator::buttons_only("patterns")
            .open_bottom()
            .button(DecoratorButton::Add, enabled, cx.listener(|this, _, window, cx| this.add(window, cx)))
            .button(DecoratorButton::Remove, selected, cx.listener(|this, _, _, cx| this.remove(cx)))
            .button(DecoratorButton::Edit, selected, cx.listener(|this, _, window, cx| this.edit(window, cx)));
        let owner = cx.entity();
        let errors = self.errors.render(&owner, window, cx);
        let showing = !errors.is_empty();
        if std::mem::replace(&mut self.error_showing, showing)
            && !showing
            && let Some(editing) = &mut self.editing
        {
            editing.tall = !editing.valid;
        }
        let theme = cx.theme();
        // `JBUI.Fonts.smallFont`.
        let size = jolt_ui::fonts::small_font_size(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
        let hint = div()
            .flex_none()
            .h(px(HINT_INSETS.0 + metrics.height as f32 + HINT_INSETS.1))
            .pt(px(HINT_INSETS.0) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
            .text_size(size)
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .text_color(jolt_ui::color_util::gray())
            .child(self.hint.clone());
        let field = self.editing.as_ref().map(|editing| self.render_field(editing, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().h(px(BORDER + jolt_ui::action_toolbar::BUTTON_HEIGHT + TOOLBAR_LINE)).child(toolbar))
            .children(field)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .key_context(LIST_CONTEXT)
                    .on_action(cx.listener(Self::list_action))
                    .on_action(cx.listener(|this, _: &EditPattern, window, cx| {
                        // `updateButton`: with nothing selected Enter is the dialog's.
                        if this.editing.is_none() && this.selected(cx).is_some() { this.edit(window, cx) } else { cx.propagate() }
                    }))
                    .on_action(cx.listener(|this, _: &RemovePattern, _, cx| this.remove(cx)))
                    .child(self.list.clone()),
            )
            .child(hint)
            .children(errors)
    }
}
