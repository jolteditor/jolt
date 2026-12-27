// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/breadcrumbs/Crumb.java (moveEditorCaretTo, select)
// - platform/platform-impl/src/com/intellij/xml/breadcrumbs/BreadcrumbsForceShownSettings.java
// - xml/impl/src/com/intellij/codeInsight/daemon/impl/tagTreeHighlighting/XmlTagTreeBreadcrumbsPresentationProvider.java

//! What the bar with the breadcrumbs needs of its editor.

use std::ops::Range;

use super::*;

impl Editor {
    /// Whether the breadcrumbs were turned on or off for this editor alone (`getForcedShown`).
    pub fn forced_breadcrumbs(&self) -> Option<bool> {
        self.forced_breadcrumbs
    }

    /// `setForcedShown`.
    pub fn force_breadcrumbs(&mut self, shown: Option<bool>, cx: &mut Context<Self>) {
        self.forced_breadcrumbs = shown;
        cx.notify();
    }

    /// `PsiCrumb.navigate`: the caret goes to `offset`, with what is selected and the other carets staying as they are, unless
    /// there is something new to select.
    pub(crate) fn go_to_crumb(&mut self, offset: usize, selection: Option<Range<usize>>, cx: &mut Context<Self>) {
        self.start_command();
        let len = self.document.len_chars();
        let place = |this: &Self, offset: usize| this.position_of(offset.min(len));
        let own = self.own_caret();
        let target = place(self, offset);
        self.without_scrolling(|this| this.set_caret(target, false, cx));
        self.desired_x = None;
        if own.selects() {
            self.put_own_caret(own.with_caret(self.caret));
        }
        self.merge_carets();
        self.make_caret_visible(cx);
        if let Some(selection) = selection {
            self.select_around_caret((place(self, selection.start), place(self, selection.end)), cx);
        }
    }

    /// A right click beside the text at the gutter's side, which has the gutter's menu.
    pub(crate) fn popup_beside_gutter(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let line = self.position_at(position, window, cx).line;
        cx.emit(EditorEvent::GutterPopup { position, line, bookmark: false });
    }
}
