// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutDialog.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeyboardShortcutDialog.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeyboardShortcutPanel.java

//! The dialog that asks for an action's keyboard shortcut: one stroke or two, and under them the
//! other actions that have it.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px, size,
};
use jolt_actions::{ActionSystem, Shortcut, ShortcutRestrictions};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, Follow};
use jolt_ui::form::field_height;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActiveTheme as _, FontMetrics, icon};

use crate::shortcut_text_field::{ShortcutTextField, StrokeChanged};
use crate::system_shortcuts::SystemShortcuts;

/// `createNorthPanel`: its preferred and least width.
const WIDTH: f32 = 300.;
const MIN_WIDTH: f32 = 200.;
/// The action's ipad: at the top, the sides and the bottom.
const ACTION_TOP: f32 = 10.;
const ACTION_SIDE: f32 = 10.;
const ACTION_BOTTOM: f32 = 5.;
/// `KeyboardShortcutDialog`: the panel's side borders, and the second stroke's top one.
const PANEL_SIDE: f32 = 10.;
const SECOND_TOP: f32 = 5.;
/// The conflicts panel: its height and its border at the top and the sides.
const CONFLICTS_HEIGHT: f32 = 64.;
const CONFLICTS_BORDER: f32 = 10.;
/// `AllIcons.General.BalloonWarning`, and the left border of the text after it.
const WARNING_ICON: f32 = 16.;
const WARNING_GAP: f32 = 2.;
/// The check box's insets at the top and the bottom.
const CHECK_INSET: f32 = 4.;
/// The `GradientViewport`'s insets.
const GRADIENT: f32 = 5.;

/// What the dialog was closed with.
pub(crate) struct Chosen {
    pub shortcut: Shortcut,
    /// `hasConflicts`.
    pub conflicts: bool,
    pub system: Rc<ActionSystem>,
}

pub(crate) fn message(key: &str, cx: &App) -> SharedString {
    ActionTexts::message("messages.KeyMapBundle", key, &[], cx).unwrap_or_default()
}

/// `fill`: an action's name, and the groups it is in grayed; its id in italics without a path.
#[derive(Clone)]
struct ActionLabel {
    name: SharedString,
    groups: Option<SharedString>,
    italic: bool,
}

impl ActionLabel {
    fn new(id: &str, path: Option<&str>, cx: &App) -> Self {
        let Some(path) = path else { return Self { name: id.to_owned().into(), groups: None, italic: true } };
        match path.rsplit_once(" | ") {
            None => Self { name: path.to_owned().into(), groups: None, italic: false },
            Some((groups, name)) => Self {
                name: name.to_owned().into(),
                groups: ActionTexts::message("messages.IdeBundle", "shortcut.in.group.text", &[groups], cx),
                italic: false,
            },
        }
    }

    fn cell(&self, height: f32, cx: &App) -> ColoredCell {
        let theme = cx.theme();
        let name = Fragment::new(self.name.clone(), theme.color_or("Label.foreground", 0xD1D3D9)).italic(self.italic);
        let gray = theme.color_chain(&["Label.infoForeground", "Component.infoForeground"], 0x73767C);
        ColoredCell::new(height).append(name).append_all(self.groups.iter().map(|groups| Fragment::new(format!(" {groups}"), gray)))
    }
}

struct ShortcutContent {
    id: String,
    system: Rc<ActionSystem>,
    /// The shortcuts of the system that count as conflicts too.
    system_shortcuts: Option<Rc<SystemShortcuts>>,
    /// `createMainGroup`.
    tree: jolt_actions::Group,
    action: ActionLabel,
    first: Entity<ShortcutTextField>,
    second: Entity<ShortcutTextField>,
    allow_second: bool,
    second_enabled: bool,
    shortcut: Option<Shortcut>,
    conflicts: Vec<ActionLabel>,
    /// The field to focus once the dialog renders: the second or the first.
    focus_second: Option<bool>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

impl ShortcutContent {
    fn new(
        id: &str,
        shortcut: Option<Shortcut>,
        restrictions: ShortcutRestrictions,
        system: Rc<ActionSystem>,
        system_shortcuts: Option<Rc<SystemShortcuts>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (first, second) = (cx.new(ShortcutTextField::new), cx.new(ShortcutTextField::new));
        for field in [&first, &second] {
            cx.subscribe(field, |this, _, _: &StrokeChanged, cx| this.stroke_changed(cx)).detach();
        }
        let tree = system.main_group();
        let action = ActionLabel::new(id, tree.action_path(id, &system).as_deref(), cx);
        let scroll = ScrollHandle::new();
        let scrollbar = scrollbar::for_handle(&scroll, cx);
        // `showAndGet`: the action's first shortcut to start with.
        let shortcut = shortcut.or_else(|| system.keymap.shortcuts(id).first().cloned());
        let mut content = Self {
            id: id.to_owned(),
            system,
            system_shortcuts,
            tree,
            action,
            first,
            second,
            allow_second: restrictions.allow_keyboard_second_stroke,
            second_enabled: false,
            shortcut: None,
            conflicts: Vec::new(),
            focus_second: None,
            scroll,
            scrollbar,
        };
        content.apply(shortcut, cx);
        content
    }

