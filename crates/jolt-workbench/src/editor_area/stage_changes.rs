// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerBase.kt (rollbackChanges)
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (stageChanges, unstageChanges, rollbackChanges)

//! Staging, unstaging and rolling back single changes of an open file.

use std::sync::Arc;

use gpui::{App, Context, Entity, Pixels, Point, Window};
use jolt_editor::line_status::{LineStatusRange, MarkedRange, StagedChanges};
use jolt_editor::{Document, Editor};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::MachinePath;

use super::EditorArea;
use super::files::Stored;

const GIT: &str = "messages.GitBundle";

/// `partiallyApplyBlocks`: the ranges' lines in the editor become those of `source`, in one step with the name that `key` of
/// `bundle` has.
fn take_lines(
    editor: &Entity<Editor>,
    source: Arc<Document>,
    ranges: Vec<LineStatusRange>,
    (bundle, key): (&str, &str),
    window: &mut Window,
    cx: &mut App,
) {
    let name = ActionTexts::message(bundle, key, &[], cx);
    let take = move |editor: &mut Editor, _: &mut Window, cx: &mut Context<Editor>| {
        let document = editor.document().clone();
        let taken = |range: &LineStatusRange| {
            let source_lines = range.vcs_line1..range.vcs_line2;
            crate::diff_viewer::apply_modification(&document, range.line1..range.line2, &source, source_lines)
        };
        let edits: Vec<_> = ranges.iter().filter_map(taken).map(|(start, end, text)| (start..end, text)).collect();
        editor.in_named_command(name, |editor| editor.replace_differences(&edits, cx));
    };
    editor.update(cx, |editor, cx| editor.change_with_access(take, window, cx));
}

/// The same change seen from the other text.
fn reversed(range: LineStatusRange) -> LineStatusRange {
    LineStatusRange { line1: range.vcs_line1, line2: range.vcs_line2, vcs_line1: range.line1, vcs_line2: range.line2 }
}

impl EditorArea {
    /// The text that the index has of a file, with what isn't saved yet.
    pub(super) fn staged_base(&self, path: &MachinePath, cx: &App) -> Option<Arc<String>> {
        self.staged_text(path, cx).map(Arc::new).or_else(|| self.line_status.staged_content(path))
    }

    /// The changes of a file with the staging area, as its texts are now, and those of its `ranges` that are still there
    /// (`LineStatusTrackerBlockOperations.findBlock`).
    fn staged_changes(
        &self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        ranges: &[LineStatusRange],
        cx: &App,
    ) -> Option<(StagedChanges, Vec<MarkedRange>)> {
        let (base, staged) = (self.line_status.base(path)?, self.staged_base(path, cx)?);
        let changes = StagedChanges::compute(&base, &staged, &editor.read(cx).text());
        let found = changes.ranges().into_iter().filter(|marked| ranges.contains(&marked.range)).collect();
        Some((changes, found))
    }

    /// `rollbackChanges`: the ranges' lines become the last commit's again. With the staging area, those of them that aren't staged
    /// become the staged ones.
    pub(crate) fn roll_back_changes(
        &mut self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        ranges: Vec<LineStatusRange>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::VcsSettings::get(cx).staging_area {
            let Some((changes, found)) = self.staged_changes(editor, path, &ranges, cx) else { return };
            let (Some(staged), unstaged) = (self.staged_base(path, cx), changes.unstaged_in(&found)) else { return };
            let name = (GIT, "stage.revert.unstaged.range.command.name");
            return take_lines(editor, Arc::new(Document::from_text(&staged)), unstaged, name, window, cx);
        }
        let Some(base) = self.line_status.base(path) else { return };
        let name = ("messages.DiffBundle", "rollback.change.command.name");
        take_lines(editor, Arc::new(Document::from_text(&base)), ranges, name, window, cx);
    }

    /// `stageChanges` and `unstageChanges` from a change's popup, which shows again for what the change is then
    /// (`reopenRange`), or closes if nothing is left of it. The step is one of the staged text's, not of the file's
    /// (`git.stage.separate.undo.stack`).
    pub(crate) fn stage_change(
        &mut self,
        editor: &Entity<Editor>,
        path: &MachinePath,
        (range, stages): (LineStatusRange, bool),
        anchor: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (editor, path) = (editor.clone(), path.to_path_buf());
        self.with_stored(vec![Stored::Index(path.clone())], window, cx, move |this, mut editors, window, cx| {
            if let Some(staged) = editors.pop().flatten()
                && let Some((changes, found)) = this.staged_changes(&editor, &path, &[range], cx)
                && let Some(base) = this.line_status.base(&path)
            {
                let (source, lines, key) = if stages {
                    let unstaged = changes.unstaged_in(&found).into_iter().map(reversed).collect();
                    (editor.read(cx).document().clone(), unstaged, "stage.add.range.command.name")
                } else {
                    (Arc::new(Document::from_text(&base)), changes.staged_in(&found), "stage.revert.staged.range.command.name")
                };
                take_lines(&staged, source, lines, (GIT, key), window, cx);
                this.staged_text_changed(&path, cx);
            }
            this.refresh_line_status_now(&path, cx);
            if editor.read(cx).line_status(cx).contains(&range) {
                this.show_line_status_popup(&editor, &path, range, anchor, window, cx);
            } else {
                this.close_line_status_popup(cx);
            }
        });
    }
}
