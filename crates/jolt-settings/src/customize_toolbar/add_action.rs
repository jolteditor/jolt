// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/customization/AddActionDialog.kt.

//! The dialog that asks which actions to add to a toolbar, out of all there are.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, Focusable, FontWeight, IntoElement, ParentElement as _, Pixels, Render,
    SharedString, Size, Styled as _, Window, canvas, div, px, size,
};
use jolt_actions::customization::{Component, CustomActionsSchema};
use jolt_actions::{ActionSystem, Group, Node};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::form_layout::{self, Padding, Row, layout_dialog};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::tree::{Tree, TreeEvent, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme as _, FontMetrics};

use super::icons::{IconChooser, IconInfo};
use super::{BORDER, RowLook, SEPARATOR, action_tree, ide_message, plain, scroll_pane, tree_filter};
use crate::filter_field::FilterField;
use crate::text::control_text;
use crate::window_state::app_place;

/// `getDimensionServiceKey`.
const PLACE_KEY: &str = "com.intellij.ide.ui.customization.CustomizableActionsPanel.FindAvailableActionsDialog";
/// Cancel is before it.
const OK: DialogResult = DialogResult::Button(1);

/// `AddActionDialog`'s center panel.
pub struct AddActionPanel {
    /// What the tree's rows are, which it knows by their places here.
    components: Rc<Vec<Component>>,
    schema: CustomActionsSchema,
    filter: Entity<FilterField>,
    tree: Entity<Tree<usize>>,
    chooser: Entity<IconChooser>,
    size: Rc<Cell<Size<Pixels>>>,
    window: Option<gpui::AnyWindowHandle>,
}

/// All actions but those that do nothing (`createMainGroup`'s filter), after a separator.
fn all_actions(system: &ActionSystem) -> (Vec<Component>, Vec<TreeNode<usize>>) {
    fn nodes(group: &Group, components: &mut Vec<Component>) -> Vec<TreeNode<usize>> {
        let mut children = Vec::new();
        for child in &group.children {
            let index = components.len();
            match child {
                Node::Separator => {}
                Node::Action(id) => {
                    components.push(Component::Action(id.clone()));
                    children.push(TreeNode::leaf(index));
                }
                Node::Group(group) => {
                    // An added group opens as a popup (`setForceShowAsPopup`).
                    let id = group.id.clone().unwrap_or_default();
                    components.push(Component::Group { id, name: group.name.clone(), popup: true });
                    let inner = nodes(group, components);
                    children.push(if inner.is_empty() { TreeNode::leaf(index) } else { TreeNode::branch(index, inner) });
                }
            }
        }
        children
    }
    let does_something = |def: &jolt_actions::ActionDef| {
        !def.class.as_deref().is_some_and(|class| class.ends_with(".EmptyAction") || class.ends_with(".EmptyActionGroup"))
    };
    let main = system.filtered_main_group(&does_something, &|_| false);
    let mut components = vec![Component::Separator];
    let mut roots = vec![TreeNode::leaf(0)];
    roots.append(&mut nodes(&main, &mut components));
    (components, roots)
}

