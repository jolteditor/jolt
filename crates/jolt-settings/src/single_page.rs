// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SingleSettingEditor.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/ConfigurableEditor.java

//! A page of the settings in a dialog of its own (`ShowSettingsUtil.editConfigurable`).

use std::path::Path;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, size};
use jolt_ui::ActiveTheme;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};

/// The line over the buttons of a dialog in the compact style (`DialogStyle.COMPACT`).
const SOUTH_LINE: f32 = 1.;

pub(crate) trait SinglePage: Render {
    fn set_width(&mut self, width: f32);
    fn is_modified(&self, cx: &App) -> bool;
    /// Applies the changes, or tells why it can't.
    fn apply(&mut self, cx: &mut Context<Self>) -> Result<(), SharedString>
    where
        Self: Sized;
}

/// Shows a page, given with its preferred and its least size.
pub(crate) fn open<P: SinglePage>(
    root: &Path,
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
        PageContent { page: page.clone() }
    });
    // `ShowSettingsUtilImpl.createDimensionKey`.
    let key = format!("#{}", title.replace(['\n', ' '], "_"));
    let options = DialogOptions {
        place: Some(crate::window_state::dialog_place(root, &key, window, cx)),
        content_min_size: Some(around(least)),
        content_border: false,
        help: true,
        buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
        before_close: Some(Rc::new(move |result, window, cx| {
            if result != DialogResult::Button(1) || !page.read(cx).is_modified(cx) {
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
        })),
        ..DialogOptions::new(title, content, around(preferred))
    };
    DialogWrapper::open(options, window, |_, _| {}, cx);
}

struct PageContent<P> {
    page: Entity<P>,
}

impl<P: SinglePage> Render for PageContent<P> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let page = jolt_ui::size_aware(move |area, _: &mut Window, cx: &mut App| {
            page.update(cx, |page, _| page.set_width(f32::from(area.width)));
            div().size_full().child(page.clone()).into_any_element()
        });
        let line = cx.theme().color_or("Borders.color", 0x26282C);
        crate::dialog::page_border().size_full().border_b_1().border_color(line).child(page)
    }
}
