// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreDefaultsConfigurable.kt.

//! Languages & Frameworks | Default Exclusions: the lines that exclude folders and files in a
//! project without an `.analysisignore` file.

use std::collections::BTreeSet;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Window};

use crate::default_exclusions;
use crate::patterns_panel::PatternsPanel;
use crate::text::message;

pub const ID: &str = "analysis.ignore.defaults";

const BUNDLE: &str = "messages.LangBundle";
const HINT: &str = "analysis.ignore.settings.default.exclusions.hint";

pub struct DefaultExclusionsPage {
    panel: Entity<PatternsPanel>,
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    vec![message(BUNDLE, "analysis.ignore.settings.defaults.display.name", cx), message(BUNDLE, HINT, cx)]
}

impl DefaultExclusionsPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let hint = message(BUNDLE, HINT, cx);
        let unsupported = message(BUNDLE, "analysis.ignore.settings.default.exclusions.error.unsupported", cx);
        let panel = cx.new(|cx| PatternsPanel::new(hint, default_exclusions::is_supported_line, unsupported, cx));
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        let mut page = Self { panel };
        page.reset(cx);
        page
    }

    /// The list sorts the lines, so their order doesn't count.
    pub fn is_modified(&self, cx: &App) -> bool {
        let set = |lines: &[String]| lines.iter().cloned().collect::<BTreeSet<_>>();
        set(&self.panel.read(cx).patterns()) != set(&default_exclusions::lines())
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        default_exclusions::set_lines(self.panel.read(cx).patterns(), cx);
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.set_patterns(default_exclusions::lines().to_vec(), cx));
    }

    /// `selectDefaultExclusion`.
    pub fn highlight(&mut self, line: &str, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.highlight(line, cx));
    }
}

impl Render for DefaultExclusionsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.panel.clone()
    }
}
