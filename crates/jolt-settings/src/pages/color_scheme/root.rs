// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptions.java.

//! Editor | Color Scheme: the scheme, and links to the pages with its colors.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use jolt_ui::scrollbar::{self, Scrollbar};

use super::model::ColorSchemesModel;
use super::page::schemes_row;
use super::{ColorSchemesPanel, ID};
use crate::pages::GoToPage;
use crate::text::text;

const APPLICATION: &str = "messages.ApplicationBundle";
const DESCRIPTION: &str = "description.colors.and.fonts";
/// `createChildSectionLinkList`'s `emptyTop(11)`.
const LIST_TOP: f32 = 11.;
/// The page's insets, none at the bottom.
const PAGE_TOP: f32 = 11.;
const PAGE_SIDE: f32 = 16.;

pub struct ColorSchemesPage {
    model: Entity<ColorSchemesModel>,
    schemes: Entity<ColorSchemesPanel>,
    /// The pages, in the order of the settings' tree.
    pages: Vec<(&'static str, SharedString)>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    width: f32,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<GoToPage> for ColorSchemesPage {}

impl ColorSchemesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let model = ColorSchemesModel::shared(cx);
        let schemes = cx.new(|cx| ColorSchemesPanel::new(false, cx));
        let tree = crate::registry::children_of(ID, &crate::registry::bundles());
        let scroll = ScrollHandle::new();
        let subscriptions =
            [cx.observe(&model, |_, _, cx| cx.notify()), cx.subscribe(&schemes, |_, _, event: &GoToPage, cx| cx.emit(GoToPage(event.0)))];
        Self {
            model,
            schemes,
            pages: tree.into_iter().map(|node| (node.id, node.name.into())).collect(),
            scrollbar: scrollbar::for_handle(&scroll, cx),
            scroll,
            width: 0.,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.model.read(cx).is_modified(cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, |model, cx| model.apply(true, cx));
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.model.update(cx, ColorSchemesModel::reset);
    }
}

impl Render for ColorSchemesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let open = move |id: &'static str, cx: &mut App| _ = this.update(cx, |_, cx| cx.emit(GoToPage(id)));
        let description = text(APPLICATION, DESCRIPTION, &[], cx);
        let list = crate::dialog::links_panel(Some(description), &self.pages, self.width, open, cx);
        let list = div()
            .id("color-pages")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(div().pt(px(LIST_TOP)).child(list));
        div()
            .size_full()
            .pt(px(PAGE_TOP))
            .px(px(PAGE_SIDE))
            .flex()
            .flex_col()
            .child(schemes_row(&self.schemes, cx))
            .child(scrollbar::vertical_pane(list, &self.scroll, &self.scrollbar, cx).flex_1().min_h_0())
    }
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    vec![text(APPLICATION, "editbox.scheme.type.name", &[], cx), text(APPLICATION, DESCRIPTION, &[], cx)]
}
