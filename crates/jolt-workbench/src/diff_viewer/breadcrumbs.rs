// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/util/breadcrumbs/DiffBreadcrumbsPanel.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/breadcrumbs/SimpleDiffBreadcrumbsPanel.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/DiffContentLayoutPanel.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/side/DiffContentPanel.java

//! The breadcrumbs of a comparison's sides.

use gpui::prelude::*;
use gpui::{App, Context, Entity, div};
use jolt_editor::BreadcrumbsPanel;
use jolt_settings::{BreadcrumbsPlacement, TextDiffSettings};

use super::SimpleDiffViewer;

impl SimpleDiffViewer {
    /// `updateVisibility`: a side has them if they are on for comparisons and for its language.
    pub(super) fn update_breadcrumbs(&mut self, cx: &mut Context<Self>) {
        let is_on = TextDiffSettings::get(cx).breadcrumbs != BreadcrumbsPlacement::Hidden;
        for side in 0..2 {
            let editor = &self.editors[side];
            let is_shown = is_on
                && self.only.is_none_or(|only| only == side)
                && crate::editor_area::breadcrumbs::language_of(editor.read(cx))
                    .is_some_and(|language| jolt_settings::shows_breadcrumbs_for(language, cx));
            if is_shown != self.breadcrumbs[side].is_some() {
                self.breadcrumbs[side] = is_shown.then(|| cx.new(|cx| BreadcrumbsPanel::new(editor, cx)));
            }
        }
    }

    /// What is above a side's text, under its title, and below it. The room above is the same on both sides
    /// (`syncTitleHeights`).
    pub(super) fn breadcrumbs(&self, side: usize, cx: &App) -> [Option<gpui::Div>; 2] {
        let bar = |panel: &Entity<BreadcrumbsPanel>| div().flex_none().w_full().child(panel.clone());
        let panel = self.breadcrumbs[side].as_ref();
        match TextDiffSettings::get(cx).breadcrumbs {
            BreadcrumbsPlacement::Top => {
                let above = self.has_breadcrumbs_above(cx).then(|| match panel {
                    Some(panel) => bar(panel),
                    None => div().flex_none().h(jolt_ui::breadcrumbs::height(cx)),
                });
                [above, None]
            }
            BreadcrumbsPlacement::Bottom => [None, panel.map(bar)],
            BreadcrumbsPlacement::Hidden => [None, None],
        }
    }

    /// The bars of the sides that have one, and whether they are above.
    pub(crate) fn shown_breadcrumbs(&self, cx: &App) -> impl Iterator<Item = (&Entity<BreadcrumbsPanel>, bool)> {
        let is_above = self.has_breadcrumbs_above(cx);
        self.breadcrumbs.iter().flatten().map(move |panel| (panel, is_above))
    }

    fn has_breadcrumbs_above(&self, cx: &App) -> bool {
        TextDiffSettings::get(cx).breadcrumbs == BreadcrumbsPlacement::Top && self.breadcrumbs.iter().any(Option::is_some)
    }

    /// How much is above the left side's editor and below it.
    pub(super) fn breadcrumbs_beside_divider(&self, cx: &App) -> [f32; 2] {
        let height = f32::from(jolt_ui::breadcrumbs::height(cx));
        let is_below = TextDiffSettings::get(cx).breadcrumbs == BreadcrumbsPlacement::Bottom && self.breadcrumbs[0].is_some();
        [self.has_breadcrumbs_above(cx), is_below].map(|shows| if shows { height } else { 0. })
    }
}
