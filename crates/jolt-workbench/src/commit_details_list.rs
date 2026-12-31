// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/CommitDetailsListPanel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsLogCommitSelectionListenerForDetails.kt

//! The details of the commits selected in the log or in a file's history (`CommitDetailsListPanel`):
//! a panel for each, one above the other.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use jolt_git::{Commit, CommitHash};
use jolt_protocol::{ReadGitCommits, ReadGitContainingBranches};
use jolt_ui::documentation_pane::OpenLink;
use jolt_ui::{ActiveTheme as _, FontMetrics};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_vcs_log::{LabelKey, LogRefs};

use crate::commit_details::{self, Details, DetailsRef, MessageText, RefsState, SHOW_HIDE_BRANCHES};
use crate::commit_links::{self, PrefixLinks};
use crate::commit_signatures::{SignatureLoader, Signatures};
use crate::commit_table::labels::RefColor;
use crate::git::Repository;
use crate::workers;

/// `VcsLogCommitSelectionListenerForDetails.MAX_COMMITS_TO_LOAD`: the most selected commits the
/// panel shows.
pub(crate) const MAX_COMMITS_TO_LOAD: usize = 50;

/// A link to a commit was followed (`CommitMessagePanel.navigate`), by its hash.
pub(crate) struct OpenCommit(pub(crate) String);

impl EventEmitter<OpenCommit> for CommitDetailsList {}

pub(crate) struct CommitDetailsList {
    project_root: MachinePathBuf,
    /// The panels shown, up to `MAX_COMMITS_TO_LOAD`, each one's references' state, and how many
    /// commits were selected.
    panels: Vec<Details>,
    refs_states: Vec<RefsState>,
    requested: usize,
    /// Whether they show without references and signatures ([`Self::show_only`]).
    is_plain: bool,
    pane: commit_details::Pane,
    /// The selected commits, whose details may still load.
    shown: Vec<String>,
    loading: Option<gpui::Task<()>>,
    /// Whether a change of the selection has left it empty (`onEmptySelection`), which turns the
    /// status from its first text to "No commits selected".
    selection_emptied: bool,
    signatures: SignatureLoader,
    /// The commits that hashes in messages stand for, as far as they are known, and the look-up of others.
    commits_by_hash: HashMap<String, String>,
    looks_up: Option<gpui::Task<()>>,
    scroll: ScrollHandle,
    scrollbar: Entity<jolt_ui::scrollbar::Scrollbar>,
}

fn git_details(commit: &Commit) -> jolt_git::CommitDetails {
    jolt_git::CommitDetails {
        committer: commit.committer.clone(),
        committer_email: commit.committer_email.clone(),
        commit_time: commit.commit_time,
        message: commit.message.clone(),
    }
}

impl CommitDetailsList {
    pub(crate) fn new(project_root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        let scroll = ScrollHandle::new();
        // `CommitLinksResolveListener`.
        cx.observe_global::<PrefixLinks>(|this, cx| this.update_messages(cx)).detach();
        Self {
            project_root,
            panels: Vec::new(),
            refs_states: Vec::new(),
            requested: 0,
            is_plain: false,
            pane: commit_details::Pane::ToolWindow,
            shown: Vec::new(),
            loading: None,
            selection_emptied: false,
            signatures: Default::default(),
            commits_by_hash: HashMap::new(),
            looks_up: None,
            scrollbar: jolt_ui::scrollbar::for_handle(&scroll, cx),
            scroll,
        }
    }

    /// Where it shows.
    pub(crate) fn set_pane(&mut self, pane: commit_details::Pane) {
        self.pane = pane;
    }

    /// `CommitDetailsListPanel.setCommits`: the messages, authors and hashes of commits, as a dialog shows them.
    pub(crate) fn show_only(&mut self, commits: &[Commit], cx: &mut Context<Self>) {
        (self.is_plain, self.pane) = (true, commit_details::Pane::Dialog);
        self.shown = commits.iter().map(|commit| commit.hash.clone()).collect();
        let details = |commit: &Commit| Details {
            message: self.message_text(&commit.hash, &commit.message, cx),
            hash: commit.hash.clone(),
            author: commit.author.clone(),
            author_email: commit.author_email.clone(),
            author_time: commit.author_time,
            git: git_details(commit),
            branches: Vec::new(),
            tags: Vec::new(),
            containing: None,
            containing_expanded: false,
            signature: None,
            containing_shown: false,
        };
        self.panels = commits.iter().map(details).collect();
        self.refs_states.resize_with(self.panels.len(), Default::default);
        cx.notify();
    }

