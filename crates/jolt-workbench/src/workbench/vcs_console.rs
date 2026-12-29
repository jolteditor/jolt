// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/console/VcsConsoleTabService.kt
// - platform/vcs-impl/src/com/intellij/vcs/console/ShowVcsConsoleTabAction.kt
// - platform/vcs-api/src/com/intellij/openapi/vcs/VcsConsoleLine.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/VcsNotifier.java (addShowDetailsAction)
// - plugins/git4idea/backend/src/console/GitConsoleFoldingImpl.kt

//! The Git window's Console: the commands that change something and what git says to them.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::LazyLock;

use futures::StreamExt as _;
use jolt_editor::console::{ConsoleFolding, TERMINAL_COLORS};
use jolt_git::{ConsoleKind, ConsoleLine};
use jolt_syntax::Keys;
use jolt_ui::notification_balloon::NotificationAction;
use regex::Regex;

use super::log_tabs::VcsTab;
use super::*;
use crate::clipboard_diff::CompareWithClipboard;
use crate::console_view::{ConsoleEvent, ConsoleView};

/// `MAX_PENDING_LINES`: how many of the last lines a new tab has.
const KEPT_LINES: usize = 1000;

type Parts = Vec<(String, Keys)>;

/// What the console shows, and its tab while there is one.
pub(super) struct VcsConsole {
    lines: VecDeque<Parts>,
    has_lines: ConsoleHasLines,
    pub(super) tab: Option<ConsoleTab>,
    _listening: Task<()>,
}

pub(super) struct ConsoleTab {
    pub(super) view: Entity<ConsoleView>,
    pub(super) pinned: bool,
    _events: [Subscription; 2],
}

fn keys(kind: ConsoleKind) -> Keys {
    match kind {
        ConsoleKind::System => &["CONSOLE_SYSTEM_OUTPUT"],
        ConsoleKind::Normal => &["CONSOLE_NORMAL_OUTPUT"],
        ConsoleKind::Error => &["CONSOLE_ERROR_OUTPUT"],
        ConsoleKind::Terminal(index) => TERMINAL_COLORS[usize::from(index) % TERMINAL_COLORS.len()],
    }
}

/// A line as it is printed (`VcsConsoleLine.print`): its break has the color of its last part.
fn printed(line: ConsoleLine) -> Parts {
    let mut parts: Parts = line.parts.into_iter().map(|(kind, text)| (text, keys(kind))).collect();
    let last = parts.last().map_or(keys(ConsoleKind::Normal), |(_, keys)| *keys);
    parts.push(("\n".into(), last));
    parts
}

/// The options that a command's line has for git itself (`GitConsoleFolding`).
fn folded_options(line: &str) -> Vec<(Range<usize>, SharedString)> {
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[.*] git ").expect("the pattern"));
    static OPTIONS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\s-c\s[\w.]+=[^ ]*)+").expect("the pattern"));
    if !COMMAND.is_match(line) {
        return Vec::new();
    }
    let characters = |at: usize| line[..at].chars().count();
    // Without the blank before them.
    OPTIONS.find_iter(line).map(|found| (characters(found.start()) + 1..characters(found.end()), "-c ...".into())).collect()
}

/// Whether a command that ran in `folder` is one of the project's repositories'.
fn is_of_project(folder: &Path, root: &Path) -> bool {
    root.starts_with(folder) || folder.starts_with(root)
}

impl VcsConsole {
    /// Hears of git's commands from now on.
    pub(super) fn listen(root: &Path, has_lines: ConsoleHasLines, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let (sender, mut lines) = futures::channel::mpsc::unbounded();
        let root = root.to_owned();
        jolt_git::listen_to_console(move |line| {
            !sender.is_closed() && (!is_of_project(&line.folder, &root) || sender.unbounded_send(line.clone()).is_ok())
        });
        let listening = cx.spawn_in(window, async move |this, cx| {
            while let Some(line) = lines.next().await {
                let mut printed = vec![printed(line)];
                while let Ok(line) = lines.try_recv() {
                    printed.push(self::printed(line));
                }
                if this.update_in(cx, |this, window, cx| this.print_in_console(printed, window, cx)).is_err() {
                    return;
                }
            }
        });
        Self { lines: VecDeque::new(), has_lines, tab: None, _listening: listening }
    }
}

impl Workbench {
    /// `addMessage`: also makes the tab, which stays behind the one in front.
    fn print_in_console(&mut self, lines: Vec<Parts>, window: &mut Window, cx: &mut Context<Self>) {
        let kept = &mut self.vcs_console.lines;
        kept.extend(lines.iter().cloned());
        kept.drain(..kept.len().saturating_sub(KEPT_LINES));
        self.vcs_console.has_lines.set(true);
        match &self.vcs_console.tab {
            Some(tab) => {
                let editor = tab.view.read(cx).editor().clone();
                editor.update(cx, |editor, cx| editor.print(&lines.concat(), cx));
            }
            None => self.add_console_tab(window, cx),
        }
    }

