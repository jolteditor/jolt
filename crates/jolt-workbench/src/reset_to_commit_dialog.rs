// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/reset/GitNewResetDialog.kt
// - plugins/git4idea/shared/src/git4idea/reset/GitResetMode.java

//! The dialog of the log's "Reset Current Branch to Here…": which commit the branch goes to, and what becomes of the changes.

use gpui::{App, Context, IntoElement, Render, Size, Window, size};
use jolt_git::{Commit, Repository, ResetMode};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form_layout::{Cell, Row, layout_dialog};
use jolt_ui::notification_balloon::escape_html;
use jolt_ui::strings::shorten_text_with_symbol;
use jolt_vcs_log::users::user_name;

use crate::change_diff::short_hash;
use crate::main_menu::message;

const GIT: &str = "messages.GitBundle";
/// How long the commit's subject and its author may be.
const MAX_LENGTH: usize = 40;
/// `DEFAULT_COMMENT_WIDTH`.
const COMMENT_COLUMNS: usize = 70;

pub(crate) struct ResetToCommitDialog {
    /// From where to where, as HTML.
    route: String,
    explanation: String,
    mode: ResetMode,
}

impl ResetToCommitDialog {
    pub(crate) fn new(repository: &Repository, commit: &Commit, mode: ResetMode, cx: &App) -> Self {
        let route = route(&source(repository), commit, cx);
        Self { route, explanation: message(GIT, "git.reset.dialog.description", &[], cx), mode }
    }

    pub(crate) fn mode(&self) -> ResetMode {
        self.mode
    }

    fn rows(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = vec![
            Row::new(vec![Cell::rich_label(&self.route, window, cx)]),
            Row::new(vec![Cell::rich_label(&self.explanation, window, cx)]),
        ];
        let group = RadioGroup::default();
        for mode in ResetMode::ALL {
            let key = format!("git.reset.mode.{}", mode.name());
            // Its first letter is its mnemonic.
            let name = format!("\u{1B}{}", message(GIT, &key, &[], cx));
            let width = CheckBox::width(&name, window, cx);
            let dialog = cx.weak_entity();
            let radio = CheckBox::radio(mode.name(), name, self.mode == mode).in_group(&group).on_toggle(move |_, _, cx| {
                dialog
                    .update(cx, |dialog, cx| {
                        dialog.mode = mode;
                        cx.notify();
                    })
                    .ok();
            });
            rows.push(Row::new(vec![Cell::checkbox(radio, width)]));
            let description = message(GIT, &format!("{key}.description"), &[], cx);
            rows.push(Row::comment_wrapped(&description, COMMENT_COLUMNS, true, window, cx));
        }
        rows
    }

    pub(crate) fn preferred_size(&self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let (_, width, height) = layout_dialog(self.rows(window, cx), window, cx);
        size(width, height)
    }
}

impl Render for ResetToCommitDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        layout_dialog(self.rows(window, cx), window, cx).0
    }
}

/// `getSourceText`: the current branch, or HEAD with its commit.
fn source(repository: &Repository) -> String {
    repository
        .current_branch()
        .or_else(|| repository.rebased_branch())
        .unwrap_or_else(|| repository.head().map_or_else(|| "HEAD".to_owned(), |head| format!("HEAD ({})", short_hash(&head))))
}

fn route(source: &str, commit: &Commit, cx: &App) -> String {
    let shortened = |text: &str| escape_html(&shorten_text_with_symbol(text, MAX_LENGTH, 0, "..."));
    let target = format!("<b>{}</b> \"{}\"", short_hash(&commit.hash), shortened(&commit.subject));
    let author = format!("<code>{}</code>", shortened(&user_name(&commit.author, &commit.author_email)));
    let target = message(GIT, "git.reset.dialog.description.commit.details.by.author", &[&target, &author], cx);
    format!("<b>{}</b> -> {target}", escape_html(source))
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn tells_from_where_to_where(cx: &mut TestAppContext) {
        cx.update(crate::test_support::load_texts);
        let commit = Commit {
            hash: "0123456789abcdef0123456789abcdef01234567".to_owned(),
            parents: Vec::new(),
            author: String::new(),
            author_email: "ada@example.org".to_owned(),
            author_time: 0,
            committer: String::new(),
            committer_email: String::new(),
            commit_time: 0,
            subject: "Compare a < b before the two of them are swapped".to_owned(),
            message: String::new(),
        };
        let route = cx.update(|cx| route("main", &commit, cx));
        let expected = "<b>main</b> -> <b>01234567</b> \"Compare a &lt; b before the two of them ...\" by <code>ada</code>";
        assert_eq!(route, expected);
    }
}