    /// The details of the selected commits: of the first ones, by their `hashes`, of as many as are `selected`. They show within the
    /// same event if they can (as with `CommitDetailsGetter`'s cache); otherwise the panels empty (`setEmptySelection`) until all of
    /// them load. The worker has the commits for the folder `root`, which is in the repository.
    pub(crate) fn show(
        &mut self,
        mut hashes: Vec<CommitHash>,
        selected: usize,
        refs: &Arc<LogRefs>,
        repository: &Repository,
        root: &MachinePath,
        cx: &mut Context<Self>,
    ) {
        hashes.truncate(MAX_COMMITS_TO_LOAD);
        cx.notify();
        self.loading = None;
        if hashes.is_empty() {
            // `onEmptySelection`, for a selection change that left nothing selected.
            self.selection_emptied |= !self.shown.is_empty();
            self.shown.clear();
            self.panels.clear();
            self.requested = 0;
            return;
        }
        self.shown = hashes.iter().map(CommitHash::to_string).collect();
        self.requested = selected;
        self.signatures.stop();
        self.looks_up = None;
        let commits = workers::ask(root, |folder| ReadGitCommits { folder, hashes: hashes.clone() }, cx);
        let containing = workers::ask(root, |folder| ReadGitContainingBranches { folder, hashes: hashes.clone() }, cx);
        let loaded = Box::pin(futures::future::join(commits, containing));
        let (refs, repository) = (refs.clone(), repository.clone());
        self.loading = workers::then(loaded, self, cx, move |this, (commits, containing), cx| {
            let of_each = containing.unwrap_or_default();
            let containing = |commit: &Commit| {
                let place = hashes.iter().position(|hash| hash.to_string() == commit.hash);
                place.and_then(|place| of_each.get(place)).cloned().unwrap_or_default()
            };
            let commits = commits.unwrap_or_default().into_iter().map(|commit| (containing(&commit), commit)).collect();
            this.show_loaded(commits, &refs, &repository, cx);
            cx.notify();
        });
        if self.loading.is_some() {
            self.panels.clear();
        }
    }

    /// `VcsLogCommitSelectionListenerForDetails.onDetailsLoaded`: the panels kept from before keep
    /// their references' state (`rebuildPanel`), and the pane its scrolling.
    fn show_loaded(&mut self, commits: Vec<(Vec<String>, Commit)>, refs: &LogRefs, repository: &Repository, cx: &mut Context<Self>) {
        let named = |labels: Vec<LabelKey>| -> Vec<DetailsRef> {
            labels.into_iter().map(|label| DetailsRef { color: RefColor::of_label(&label), name: label.name }).collect()
        };
        let panels: Vec<Details> = commits
            .iter()
            .map(|(containing, commit)| Details {
                message: self.message_text(&commit.hash, &commit.message, cx),
                hash: commit.hash.clone(),
                author: commit.author.clone(),
                author_email: commit.author_email.clone(),
                author_time: commit.author_time,
                git: git_details(commit),
                branches: named(refs.branches_where(|hash| hash == commit.hash)),
                tags: named(refs.tags_on(&commit.hash)),
                containing: Some(containing.clone()),
                containing_expanded: false,
                signature: None,
                containing_shown: true,
            })
            .collect();
        self.refs_states.resize_with(panels.len(), Default::default);
        for (state, details) in self.refs_states.iter_mut().zip(&panels) {
            state.set_refs(&details.branches, &details.tags);
        }
        self.panels = panels;
        // `ExternalStatusesAsyncLoader.requestData`.
        let hashes = commits.iter().map(|(_, commit)| commit.hash.clone()).collect();
        let known = self.signatures.load(repository, hashes, Self::show_signatures, cx);
        self.show_signatures(known, cx);
        self.look_up_hashes(repository.clone(), cx);
    }

    fn message_text(&self, hash: &str, message: &str, cx: &App) -> MessageText {
        let links = if self.is_plain { Default::default() } else { PrefixLinks::of(hash, cx) };
        MessageText::new(message, &links, &self.commits_by_hash, &self.project_root, cx)
    }

    /// Finds the commits that the hashes in the messages stand for, which are links then (`doResolveHashes`).
    fn look_up_hashes(&mut self, repository: Repository, cx: &mut Context<Self>) {
        let hashes = self.panels.iter().flat_map(|panel| commit_links::hashes(&panel.git.message));
        let mut unknown: Vec<String> = hashes.filter(|hash| !self.commits_by_hash.contains_key(hash)).collect();
        unknown.sort_unstable();
        unknown.dedup();
        if unknown.is_empty() {
            return;
        }
        let found = cx.background_spawn(async move { repository.commits_by_hash(&unknown).await });
        self.looks_up = Some(cx.spawn(async move |this, cx| {
            let Ok(found) = found.await else { return };
            let show = |this: &mut Self, cx: &mut Context<Self>| {
                this.commits_by_hash.extend(found);
                this.update_messages(cx);
            };
            this.update(cx, show).ok();
        }));
    }

    fn update_messages(&mut self, cx: &mut Context<Self>) {
        let messages: Vec<MessageText> = self.panels.iter().map(|panel| self.message_text(&panel.hash, &panel.git.message, cx)).collect();
        for (panel, message) in self.panels.iter_mut().zip(messages) {
            panel.message = message;
        }
        cx.notify();
    }

