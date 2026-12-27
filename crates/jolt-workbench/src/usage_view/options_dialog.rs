// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/actions/UsageOptionsDialog.kt
// - platform/lang-impl/src/com/intellij/ide/util/scopeChooser/ScopeChooserCombo.java

//! The Find Usages dialog (`UsageOptionsDialog`): what the usages are of, whether to look for them, in which scope, and
//! whether the results get a tab of their own.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement, Render, SharedString, Size, Styled,
    Window, div, px, size,
};
use jolt_settings::ProjectProperties;
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, SouthAdditional};
use jolt_ui::form_layout::{Cell, INDENT, Row, layout_dialog};
use jolt_ui::popup_menu::ActionTexts;

use super::popup::SCOPE_KEY;
use crate::find_files::{SCOPE_COMBO_WIDTH, SCOPE_MIN_WIDTH, SearchSource, opens_new_tab, toggle_new_tab};
use crate::main_menu::control_text;

/// The focus room around the scope's combo box, which sticks out of the form at its left.
const FOCUS_ROOM: f32 = 3.;
/// `UIUtil.DEFAULT_HGAP`, the panel's border beside the check box, and `FlowLayout`'s own gaps around it.
const NEW_TAB_BORDER: f32 = 10.;
const FLOW_GAP: f32 = 5.;

struct UsageOptionsDialog {
    /// `SearchTarget.displayString`.
    target: SharedString,
    usages: bool,
    scope: Entity<ComboBox>,
    new_tab: bool,
}

const FIND: &str = "messages.FindBundle";

fn message(key: &str, cx: &App) -> SharedString {
    let text = ActionTexts::message(FIND, key, &[], cx).unwrap_or_default();
    text.replace('&', "").into()
}

impl UsageOptionsDialog {
    /// The form with the scope's chooser `scope_width` wide, and its size.
    fn form(&self, scope_width: f32, window: &Window, cx: &mut Context<Self>) -> (AnyElement, f32, f32) {
        let (this, usages) = (cx.weak_entity(), control_text(FIND, "find.what.usages.checkbox", &[], cx));
        let width = CheckBox::width(&usages, window, cx);
        let usages = CheckBox::new("find-usages-usages", usages, self.usages).on_toggle(move |checked, window, cx| {
            this.update(cx, |this, cx| {
                this.usages = checked;
                cx.notify();
            })
            .ok();
            // The Find button follows it.
            window.refresh();
        });
        let button = jolt_ui::button::height(cx);
        self.scope.update(cx, |combo, _| combo.lay_out(scope_width - button));
        // The browse button edits the scopes (`EditScopesDialog`), which Jolt does not have yet.
        let browse = Button::browse("find-usages-scopes").enabled(false).unported();
        let scope = div().flex().child(div().w(px(scope_width - button)).child(self.scope.clone())).child(browse);
        let rows = vec![
            Row::new(vec![Cell::label(self.target.clone(), window, cx)]),
            Row::group(message("find.what.group", cx)).top_gap(0.),
            Row::new(vec![Cell::checkbox(usages, width)]).indent(1),
            Row::group(message("find.scope.label", cx)),
            Row::new(vec![Cell::combo(scope, scope_width)]).indent(1),
        ];
        layout_dialog(rows, window, cx)
    }

    /// The form's size with the scope's chooser `scope_width` wide.
    fn size(&self, scope_width: f32, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let (_, width, height) = self.form(scope_width, window, cx);
        size(width, height)
    }

    /// `createSouthAdditionalPanel`.
    fn render_new_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let check = CheckBox::new("find-usages-new-tab", control_text(FIND, "find.open.in.new.tab.checkbox", &[], cx), self.new_tab);
        let check = check.on_toggle(move |checked, _, cx| {
            this.update(cx, |this, cx| {
                this.new_tab = checked;
                cx.notify();
            })
            .ok();
        });
        div()
            .flex_none()
            .h_full()
            .pl(px(NEW_TAB_BORDER + FLOW_GAP))
            .pr(px(NEW_TAB_BORDER + FLOW_GAP))
            .pt(px(FLOW_GAP))
            .child(check)
            .into_any_element()
    }
}

impl Render for UsageOptionsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        div().size_full().child(jolt_ui::size_aware::with_allocation(move |bounds, window, cx| {
            let scope_width = f32::from(bounds.size.width) - (INDENT - FOCUS_ROOM);
            this.update(cx, |this, cx| this.form(scope_width, window, cx).0)
        }))
    }
}

/// Asks how to look for the usages of `target`, in `scope` until now; `find` gets the scope chosen. `can_reuse_tab` is
/// whether the results may take an old tab's place, which a check box then asks.
pub(crate) fn show(
    target: impl Into<SharedString>,
    source: SearchSource,
    scope: usize,
    can_reuse_tab: bool,
    window: &mut Window,
    find: impl FnOnce(SearchSource, usize, &mut Window, &mut App) + 'static,
    cx: &mut App,
) {
    let combo = source.scope_chooser_on(scope, cx);
    let new_tab = opens_new_tab(cx);
    let content = cx.new(|cx| {
        // The Find button follows the choice of a scope too.
        cx.observe(&combo, |_, _, cx| cx.notify()).detach();
        UsageOptionsDialog { target: target.into(), usages: true, scope: combo, new_tab }
    });
    let button = jolt_ui::button::height(cx);
    let (content_size, min_size) =
        content.update(cx, |dialog, cx| (dialog.size(SCOPE_COMBO_WIDTH + button, window, cx), dialog.size(SCOPE_MIN_WIDTH, window, cx)));
    let (checked, asked, chosen) = (content.clone(), content.clone(), content.clone());
    let south_additional = can_reuse_tab.then(|| SouthAdditional {
        width: CheckBox::width(&control_text(FIND, "find.open.in.new.tab.checkbox", &[], cx), window, cx)
            + 2. * (NEW_TAB_BORDER + FLOW_GAP),
        height: CheckBox::height(1, cx) + 2. * FLOW_GAP,
        render: std::rc::Rc::new(move |_, cx| asked.update(cx, |dialog, cx| dialog.render_new_tab(cx))),
    });
    let options = DialogOptions {
        content_min_size: Some(min_size),
        buttons: vec![
            DialogButton::new("Cancel"),
            DialogButton::default(message("find.dialog.find.button", cx)).enabled_when(move |cx| checked.read(cx).usages),
        ],
        south_additional,
        help: Some("reference.dialogs.findUsages.other"),
        focus: Some(content.read(cx).scope.focus_handle(cx)),
        ..DialogOptions::new(message("find.usages.dialog.title", cx), content, content_size)
    };
    let owner = window.window_handle();
    let closed = move |result, cx: &mut App| {
        if result != DialogResult::Button(1) {
            return;
        }
        let dialog = chosen.read(cx);
        let (scope, new_tab) = (dialog.scope.read(cx).selected(), dialog.new_tab);
        ProjectProperties::set(source.root(), SCOPE_KEY, source.scope_name(scope).into());
        if can_reuse_tab && new_tab != opens_new_tab(cx) {
            toggle_new_tab(cx);
        }
        owner.update(cx, |_, window, cx| find(source, scope, window, cx)).ok();
    };
    DialogWrapper::open(options, window, closed, cx);
}
