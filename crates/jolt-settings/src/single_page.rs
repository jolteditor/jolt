// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SingleSettingEditor.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/ConfigurableEditor.java
// - platform/platform-impl/src/com/intellij/openapi/options/ex/SingleConfigurableEditor.java

//! A page of the settings in a dialog of its own (`ShowSettingsUtil.editConfigurable`).

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, size};
use jolt_ui::ActiveTheme;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_util::machine_path::MachinePath;

/// The line over the buttons of a dialog in the compact style (`DialogStyle.COMPACT`).
const SOUTH_LINE: f32 = 1.;

pub(crate) trait SinglePage: Render {
    /// The topic of its help (`getHelpTopic`).
    const HELP: &'static str;

    fn set_width(&mut self, width: f32);
    fn is_modified(&self, cx: &App) -> bool;
    /// Applies the changes, or tells why it can't.
    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString>
    where
        Self: Sized;
}

/// `ShowSettingsUtilImpl.createDimensionKey`, of a page's name.
fn dimension_key(name: &str) -> String {
    format!("#{}", name.replace(['\n', ' '], "_"))
}

/// Applies a page's changes if there are any, or shows why it can't; whether it went well.
fn apply<P: SinglePage>(page: &Entity<P>, window: &mut Window, cx: &mut App) -> bool {
    if !page.read(cx).is_modified(cx) {
        return true;
    }
    match page.update(cx, |page, cx| page.apply(cx)) {
        Ok(()) => {
            crate::storage::save(cx);
            true
        }
        Err(message) => {
            crate::dialog::show_error(message, window, cx);
            false
        }
    }
}

/// Shows a page in a dialog with an Apply button that leaves the other windows usable (`SingleConfigurableEditor` with
/// `IdeModalityType.MODELESS`), its place kept under the page's name.
#[allow(clippy::too_many_arguments)]
pub(crate) fn open_modeless<P: SinglePage>(
    root: &MachinePath,
    title: SharedString,
    name: &str,
    page: Entity<P>,
    preferred: Size<f32>,
    least: Size<f32>,
    window: &mut Window,
    cx: &mut App,
) {
    const APPLY: usize = 1;
    let content = cx.new(|cx| {
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        PageContent { page: page.clone(), has_border: false }
    });
    let applied = Rc::new(Cell::new(false));
    let was_applied = applied.clone();
    // `ApplyAction.doAction`: `setCancelButtonText`.
    let cancel = DialogButton::new("Cancel").label_when(move |_| if was_applied.get() { "\u{1B}Close" } else { "Cancel" }.into());
    let changed = page.clone();
    let options = DialogOptions {
        place: Some(crate::window_state::dialog_place(root, &dimension_key(name), window, cx)),
        content_min_size: Some(least),
        help: Some(P::HELP),
        modal: false,
        buttons: vec![
            cancel,
            DialogButton::new("\u{1B}Apply").enabled_when(move |cx| changed.read(cx).is_modified(cx)),
            DialogButton::default("OK"),
        ],
        before_close: Some(Rc::new(move |result, window, cx| match result {
            DialogResult::Button(APPLY) => {
                let is_modified = page.read(cx).is_modified(cx);
                if apply(&page, window, cx) && is_modified {
                    applied.set(true);
                }
                window.refresh();
                false
            }
            DialogResult::Button(button) if button > APPLY => apply(&page, window, cx),
            _ => true,
        })),
        ..DialogOptions::new(title, content, preferred)
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

/// Shows a page, given with its preferred and its least size.
pub(crate) fn open<P: SinglePage>(
    root: &MachinePath,
    title: SharedString,
    page: Entity<P>,
    preferred: Size<f32>,
    least: Size<f32>,
    window: &mut Window,
    cx: &mut App,
) {
    let around = |page: Size<f32>| crate::dialog::page_size(page) + size(0., SOUTH_LINE);
    let content = cx.new(|cx| {
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        PageContent { page: page.clone(), has_border: true }
    });
    let key = dimension_key(&title);
    let options = DialogOptions {
        place: Some(crate::window_state::dialog_place(root, &key, window, cx)),
        content_min_size: Some(around(least)),
        content_border: false,
        help: Some(P::HELP),
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        before_close: Some(Rc::new(move |result, window, cx| result != DialogResult::Button(1) || apply(&page, window, cx))),
        ..DialogOptions::new(title, content, around(preferred))
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

struct PageContent<P> {
    page: Entity<P>,
    /// Whether it has the border of a settings page, and the line under it.
    has_border: bool,
}

impl<P: SinglePage> Render for PageContent<P> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let page = jolt_ui::size_aware(move |area, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, _| page.set_width(f32::from(area.width)));
            div().size_full().child(page.clone()).into_any_element()
        });
        if !self.has_border {
            return div().size_full().child(page);
        }
        let line = cx.theme().color_or("Borders.color", 0x26282C);
        crate::dialog::page_border().size_full().border_b_1().border_color(line).child(page)
    }
}
