// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/tree/StartEditingAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/shelf/ShelvedChangesViewManager.java (ShelveRenameTreeCellEditor)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java (margins)

//! A node's text edited in its row (`JTree.setEditable` with a `DefaultTreeCellEditor`), in place of the row's icon and text; or any
//! other component to edit a node with there (`TreeCellEditor`).

use std::rc::Rc;

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement as _, KeystrokeEvent, MouseButton, ParentElement as _, Styled as _, Subscription, Window, div, px,
};

use super::{Tree, TreeEvent, TreeId};
use crate::ActiveTheme as _;
use crate::form::field_style;
use crate::text_field::TextField;
use crate::text_metrics::{FontMetrics, java_string_width};

/// `Tree.editorBorder`: a black line, in every theme.
const BORDER: f32 = 1.;
/// `TextField.margin`, inside the border.
const MARGIN: (f32, f32) = (2., 6.);
/// The room a text field has for its caret after the text.
const CARET: f32 = 1.;
/// How much wider the editor is than its field asks for, and how wide it is at least (`DefaultTreeCellEditor`).
const ROOM: f32 = 5.;
const LEAST_WIDTH: f32 = 100.;

/// The text a node's editor starts with, none for one that can't be edited.
pub(super) type EditedText<T> = Rc<dyn Fn(&T, &App) -> Option<String>>;

/// Makes what a node is edited with, none for one that can't be edited.
pub(super) type MakeEditor<T> = Rc<dyn Fn(&T, &mut Window, &mut App) -> Option<NodeEditor>>;

/// Draws the icon of a node that is being edited, in so much room before the field.
pub(super) type EditingIcon<T> = (f32, Rc<dyn Fn(&T, &App) -> AnyElement>);

/// A component to edit a node with, over its icon and text (`getTreeCellEditorComponent`).
pub struct NodeEditor {
    /// It in the size that it gets.
    pub draw: Rc<dyn Fn(gpui::Size<f32>, &mut Window, &mut App) -> AnyElement>,
    /// Takes the focus as the editing starts. The keys go to it, but for Escape, which cancels the editing.
    pub focus: FocusHandle,
    /// Whether it has something of its own for Escape to close now.
    pub wants_escape: Option<Rc<dyn Fn(&App) -> bool>>,
    /// As large as it wants to be. It gets the row's height, unless the rows have heights of their own: then the row gets its.
    pub size: gpui::Size<f32>,
    /// It reaches from where the row starts to the right edge of what shows of the tree, however wide it wants to be.
    pub fills_view: bool,
    /// Keeps what was edited, as [`Tree::stop_editing`] ends the editing (`editingStopped`), or something else does and
    /// [`Tree::set_keeps_interrupted`] says so.
    pub on_stop: Box<dyn FnOnce(&mut App)>,
}

enum Editor {
    Field(Entity<TextField>),
    Component(NodeEditor),
}

pub(super) struct Editing<T> {
    pub id: T,
    /// It stays as large as it starts.
    pub size: gpui::Size<f32>,
    editor: Editor,
    window: AnyWindowHandle,
    _keys: Subscription,
}

impl<T: TreeId> Tree<T> {
    /// Lets F2 edit nodes in place. `text` is what a node's field starts with, none for one that can't be edited (`isPathEditable`).
    /// Enter ends the editing with [`TreeEvent::Edited`]; Escape, a press elsewhere in the tree and another selection cancel it.
    pub fn set_editable(&mut self, text: impl Fn(&T, &App) -> Option<String> + 'static) {
        self.edited_text = Some(Rc::new(text));
    }

    /// The same with a component of the owner's in place of a field (`setCellEditor`).
    pub fn set_editor(&mut self, editor: impl Fn(&T, &mut Window, &mut App) -> Option<NodeEditor> + 'static) {
        self.make_editor = Some(Rc::new(editor));
    }