    /// A link in a panel was clicked.
    fn follow_link(&mut self, panel: usize, link: &str, cx: &mut Context<Self>) {
        if link == SHOW_HIDE_BRANCHES {
            if let Some(panel) = self.panels.get_mut(panel) {
                panel.containing_expanded = !panel.containing_expanded;
            }
            cx.notify();
        } else if let Some(hash) = commit_links::target_commit(link) {
            cx.emit(OpenCommit(hash.to_owned()));
        } else {
            cx.open_url(link);
        }
    }

    fn show_signatures(&mut self, signatures: Signatures, cx: &mut Context<Self>) {
        for panel in &mut self.panels {
            if let Some(signature) = signatures.get(&panel.hash) {
                panel.signature = Some(signature.clone());
            }
        }
        cx.notify();
    }

    /// The panels in a scroll pane, wrapped to the pane's width less a shown scroll bar's; or the
    /// empty text with no commit selected.
    fn render_pane(&self, size: gpui::Size<Pixels>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // `CommitDetailsListPanel`'s `StatusText`, shown above the center while no commit is shown:
        // `vcs.log.commit.details.status` at first, and
        // `vcs.log.changes.details.no.commits.selected.status` once a selection change leaves
        // nothing selected (`VcsLogCommitSelectionListenerForDetails.onEmptySelection`).
        if self.panels.is_empty() {
            let owner = size.map(f32::from);
            let text = if self.selection_emptied { "No commits selected" } else { "Commit details" };
            let empty = self.shown.is_empty().then(|| jolt_ui::status_text::status_text(text.into(), owner, true, window, cx));
            return div().relative().size_full().children(empty).into_any_element();
        }
        // `CommitDetailsPanel`'s toolbar holds only internal actions and the statuses other than the signature, of which
        // there are none: with nothing in it, it takes no room.
        let width = f32::from(size.width);
        let (panel, height) = self.render_panels(width, window, cx);
        // The vertical bar shows while the panels overflow: an opaque one narrows the viewport,
        // and the view leaves an overlay one its width too (`OverlayScrollBarGapBorder`).
        let overflows = height > f32::from(size.height);
        let room = if overflows { f32::from(jolt_ui::scrollbar::THICKNESS) } else { 0. };
        let (panel, _) = if room > 0. { self.render_panels(width - room, window, cx) } else { (panel, height) };
        let content = div()
            .id("log-commit-details")
            .size_full()
            .overflow_y_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.scroll)
            .child(panel);
        jolt_ui::scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).size_full().into_any_element()
    }

    /// The panels in `width` (`VerticalFlowLayout` filling the width), each after the first below a
    /// `SeparatorComponent` (a line of `OnePixelDivider.background`), and, when more commits are
    /// selected than show, the overflow label (`showOverflowLabelIfNeeded`: the commit metadata's
    /// font, `SIDE_BORDER` from the left, below a line); and their height.
    fn render_panels(&self, width: f32, window: &Window, cx: &Context<Self>) -> (AnyElement, f32) {
        let divider = cx.theme().color_or("OnePixelDivider.background", 0x26282C);
        let line = || div().flex_none().w_full().h(px(1.)).bg(divider);
        let mut list = div().flex().flex_col().w(px(width));
        let mut height = 0.;
        for (index, (details, refs)) in self.panels.iter().zip(&self.refs_states).enumerate() {
            if index > 0 {
                list = list.child(line());
                height += 1.;
            }
            let view = cx.weak_entity();
            let open: OpenLink = std::rc::Rc::new(move |link, _, cx| {
                view.update(cx, |this, cx| this.follow_link(index, link, cx)).ok();
            });
            let (panel, panel_height) = commit_details::render(details, refs, width, self.pane, &self.scroll, &open, window, cx);
            list = list.child(panel);
            height += panel_height;
        }
        if self.requested > MAX_COMMITS_TO_LOAD {
            let theme = cx.theme();
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
            // VcsLogBundle `vcs.log.details.showing.selected.commits`.
            let text = format!("(showing {MAX_COMMITS_TO_LOAD} of {} selected commits)", self.requested);
            let label_height = metrics.height;
            list = list.child(line()).child(
                div().relative().flex_none().h(px(label_height as f32)).child(
                    div()
                        .absolute()
                        .left(px(commit_details::SIDE_BORDER))
                        .top(metrics.top_for_baseline(metrics.label_baseline(0, label_height)))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .text_color(theme.color_or("Label.foreground", 0xDFE1E5))
                        .child(text),
                ),
            );
            height += 1. + label_height as f32;
        }
        (list.into_any_element(), height)
    }
}

impl Render for CommitDetailsList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this: &mut Self, size, window, cx| this.render_pane(size, window, cx)))
    }
}