    /// `applyKeyboardShortcut`: shows a shortcut in the fields.
    fn apply(&mut self, shortcut: Option<Shortcut>, cx: &mut Context<Self>) {
        let (first, second) = shortcut.map_or((None, None), |shortcut| (Some(shortcut.first), shortcut.second));
        self.second_enabled = second.is_some();
        self.first.update(cx, |field, cx| field.show_stroke(first, cx));
        let enabled = self.second_enabled;
        self.second.update(cx, |field, cx| {
            field.show_stroke(second, cx);
            field.set_enabled(enabled, cx);
        });
        self.update_shortcut(cx);
    }

    /// `newShortcut` from the fields, then `setShortcut`: the actions that have it too, those that
    /// the settings list.
    fn update_shortcut(&mut self, cx: &mut Context<Self>) {
        let second = self.second.read(cx).stroke().filter(|_| self.second_enabled).cloned();
        self.shortcut = self.first.read(cx).stroke().cloned().map(|first| Shortcut { first, second });
        let conflicts = self.shortcut.as_ref().map(|shortcut| self.system.conflicts(&self.id, shortcut)).unwrap_or_default();
        self.conflicts = conflicts
            .iter()
            .filter_map(|(id, _)| Some(ActionLabel::new(id, Some(&self.tree.action_path(id, &self.system)?), cx)))
            .collect();
        // `getSystemShortcutAction`: last, in the group `addSystemActionsIfPresented` adds.
        let first = self.shortcut.as_ref().map(|shortcut| &shortcut.first);
        let system_action = self.system_shortcuts.as_ref().zip(first).and_then(|(shortcuts, first)| shortcuts.description(first));
        if let Some(action) = system_action {
            let group = ActionTexts::message("messages.IdeBundle", "action.group.macos.shortcuts.text", &[], cx).unwrap_or_default();
            self.conflicts.push(ActionLabel::new(action, Some(&format!("{group} | {action}")), cx));
        }
        cx.notify();
    }

    /// `myPropertyListener`: on to the field still without a stroke.
    fn stroke_changed(&mut self, cx: &mut Context<Self>) {
        self.update_shortcut(cx);
        if self.first.read(cx).stroke().is_none() {
            self.focus_second = Some(false);
        } else if self.second_enabled && self.second.read(cx).stroke().is_none() {
            self.focus_second = Some(true);
        }
    }

    /// `myItemListener`.
    fn toggle_second(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.second_enabled = enabled;
        self.second.update(cx, |field, cx| field.set_enabled(enabled, cx));
        self.update_shortcut(cx);
        self.focus_second = Some(enabled && self.first.read(cx).stroke().is_some());
    }

    /// The north panel's height: the action, the first stroke and the second one.
    fn north_height(&self, cx: &App) -> f32 {
        let second = if self.allow_second { SECOND_TOP + field_height(cx) } else { 0. };
        ACTION_TOP + action_height(cx) + ACTION_BOTTOM + field_height(cx) + second
    }

    /// The height with the conflicts panel while it shows, the preferred and the least one.
    fn height(&self, cx: &App) -> f32 {
        self.north_height(cx) + if self.conflicts.is_empty() { 0. } else { CONFLICTS_HEIGHT }
    }

    /// The preferred width: the north panel's, or the longest conflict's in its panel.
    fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        let row = ColoredCell::preferred_height(cx);
        let rows = self.conflicts.iter().map(|action| action.cell(row, cx).preferred_width(window, cx));
        rows.map(|width| width + WARNING_ICON + 2. * CONFLICTS_BORDER).fold(WIDTH, f32::max)
    }

    /// `createCenterPanel`: the icon, the text and the actions scrolled under it, in the room left.
    fn render_conflicts(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let label = div().flex_none().h(px(metrics.height as f32)).relative().child(
            div()
                .absolute()
                .left(px(WARNING_GAP))
                .top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                .child(message("dialog.conflicts.text", cx)),
        );
        let row = ColoredCell::preferred_height(cx);
        let rows = div()
            .id("shortcut-conflicts")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(self.conflicts.iter().map(|action| div().flex_none().h(px(row)).overflow_hidden().child(action.cell(row, cx))));
        let content = div().relative().size_full().child(rows).child(scrollbar::gradient_edges(
            &self.scroll,
            GRADIENT,
            theme.color_or("Panel.background", 0x191A1C),
        ));
        let pane = scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .pt(px(CONFLICTS_BORDER))
            .px(px(CONFLICTS_BORDER))
            .child(div().flex_none().size(px(WARNING_ICON)).child(icon("expui/status/warning.svg")))
            .child(div().flex_1().min_w_0().flex().flex_col().child(label).child(pane.flex_1().min_h_0()))
    }
}