impl AddActionPanel {
    /// Asks what to add. `added` gets the actions selected and, for a single one, the icon chosen for it.
    pub fn open(
        schema: CustomActionsSchema,
        system: Rc<ActionSystem>,
        added: impl Fn(Vec<Component>, Option<IconInfo>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let panel = cx.new(|cx| Self::new(schema, system, cx));
        let content_size = panel.update(cx, |panel, cx| {
            let tree = panel.tree.read(cx).pane_height() + 2. * BORDER;
            let (_, width, height) = layout_dialog(panel.rows(0., tree, window, cx), window, cx);
            panel.size.set(size(px(width), px(height)));
            size(width, height)
        });
        let filter = panel.read(cx).filter.focus_handle(cx);
        let (checked, done) = (panel.clone(), panel.clone());
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
            focus: Some(filter),
            place: Some(app_place(PLACE_KEY, window, cx)),
            before_close: Some(Rc::new(move |result, window, cx| {
                result != OK || checked.update(cx, |panel, cx| panel.validate(window, cx))
            })),
            ..DialogOptions::new(ide_message("action.choose.actions.to.add", &[], cx), panel, content_size)
        };
        let closed = move |result: DialogResult, cx: &mut App| {
            if result == OK {
                let (components, icon) = done.read(cx).chosen(cx);
                added(components, icon, cx);
            }
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    pub fn new(schema: CustomActionsSchema, system: Rc<ActionSystem>, cx: &mut Context<Self>) -> Self {
        let (components, roots) = all_actions(&system);
        let components = Rc::new(components);
        let look = {
            let (components, schema, system) = (components.clone(), schema.clone(), system.clone());
            move |row: &TreeRow<usize>, cx: &App| match &components[row.id] {
                Component::Separator => {
                    let text = ActionTexts::message("messages.ActionsBundle", "action.separator", &[], cx).unwrap_or_default();
                    RowLook { icon: Some(SEPARATOR.into()), text, description: None }
                }
                component => RowLook::of_action(component, row.depth, &schema, &system, cx),
            }
        };
        let tree = cx.new(|cx| {
            let mut tree = action_tree(look, cx);
            tree.leave_enter_to_dialog();
            tree.set_double_click_any_row(true);
            tree.set_roots(roots, cx);
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<usize>, cx| match event {
            TreeEvent::SelectionChanged(_) => this.selection_changed(cx),
            // `doubleClickHandler`.
            TreeEvent::Activated(_) => {
                if let Some(window) = this.window {
                    cx.defer(move |cx| _ = window.update(cx, |_, window, cx| DialogWrapper::close_window(OK, window, cx)));
                }
            }
            _ => {}
        })
        .detach();
        let filter = tree_filter(&tree, cx);
        let chooser = cx.new(|cx| IconChooser::new(&schema, system, cx));
        Self { components, schema, filter, tree, chooser, size: Rc::default(), window: None }
    }

    /// The icon follows the selection, and can be chosen for one action only.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let tree = self.tree.read(cx);
        let id = tree.selected().and_then(|&row| self.components[row].action_id().map(str::to_owned));
        let is_enabled = tree.selection().len() < 2;
        self.chooser.update(cx, |chooser, cx| {
            chooser.select_for(id.as_deref(), &self.schema, cx);
            chooser.combo().update(cx, |combo, cx| combo.set_enabled(is_enabled, cx));
        });
        cx.notify();
    }

    /// `doOKAction`: a file without an icon keeps the dialog open.
    fn validate(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_valid = self.chooser.update(cx, |chooser, cx| chooser.validate(cx));
        if !is_valid {
            window.focus(&self.chooser.focus_handle(cx), cx);
        }
        is_valid
    }

    /// `getAddedActions`, and the icon for one.
    fn chosen(&self, cx: &App) -> (Vec<Component>, Option<IconInfo>) {
        let tree = self.tree.read(cx);
        let components: Vec<_> = tree.selection_order().iter().map(|&row| self.components[row].clone()).collect();
        let icon = (components.len() == 1).then(|| self.chooser.read(cx).selected(cx).cloned()).flatten();
        (components, icon)
    }

    /// The panel's rows, filled to `width` without the focus room at the right; the tree is `tree_height` high.
    fn rows(&self, width: f32, tree_height: f32, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        const INSETS: f32 = jolt_ui::combo_box::INSETS;
        let label = plain(&control_text("messages.IdeBundle", "label.icon.path", cx));
        let beside = form_layout::Cell::label(label.clone(), window, cx).visible_width() + form_layout::SMALL_GAP;
        let natural = self.chooser.read(cx).combo().read(cx).natural_width(window, cx);
        let combo_width = natural.max(width - beside + 2. * INSETS);
        let width = beside + combo_width - 2. * INSETS;
        let is_enabled = self.chooser.read(cx).combo().read(cx).is_enabled();
        self.chooser.read(cx).combo().clone().update(cx, |combo, _| combo.set_width(combo_width));
        self.filter.update(cx, |filter, cx| filter.set_width(width, cx));
        let hint = {
            let (text, height) = small_label(ide_message("browse.custom.icon.hint", &[], cx), cx);
            form_layout::Cell::new(text, width - beside, height, Padding::default(), None).without_gaps()
        };
        let filter_height = jolt_ui::form::field_height(cx);
        vec![
            Row::new(vec![form_layout::Cell::new(self.filter.clone(), width, filter_height, Padding::default(), None).without_gaps()]),
            Row::new(vec![form_layout::Cell::new(
                div().size_full().flex().flex_col().child(scroll_pane(self.tree.clone(), cx)),
                width,
                tree_height,
                Padding::default(),
                None,
            )]),
            Row::labeled(label, vec![form_layout::Cell::combo(self.chooser.clone(), combo_width).without_gaps()]).label_enabled(is_enabled),
            Row::headed(form_layout::Cell::new(div(), 0., 0., Padding::default(), None), vec![hint]),
        ]
    }
}

/// A label in the small font and the color of information, and its height.
fn small_label(text: SharedString, cx: &App) -> (Div, f32) {
    let theme = cx.theme();
    let size = jolt_ui::fonts::small_font_size(theme.ui_font_size);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let color = theme.color_or("Label.infoForeground", 0x73767C);
    (jolt_ui::form::text_at(text, 0., metrics.ascent, size, color, cx), metrics.height as f32)
}

impl Render for AddActionPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        // `resizableRow`: the tree takes the height that the other rows leave.
        let (_, _, others) = layout_dialog(self.rows(0., 0., window, cx), window, cx);
        let area = self.size.get();
        let (width, height) = (f32::from(area.width) - jolt_ui::combo_box::INSETS, (f32::from(area.height) - others).max(0.));
        let (form, _, _) = layout_dialog(self.rows(width, height, window, cx), window, cx);
        let (size, this) = (self.size.clone(), cx.weak_entity());
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if size.replace(bounds.size) != bounds.size {
                let this = this.clone();
                window.on_next_frame(move |_, cx| _ = this.update(cx, |_, cx| cx.notify()));
            }
        };
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        div().relative().size_full().text_color(color).child(canvas(measure, |_, _, _, _| ()).absolute().size_full()).child(form)
    }
}