    /// `createConsoleContentTab`, with the lines there are.
    fn add_console_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folding = ConsoleFolding { in_line: folded_options, is_folded: jolt_git::is_progress_line };
        let view = cx.new(|cx| ConsoleView::new(folding, window, cx));
        let lines: Vec<Parts> = self.vcs_console.lines.iter().cloned().collect();
        let editor = view.read(cx).editor().clone();
        editor.update(cx, |editor, cx| editor.print(&lines.concat(), cx));
        let events = [
            cx.subscribe_in(&view, window, |this, _, event: &ConsoleEvent, window, cx| match event {
                ConsoleEvent::Cleared => {
                    this.vcs_console.lines.clear();
                    this.vcs_console.has_lines.set(false);
                    cx.notify();
                }
                ConsoleEvent::NewScratch(text) => {
                    let selected = (&crate::file_type::PLAIN_TEXT, text.clone());
                    this.new_scratch_file_with(None, Some(selected), true, window, cx);
                }
            }),
            cx.subscribe_in(&view, window, |this, _, event: &CompareWithClipboard, window, cx| {
                this.editors.update(cx, |editors, cx| editors.compare_with_clipboard(event.0.clone(), window, cx));
            }),
        ];
        self.vcs_console.tab = Some(ConsoleTab { view, pinned: false, _events: events });
        self.vcs_tabs.add_console();
        cx.notify();
    }

    /// The console in front in the Git window.
    pub(super) fn shown_console(&self) -> Option<&Entity<ConsoleView>> {
        self.vcs_console.tab.as_ref().filter(|_| self.vcs_tabs.selected() == VcsTab::Console).map(|tab| &tab.view)
    }

    /// `ShowVcsConsoleTabAction.update`: there is something in it, and it isn't in view.
    pub(super) fn can_show_console(&self) -> bool {
        let is_open =
            self.floating.contains_key(VCS_TOOL_WINDOW) || self.tool_windows.iter().any(|tool| tool.id == VCS_TOOL_WINDOW && tool.visible);
        !self.vcs_console.lines.is_empty() && (self.shown_console().is_none() || !is_open)
    }

    /// `showConsoleTabAndScrollToTheEnd`.
    pub(crate) fn show_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vcs_console.tab.is_none() {
            self.add_console_tab(window, cx);
        }
        if let Some(tab) = &self.vcs_console.tab {
            let editor = tab.view.read(cx).editor().clone();
            editor.update(cx, |editor, cx| editor.show_console_end(cx));
        }
        self.select_vcs_tab(VcsTab::Console, cx);
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        self.activate(VCS_TOOL_WINDOW, window, cx);
    }
}

/// `VcsNotifier.addShowDetailsAction`: "Show details in console", if it has any.
pub(crate) fn offer_details(target: &(impl NotificationTarget + ?Sized), notification: &mut Notification, cx: &App) {
    let Some(project) = target.notifications(cx).filter(|project| project.console_has_lines.get()) else { return };
    let text = crate::main_menu::message("messages.VcsBundle", "notification.showDetailsInConsole", &[], cx);
    notification.actions.push(NotificationAction::simple(text, move |window, cx| {
        project.workbench.update(cx, |this, cx| this.show_console(window, cx)).ok();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_git_s_own_options() {
        let line = "07:20:01.123: [/\u{e9}] git -c a.b=c -c d=\"e fetch -c x=y";
        let found = folded_options(line);
        let texts: Vec<String> = found.iter().map(|(range, _)| line.chars().skip(range.start).take(range.len()).collect()).collect();
        assert_eq!(texts, ["-c a.b=c -c d=\"e", "-c x=y"]);
        assert!(folded_options("remote: git -c a=b").is_empty());
    }

    #[test]
    fn only_the_project_s_commands() {
        let is_of = |folder: &str| is_of_project(Path::new(folder), Path::new("/a/project"));
        assert!(is_of("/a/project") && is_of("/a/project/sub") && is_of("/a"));
        assert!(!is_of("/a/other") && !is_of("/a/project2"));
    }

    #[test]
    fn a_line_ends_in_its_last_color() {
        let parts = vec![(ConsoleKind::Error, "a ".to_owned()), (ConsoleKind::Terminal(2), "b".into())];
        let line = printed(ConsoleLine { folder: Path::new("/a").into(), parts });
        assert_eq!(line.iter().map(|(text, _)| text.as_str()).collect::<String>(), "a b\n");
        assert_eq!(line[2].1, line[1].1);
        assert_ne!(line[1].1, line[0].1);
    }
}