/// How far down a check box stretched to a field's height draws (`SwingUtilities.layoutCompoundLabel`):
/// the middle of the height inside its insets, rounded down, less the same of its own height.
fn check_top(cx: &App) -> f32 {
    let middle = |height: f32| ((height - 2. * CHECK_INSET) / 2.).floor();
    middle(field_height(cx)) - middle(checkbox::HEIGHT)
}

/// The action's height inside its ipad.
fn action_height(cx: &App) -> f32 {
    ColoredCell::preferred_height(cx) - 2. * jolt_ui::colored_text::IPAD_TOP
}

impl Render for ShortcutContent {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `doWhenFocusSettlesDown`.
        if let Some(second) = self.focus_second.take() {
            let focus = if second { &self.second } else { &self.first }.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&focus, cx));
        }
        // `BorderLayout`: the first field across the panel, the second in the room after its box.
        let width = f32::from(window.viewport_size().width);
        let panel = width - 2. * PANEL_SIDE;
        let label = message("dialog.enable.second.stroke.checkbox", cx);
        let check = CheckBox::width(&label, window, cx);
        self.first.update(cx, |field, cx| field.set_width(panel, cx));
        self.second.update(cx, |field, cx| field.set_width(panel - check, cx));
        let this = cx.weak_entity();
        let second = self.allow_second.then(|| {
            div()
                .flex()
                .pt(px(SECOND_TOP))
                .child(div().pt(px(check_top(cx))).child(CheckBox::new("shortcut-second-stroke", label, self.second_enabled).on_toggle(
                    move |enabled, _, cx| {
                        this.update(cx, |this, cx| this.toggle_second(enabled, cx)).ok();
                    },
                )))
                .child(self.second.clone())
        });
        let height = action_height(cx);
        let conflicts = (!self.conflicts.is_empty()).then(|| self.render_conflicts(cx).into_any_element());
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_none()
                    .h(px(ACTION_TOP + height + ACTION_BOTTOM))
                    .pt(px(ACTION_TOP))
                    .overflow_hidden()
                    .child(div().h(px(height)).child(self.action.cell(height, cx).ipad(ACTION_SIDE, ACTION_SIDE))),
            )
            .child(div().flex_none().px(px(PANEL_SIDE)).child(self.first.clone()).children(second))
            .children(conflicts)
    }
}

/// `showAndGet`: asks for the shortcut of the action `id`, starting with `selected` or the first it
/// has in `system`, with `system_shortcuts` as conflicts too; `on_ok` gets the one chosen.
pub(crate) fn show(
    id: &str,
    selected: Option<Shortcut>,
    restrictions: ShortcutRestrictions,
    system: Rc<ActionSystem>,
    system_shortcuts: Option<Rc<SystemShortcuts>>,
    parent: &Window,
    on_ok: impl FnOnce(Chosen, &mut App) + 'static,
    cx: &mut App,
) {
    let content = cx.new(|cx| ShortcutContent::new(id, selected, restrictions, system, system_shortcuts, cx));
    let (ok, pack, read) = (content.clone(), content.clone(), content.clone());
    let content_size = size(content.read(cx).preferred_width(parent, cx), content.read(cx).height(cx));
    let options = DialogOptions {
        title: message("keyboard.shortcut.dialog.title", cx),
        content_size,
        content_min_size: Some(size(MIN_WIDTH, content_size.height)),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK").enabled_when(move |cx| ok.read(cx).shortcut.is_some())],
        help: true,
        content_border: false,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: Some(Follow::Minimum(Rc::new(move |cx| size(MIN_WIDTH, pack.read(cx).height(cx))))),
        focus: Some(content.read(cx).first.focus_handle(cx)),
        error: None,
        before_close: None,
        content: content.into(),
    };
    let closed = move |result: DialogResult, cx: &mut App| {
        let content = read.read(cx);
        if let (DialogResult::Button(1), Some(shortcut)) = (result, content.shortcut.clone()) {
            let chosen = Chosen { shortcut, conflicts: !content.conflicts.is_empty(), system: content.system.clone() };
            on_ok(chosen, cx);
        }
    };
    DialogWrapper::open(options, parent, closed, cx);
}
