// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/BaseCommitMessageInspection.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/BodyLimitInspection.kt
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/SubjectBodySeparationInspection.java
// - platform/vcs-impl/src/com/intellij/vcs/commit/message/SubjectLimitInspection.kt

//! The rules that commit messages are checked by, and how to make a message follow them.

use std::ops::Range;

use gpui::{App, Context, SharedString};
use jolt_editor::{Document, Editor, Severity};
use jolt_settings::commit_message_inspections::{InspectionProfile, MessageInspection};
use jolt_ui::popup_menu::ActionTexts;

pub(super) fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.VcsBundle", key, args, cx).unwrap_or_default()
}

/// What makes a message follow the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    /// Before the line.
    AddBlankLine(usize),
    WrapLine(usize),
    /// All of it.
    Reformat,
}

impl Fix {
    pub fn text_key(&self) -> &'static str {
        match self {
            Self::AddBlankLine(_) => "settings.commit.message.body.add.blank.line.fix",
            Self::WrapLine(_) => "commit.message.intention.family.name.wrap.line",
            Self::Reformat => "commit.message.intention.family.name.reformat.commit.message",
        }
    }
}

/// `ProblemDescriptor`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Problem {
    /// Characters of the message.
    pub range: Range<usize>,
    pub message: SharedString,
    pub severity: Severity,
    pub fixes: Vec<Fix>,
}

/// `checkRightMargin`: what of a line is past the margin.
fn past_margin(document: &Document, line: usize, margin: usize) -> Option<Range<usize>> {
    let (start, length) = (document.char_index(line, 0), document.line_len(line));
    (length > margin).then(|| start + margin..start + length)
}

/// What is wrong with a message.
pub(super) fn problems(document: &Document, profile: &InspectionProfile, cx: &App) -> Vec<Problem> {
    let mut found = Vec::new();
    let mut check = |inspection, lines: Range<usize>, key: &str, fixes: &dyn Fn(usize) -> Vec<Fix>| {
        let state = profile.of(inspection);
        if !state.enabled {
            return;
        }
        let margin = if inspection == MessageInspection::SubjectBodySeparation { 0 } else { state.right_margin };
        for line in lines {
            if let Some(range) = past_margin(document, line, margin) {
                let message = message(key, &[&margin.to_string()], cx);
                found.push(Problem { range, message, severity: state.severity, fixes: fixes(line) });
            }
        }
    };
    let count = document.line_count();
    let missing = "commit.message.missing.blank.line.between.subject.and.body";
    check(MessageInspection::SubjectBodySeparation, 1..count.min(2), missing, &|line| vec![Fix::AddBlankLine(line), Fix::Reformat]);
    let subject = "commit.message.inspection.message.subject.should.not.exceed.characters";
    check(MessageInspection::SubjectLimit, 0..1, subject, &|_| Vec::new());
    let body = "commit.message.inspection.message.body.lines.should.not.exceed.characters";
    check(MessageInspection::BodyLimit, 1..count, body, &|line| vec![Fix::WrapLine(line), Fix::Reformat]);
    found
}

/// `doApplyFix`.
pub(super) fn apply(fix: &Fix, profile: &InspectionProfile, editor: &mut Editor, cx: &mut Context<Editor>) {
    let margin = profile.of(MessageInspection::BodyLimit).right_margin;
    match *fix {
        Fix::AddBlankLine(line) => add_blank_line(line, editor, cx),
        Fix::WrapLine(line) => editor.wrap_long_lines(line..line + 1, margin, cx),
        // `ReformatCommitMessageAction.reformat`: each check that is on, whether it finds something or not.
        Fix::Reformat => {
            if profile.of(MessageInspection::SubjectBodySeparation).enabled {
                let document = editor.document().clone();
                add_blank_line(1, editor, cx);
                if !document.same_text(editor.document()) {
                    editor.join_next_step();
                }
            }
            if profile.of(MessageInspection::BodyLimit).enabled {
                editor.wrap_long_lines(1..editor.document().line_count(), margin, cx);
            }
        }
    }
}

fn add_blank_line(line: usize, editor: &mut Editor, cx: &mut Context<Editor>) {
    let document = editor.document();
    if line < document.line_count() && document.line_len(line) > 0 {
        let start = document.char_index(line, 0);
        editor.replace_text(start, start, "\n", cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> InspectionProfile {
        let mut profile = InspectionProfile::default();
        for inspection in MessageInspection::ALL {
            let state = profile.of_mut(inspection);
            (state.enabled, state.right_margin) = (true, 10);
        }
        profile
    }

    #[gpui::test]
    fn finds_what_is_wrong(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let of = |text: &str, profile: &InspectionProfile| -> Vec<_> {
                problems(&Document::from_text(text), profile, cx).into_iter().map(|problem| (problem.range, problem.fixes)).collect()
            };
            let all = profile();
            assert_eq!(of("0123456789\n\n0123456789", &all), []);
            assert_eq!(of("0123456789ab", &all), [(10..12, vec![])]);
            assert_eq!(
                of("a\n0123456789ab", &all),
                [(2..14, vec![Fix::AddBlankLine(1), Fix::Reformat]), (12..14, vec![Fix::WrapLine(1), Fix::Reformat])]
            );
            assert_eq!(of("0123456789ab\nb", &InspectionProfile::default()), []);
        });
    }

    #[gpui::test]
    fn reformats_a_message_in_one_step(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).unwrap());
        let (editor, mut cx) = cx
            .add_window_view(|window, cx| Editor::new(std::sync::Arc::new(Document::from_text("Subject\nbody that is long")), window, cx));
        let cx = &mut cx;
        editor.update(cx, |editor, cx| {
            apply(&Fix::Reformat, &profile(), editor, cx);
            assert_eq!(editor.text(), "Subject\n\nbody that \nis long");
            editor.undo(cx);
            editor.undo(cx);
            assert_eq!(editor.text(), "Subject\nbody that is long");
        });
    }
}