    /// Keeps the node's icon before the field, `width` wide with the gap after it, as `DefaultTreeCellEditor` does.
    pub fn set_editing_icon(&mut self, width: f32, draw: impl Fn(&T, &App) -> AnyElement + 'static) {
        self.editing_icon = Some((width, Rc::new(draw)));
    }

    /// Whether editing that something else ends keeps what was edited (`JTree.setInvokesStopCellEditing`): a press elsewhere in
    /// the tree, another selection, a node that expands or collapses.
    pub fn set_keeps_interrupted(&mut self, keeps: bool) {
        self.keeps_interrupted = keeps;
    }

    /// The node being edited (`getEditingPath`).
    pub fn editing(&self) -> Option<&T> {
        self.editing.as_ref().map(|editing| &editing.id)
    }

    /// The field it is edited in, if it isn't a component of the owner's.
    pub fn editing_field(&self) -> Option<&Entity<TextField>> {
        match &self.editing.as_ref()?.editor {
            Editor::Field(field) => Some(field),
            Editor::Component(_) => None,
        }
    }

    /// `startEditingAtPath`: selects the node and shows its text in a field that takes the focus. Whether the node can be edited.
    pub fn start_editing(&mut self, id: &T, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.interrupt_editing(cx);
        if !self.enabled || !self.contains(id) {
            return false;
        }
        let Some((editor, size)) = self.new_editor(id, window, cx) else { return false };
        self.select_visible_path(id.clone(), cx);
        match &editor {
            Editor::Field(field) => TextField::focus(field, window, cx),
            Editor::Component(editor) => window.focus(&editor.focus, cx),
        }
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if this.update(cx, |this, cx| this.editor_key(event, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        self.editing = Some(Editing { id: id.clone(), size, editor, window: window.window_handle(), _keys: keys });
        cx.notify();
        true
    }

    /// What to edit a node with, and its size.
    fn new_editor(&self, id: &T, window: &mut Window, cx: &mut Context<Self>) -> Option<(Editor, gpui::Size<f32>)> {
        if let Some(make) = self.make_editor.clone() {
            let editor = make(id, window, cx)?;
            let mut size = editor.size;
            let view_width = self.scroll_handle.0.borrow().last_item_size.map(|size| f32::from(size.item.width));
            if let Some(view_width) = view_width.filter(|_| editor.fills_view) {
                let depth = self.rows.iter().find(|row| row.id == *id).map_or(1, |row| row.depth);
                size.width = view_width - self.renderer_x(depth);
            }
            return Some((Editor::Component(editor), size));
        }
        let text = self.edited_text.clone()?(id, cx)?;
        let theme = cx.theme();
        let text_width = java_string_width(&text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&text, cx);
            field
        });
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let width = (f32::from(text_width) + 2. * (BORDER + MARGIN.1) + CARET + ROOM).max(LEAST_WIDTH);
        let height = metrics.height as f32 + 2. * (BORDER + MARGIN.0);
        Some((Editor::Field(field), gpui::size(width + self.editing_icon_width(), height)))
    }

    /// F2 (`StartEditingAction`): the lead, if it can be edited.
    pub(super) fn edit_lead(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected.clone().is_some_and(|lead| self.start_editing(&lead, window, cx)) {
            cx.propagate();
        }
    }

    /// Ends the editing with what was typed (`stopEditing`).
    pub fn stop_editing(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.end_editing(cx) else { return };
        match editing.editor {
            Editor::Field(field) => {
                let text = field.read(cx).text().to_owned();
                cx.emit(TreeEvent::Edited { id: editing.id, text });
            }
            // It may ask the tree something.
            Editor::Component(editor) => cx.defer(move |cx| (editor.on_stop)(cx)),
        }
    }

    /// Ends the editing because of something else (`BasicTreeUI.completeEditing`).
    pub(super) fn interrupt_editing(&mut self, cx: &mut Context<Self>) {
        match self.keeps_interrupted {
            true => self.stop_editing(cx),
            false => self.cancel_editing(cx),
        }
    }

