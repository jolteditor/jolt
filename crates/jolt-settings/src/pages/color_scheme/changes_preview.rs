// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsPreviewPanel.java.

//! The preview of the version control colors: lines changed in every way, and annotations of every age.

use std::sync::Arc;

use gpui::{App, Context, Window};
use jolt_editor::line_status::{InnerRange, LineStatusRange, MarkedRange, RangeType};
use jolt_editor::{
    AnnotationColumn, Document, Editor, EditorKind, GAP_BETWEEN_ANNOTATIONS, GutterAnnotation, annotation_anchors, annotation_palette,
};
use jolt_theme::EditorColorsScheme;

use crate::text::text;

const VCS: &str = "messages.VcsBundle";
/// The lines, by their texts' names after `vcs.preview.panel.`, and the line breaks after each.
const LINES: [(&str, usize); 10] = [
    ("deleted.line.below", 2),
    ("modified.line", 2),
    ("added.line", 2),
    ("line.with.modified.whitespaces", 2),
    ("added.line", 1),
    ("line.with.modified.whitespaces.and.deletion.after", 2),
    ("deleted.ignored.line.below", 2),
    ("modified.ignored.line", 2),
    ("added.ignored.line", 2),
    ("last.commit.modified.line", 2),
];
const LAST_COMMIT_LINE: usize = 17;

/// The changes with the keys of their colors.
fn changes() -> [(MarkedRange, &'static str); 8] {
    use RangeType::{Deleted, Equal, Inserted, Modified};
    // `createModifiedRange`.
    let modified = |line1: usize, kinds: &[RangeType]| {
        let mut lines = 0;
        let parts = kinds.iter().map(|&kind| {
            let line1 = lines;
            lines += usize::from(kind != Deleted);
            InnerRange { line1, line2: lines, kind }
        });
        let inner = Some(parts.collect());
        MarkedRange { range: LineStatusRange { line1, line2: line1 + lines, vcs_line1: 0, vcs_line2: 1 }, inner, is_ignored: false }
    };
    let plain = |line1, line2, vcs_line2| MarkedRange::from(LineStatusRange { line1, line2, vcs_line1: 0, vcs_line2 });
    let ignored = |marked| MarkedRange { is_ignored: true, ..marked };
    [
        (plain(1, 1, 1), "DELETED_LINES_COLOR"),
        (modified(2, &[Modified]), "MODIFIED_LINES_COLOR"),
        (modified(4, &[Inserted]), "ADDED_LINES_COLOR"),
        (modified(6, &[Equal]), "WHITESPACES_MODIFIED_LINES_COLOR"),
        (modified(8, &[Inserted, Equal, Deleted]), "WHITESPACES_MODIFIED_LINES_COLOR"),
        (ignored(plain(12, 12, 1)), "IGNORED_DELETED_LINES_BORDER_COLOR"),
        (ignored(modified(13, &[Modified])), "IGNORED_MODIFIED_LINES_BORDER_COLOR"),
        (ignored(plain(15, 16, 0)), "IGNORED_ADDED_LINES_BORDER_COLOR"),
    ]
}

/// The key of the color of a change that was clicked.
pub fn key_of(range: &LineStatusRange) -> Option<&'static str> {
    changes().into_iter().find(|(change, _)| change.range == *range).map(|(_, key)| key)
}

/// The text, which has a line for every color of the annotations.
fn sample(colors: usize, cx: &App) -> String {
    let mut sample = String::new();
    for (name, breaks) in LINES {
        sample.push_str(&text(VCS, &format!("vcs.preview.panel.{name}"), &[], cx));
        sample.push_str(&"\n".repeat(breaks));
    }
    sample.push_str(&"\n".repeat(colors.saturating_sub(LINES.iter().map(|(_, breaks)| breaks).sum())));
    sample
}

/// `MyTextAnnotationGutterProvider`.
fn annotation(scheme: &EditorColorsScheme, lines: usize, cx: &App) -> GutterAnnotation {
    let palette = annotation_palette(scheme);
    let name = text(VCS, "annotation.background", &[], cx);
    let mut texts = vec![name.clone(); palette.len()];
    for (number, line) in annotation_anchors(scheme) {
        texts[line] = format!("{name} #{number}").into();
    }
    let color = |key| scheme.color(key).map_or(gpui::blue(), jolt_ui::hsla);
    let (normal, last) = (color("ANNOTATIONS_COLOR"), color("ANNOTATIONS_LAST_COMMIT_COLOR"));
    GutterAnnotation {
        // `getLeftMargin` isn't given: half the gap.
        columns: vec![AnnotationColumn {
            lines: texts,
            margin: true,
            left_margin: (GAP_BETWEEN_ANNOTATIONS / 2.).floor(),
            ..Default::default()
        }],
        foreground: (0..lines).map(|line| if line == LAST_COMMIT_LINE { last } else { normal }).collect(),
        background: palette.into_iter().map(Some).collect(),
    }
}

pub fn editor(scheme: Arc<EditorColorsScheme>, window: &mut Window, cx: &mut Context<Editor>) -> Editor {
    let sample = sample(annotation_palette(&scheme).len(), cx);
    let mut editor = Editor::new(Arc::new(Document::from_text(&sample)), window, cx);
    editor.set_viewer(true, cx);
    editor.set_kind(EditorKind::ChangesSample, cx);
    editor.set_line_status(Some(changes().into_iter().map(|(change, _)| change).collect()), cx);
    show_scheme(&mut editor, scheme, cx);
    editor
}

/// Shows another scheme, or a changed one (`updateView`). It can't when there are lines for more or fewer colors now.
pub fn show_scheme(editor: &mut Editor, scheme: Arc<EditorColorsScheme>, cx: &mut Context<Editor>) -> bool {
    let lines = sample(annotation_palette(&scheme).len(), cx).lines().count();
    if editor.document().line_count() != lines + 1 {
        return false;
    }
    let annotation = annotation(&scheme, lines + 1, cx);
    editor.set_scheme(scheme, cx);
    editor.set_annotation(Some(annotation), cx);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_has_an_option() {
        for (change, key) in changes() {
            assert!(super::super::options::VCS.iter().any(|option| option.key == key), "{key}");
            assert_eq!(key_of(&change.range), Some(key));
        }
        let (both, _) = &changes()[4];
        assert_eq!((both.range.line1, both.range.line2), (8, 10));
        let last = both.inner.as_ref().and_then(|parts| parts.last().copied());
        assert_eq!(last, Some(InnerRange { line1: 2, line2: 2, kind: RangeType::Deleted }));
    }
}