    /// Ends the editing without a change (`cancelEditing`).
    pub fn cancel_editing(&mut self, cx: &mut Context<Self>) {
        self.end_editing(cx);
    }

    /// `completeEditing`: the tree takes the focus from the editor.
    fn end_editing(&mut self, cx: &mut Context<Self>) -> Option<Editing<T>> {
        let editing = self.editing.take()?;
        let editor = match &editing.editor {
            Editor::Field(field) => field.focus_handle(cx),
            Editor::Component(editor) => editor.focus.clone(),
        };
        let (window, tree) = (editing.window, self.focus_handle.clone());
        cx.defer(move |cx| {
            let hand_on = |_, window: &mut Window, cx: &mut App| {
                if editor.contains_focused(window, cx) {
                    window.focus(&tree, cx);
                }
            };
            window.update(cx, hand_on).ok();
        });
        cx.notify();
        Some(editing)
    }

    /// Whether the editor has the focus: the tree doesn't then, and its keys are the editor's.
    pub(super) fn is_editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.editing.as_ref().is_some_and(|editing| match &editing.editor {
            Editor::Field(field) => field.read(cx).is_focused(window),
            Editor::Component(editor) => editor.focus.contains_focused(window, cx),
        })
    }

    fn wants_escape(&self, cx: &App) -> bool {
        let Some(Editing { editor: Editor::Component(editor), .. }) = &self.editing else { return false };
        editor.wants_escape.as_ref().is_some_and(|wants| wants(cx))
    }

    fn editor_key(&mut self, event: &KeystrokeEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        if !self.is_editor_focused(window, cx) || event.keystroke.modifiers.modified() {
            return false;
        }
        match event.keystroke.key.as_str() {
            "enter" if self.editing_field().is_some() => self.stop_editing(cx),
            "escape" if self.wants_escape(cx) => return false,
            "escape" => self.cancel_editing(cx),
            _ => return false,
        }
        true
    }

    fn editing_icon_width(&self) -> f32 {
        self.editing_icon.as_ref().map_or(0., |(width, _)| *width)
    }

    /// What the node is being edited with, `height` high.
    pub(super) fn render_editor(&self, editing: &Editing<T>, height: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let buttons = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
        let field = match &editing.editor {
            Editor::Field(field) => field,
            Editor::Component(editor) => {
                let width = editing.size.width;
                let editor = div().relative().w(px(width)).h(px(height)).child((editor.draw)(gpui::size(width, height), window, cx));
                let editor =
                    buttons.into_iter().fold(editor, |editor, button| editor.on_mouse_down(button, |_, _, cx| cx.stop_propagation()));
                return editor.block_mouse_except_scroll().into_any_element();
            }
        };
        let style = field_style(cx);
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let background = theme.color_or("TextField.background", 0x191A1C);
        // `FieldView.adjustAllocation`: the line in the middle of what the border and the margin leave.
        let top = (BORDER + MARGIN.0) as i32;
        let line = top + (height as i32 - 2 * top - metrics.height) / 2;
        field.update(cx, |field, _| {
            field.set_style(style);
            field.set_baseline(Some(line + metrics.ascent));
        });
        let side = BORDER + MARGIN.1;
        let text = div().absolute().left(px(side)).right(px(side)).top_0().h(px(height)).child(field.clone());
        let editor = div().relative().w(px(editing.size.width - self.editing_icon_width())).h(px(height)).bg(background).child(text);
        let editor = buttons
            .into_iter()
            .fold(editor, |editor, button| editor.on_mouse_down(button, |_, _, cx| cx.stop_propagation()))
            .child(div().absolute().inset_0().border(px(BORDER)).border_color(gpui::black()))
            .block_mouse_except_scroll();
        let Some((width, draw)) = &self.editing_icon else { return editor.into_any_element() };
        let icon = div().flex_none().w(px(*width)).child(draw(&editing.id, cx));
        div().flex().items_center().h(px(height)).child(icon).child(editor.flex_none()).into_any_element()
    }
}
