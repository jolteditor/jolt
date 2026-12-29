// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/commit/CommitDetailsPanel.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/commit/ReferencesPanel.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/CommitPresentationUtil.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/data/ContainingBranchesGetter.kt (GraphTask)
// - plugins/git4idea/backend/src/log/GitRefManager.kt (GitLabelComparator)
// - platform/vcs-impl/src/com/intellij/util/ui/HtmlPanel.java

//! The log's commit details (`CommitDetailsPanel`): the message, the hash and the author, the
//! commit's branches and tags, and the branches that contain it, one under another.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use chrono::{Local, TimeZone as _};
use gpui::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled, Window, canvas, div, px,
};
use jolt_git::{CommitDetails as GitDetails, RefKind, Signature};
use jolt_settings::commit_message_inspections::{InspectionProfile, MessageInspection};
use jolt_ui::documentation_pane::OpenLink;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::selectable_text::{Selectable, SelectableKind};
use jolt_ui::wrapped_text::{self, ICON, Run, WrappedText};
use jolt_ui::{ActiveTheme as _, FontMetrics};

use crate::commit_links::{Link, links};
use crate::commit_signatures;
use crate::commit_table::labels::{RefColor, label_icon_width, paint_label_icon};

/// `CommitDetailsPanel.SIDE_BORDER`, `INTERNAL_BORDER` and `EXTERNAL_BORDER`.
pub(crate) const SIDE_BORDER: f32 = 14.;
const INTERNAL_BORDER: f32 = 10.;
const EXTERNAL_BORDER: f32 = 14.;
/// `ReferencesPanel.H_GAP`: between labels, and before the first (`FlowLayout`).
const H_GAP: f32 = 4.;
/// `JBLabel.setIconTextGap(2)` in `ReferencesPanel.createLabel`.
const ICON_TEXT_GAP: f32 = 2.;
/// The signature's icon (`GitIcons`).
const ICON_SIZE: f32 = 16.;
/// A text component's caret width, which its preferred width includes (`Caret.width`), and which
/// its text flows short of (`BasicTextUI.getVisibleEditorRect` takes the caret margin off).
pub(crate) const CARET_WIDTH: f32 = 1.;

/// The registry's `vcs.log.max.branches.shown` and `vcs.log.max.tags.shown`.
const MAX_REFERENCES: usize = 100;

/// A reference on the commit, as the details label it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailsRef {
    pub name: String,
    pub color: RefColor,
}

/// `CommitPresentationUtil.SHOW_HIDE_BRANCHES`: the link that shows all branches with a commit, or hides them.
pub(crate) const SHOW_HIDE_BRANCHES: &str = "show-hide-branches";

/// A commit's message as the panel shows it, in parts of one look each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageText(Vec<MessagePart>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct MessagePart {
    text: String,
    is_bold: bool,
    link: Option<SharedString>,
}

/// `CommitPresentationUtil`'s `ELLIPSIS`, `BIG_CUT_SIZE` and `EPSILON`.
const ELLIPSIS: &str = "...";
const BIG_CUT_SIZE: usize = 10;
const EPSILON: f64 = 1.5;
/// `VcsUtil.MAX_COMMIT_MESSAGE_LENGTH` and `MAX_COMMIT_MESSAGE_LINES`.
const MAX_MESSAGE_LENGTH: usize = 50000;
const MAX_MESSAGE_LINES: usize = 3000;

impl MessageText {
    /// `CommitPresentationUtil.formatCommitText`, for the project at `root`, whose commit messages may have a limit for their
    /// subjects. The subject has links in `prefixes`, and `commits` are those that hashes in the message stand for.
    pub(crate) fn new(message: &str, prefixes: &[Link], commits: &HashMap<String, String>, root: &Path, cx: &App) -> Self {
        let limit = InspectionProfile::read(root).of(MessageInspection::SubjectLimit);
        let truncated = trimmed_at(message).map(|end| {
            crate::main_menu::message("messages.VcsBundle", "text.commit.message.truncated.by.ide.name", &[&message[..end], "Jolt"], cx)
        });
        Self::of(truncated.as_deref().unwrap_or(message), prefixes, commits, limit.enabled.then_some(limit.right_margin))
    }

    fn of(message: &str, prefixes: &[Link], commits: &HashMap<String, String>, margin: Option<usize>) -> Self {
        let end = message.find("\n\n").filter(|end| *end > 0).unwrap_or(message.len());
        let (subject, description) = message.split_at(end);
        // A subject has no line breaks, or it isn't one.
        let mut shown = Self::default();
        if subject.contains('\n') {
            shown.add_text(message, false, commits);
            return shown;
        }
        let subject: Vec<char> = subject.chars().collect();
        let margin = margin.map(|margin| if margin < ELLIPSIS.len() { 5 } else { margin });
        let Some(margin) = margin.filter(|margin| subject.len() as f64 > *margin as f64 * EPSILON) else {
            shown.add_subject(&subject.iter().collect::<String>(), prefixes, commits);
            shown.add_text(description, false, commits);
            return shown;
        };
        // A subject much too long goes on in the text below it, from the last space before the limit.
        let last = margin - ELLIPSIS.len();
        let first = margin.saturating_sub(BIG_CUT_SIZE).max(BIG_CUT_SIZE);
        let cut = (first..=last).rev().find(|place| subject[*place] == ' ').unwrap_or(last);
        let (start, tail) = subject.split_at(cut);
        let (mut start, mut tail): (String, String) = (start.iter().collect(), tail.iter().collect());
        if start.chars().last().is_some_and(|last| jolt_diff::is_punctuation(last as u32)) {
            tail = tail.strip_prefix(' ').map(str::to_owned).unwrap_or(tail);
        } else {
            start += ELLIPSIS;
            tail.insert_str(0, ELLIPSIS);
        }
        shown.add_subject(&start, prefixes, commits);
        shown.add_text(&format!("\n\n{tail}{description}"), false, commits);
        shown
    }

    /// `formatSubjectWithPrefixLinks`.
    fn add_subject(&mut self, subject: &str, prefixes: &[Link], commits: &HashMap<String, String>) {
        let mut at = 0;
        for (range, link) in prefixes {
            if range.start < at || range.end > subject.len() {
                continue;
            }
            self.add_text(&subject[at..range.start], true, commits);
            self.0.push(MessagePart { text: subject[range.clone()].to_owned(), is_bold: true, link: Some(link.clone()) });
            at = range.end;
        }
        self.add_text(&subject[at..], true, commits);
    }

    /// `IssueLinkHtmlRenderer.formatTextWithLinks` with `replaceHashes`.
    fn add_text(&mut self, text: &str, is_bold: bool, commits: &HashMap<String, String>) {
        let mut at = 0;
        let mut add = |text: &str, link| {
            if !text.is_empty() {
                self.0.push(MessagePart { text: with_spaces(text), is_bold, link });
            }
        };
        for (range, link) in links(text, commits) {
            add(&text[at..range.start], None);
            add(&text[range.clone()], Some(link));
            at = range.end;
        }
        add(&text[at..], None);
    }
}

/// `VcsUtil.trimCommitMessageToSaneSize`: where a message ends that is too long.
fn trimmed_at(message: &str) -> Option<usize> {
    let line = message.match_indices('\n').nth(MAX_MESSAGE_LINES - 1).map(|(place, _)| place);
    if let Some(line) = line.filter(|line| *line < MAX_MESSAGE_LENGTH) {
        return Some(line);
    }
    message.char_indices().nth(MAX_MESSAGE_LENGTH + 50)?;
    message.char_indices().nth(MAX_MESSAGE_LENGTH).map(|(place, _)| place)
}

/// `escapeMultipleSpaces`: spaces in a row stay that many, and a tab is four.
fn with_spaces(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' if chars.peek() == Some(&' ') => result.push('\u{A0}'),
            '\t' => result.push_str("\u{A0}\u{A0}\u{A0}\u{A0}"),
            _ => result.push(c),
        }
    }
    result
}

/// What the panel shows of one commit.
#[derive(Clone, Debug)]
pub struct Details {
    pub hash: String,
    pub author: String,
    pub author_email: String,
    pub author_time: i64,
    pub git: GitDetails,
    pub message: MessageText,
    /// The branch references (`isBranch`: the head, local and remote branches) and the tags on
    /// the commit, each in the labels' order.
    pub branches: Vec<DetailsRef>,
    pub tags: Vec<DetailsRef>,
    /// The branches that contain the commit, while they are not known yet `None`.
    pub containing: Option<Vec<String>>,
    /// Whether they are listed below their number.
    pub containing_expanded: bool,
    /// What git found of its signature, once known.
    pub signature: Option<Signature>,
    /// Whether the containing branches show: hidden until they are set (`setBranches`), as the
    /// push dialog never does.
    pub containing_shown: bool,
}

/// `ReferencesPanel.setReferences` and `CommitDetailsPanel.setRefs`: which borders the reference
/// panels get, from what the panels showed before. A panel that is given the references it
/// already has does not update, so it keeps the visibility it had (a new panel is visible), and
/// `setRefs` picks the borders from those before `update` sets them from the new references.
#[derive(Clone, Debug)]
pub struct RefsState {
    branches: Vec<DetailsRef>,
    tags: Vec<DetailsRef>,
    branches_visible: bool,
    tags_visible: bool,
    /// The branches panel's bottom border, which a commit may leave as the last one set it.
    pub branches_bottom: f32,
}

impl Default for RefsState {
    fn default() -> Self {
        Self { branches: Vec::new(), tags: Vec::new(), branches_visible: true, tags_visible: true, branches_bottom: 0. }
    }
}

impl RefsState {
    pub fn set_refs(&mut self, branches: &[DetailsRef], tags: &[DetailsRef]) {
        if self.branches != branches {
            self.branches = branches.to_vec();
            self.branches_visible = !branches.is_empty();
        }
        if self.tags != tags {
            self.tags = tags.to_vec();
            self.tags_visible = !tags.is_empty();
        }
        if self.tags_visible {
            self.branches_bottom = 0.;
        } else if self.branches_visible {
            self.branches_bottom = INTERNAL_BORDER;
        }
        self.branches_visible = !branches.is_empty();
        self.tags_visible = !tags.is_empty();
    }
}

/// `GitLabelComparator`: the head, the current branch, main or master, origin's, other local
/// branches, remote branches and tags, then by name (`NaturalComparator`).
pub fn labels_cmp(a: &LabelKey, b: &LabelKey) -> Ordering {
    a.rank().cmp(&b.rank()).then_with(|| jolt_ui::strings::natural_compare(&a.name, &b.name))
}

/// `GitBranchLayoutComparator`: which reference of a head commit leads the graph's layout and
/// colors its branch: origin's master or main, remote branches, master or main, local branches,
/// tags, then `HEAD`; then by name.
pub fn layout_cmp(a: &LabelKey, b: &LabelKey) -> Ordering {
    a.layout_rank().cmp(&b.layout_rank()).then_with(|| jolt_ui::strings::natural_compare(&a.name, &b.name))
}

/// A reference as `GitLabelComparator` sees it.
pub struct LabelKey {
    pub name: String,
    pub kind: RefKind,
    pub head: bool,
    pub current: bool,
}

impl LabelKey {
    pub fn head() -> Self {
        Self { name: "HEAD".into(), kind: RefKind::LocalBranch, head: true, current: false }
    }

    pub fn color(&self) -> RefColor {
        match self.kind {
            _ if self.head => RefColor::Head,
            RefKind::LocalBranch => RefColor::LocalBranch,
            RefKind::RemoteBranch => RefColor::RemoteBranch,
            RefKind::Tag => RefColor::Tag,
        }
    }

    fn layout_rank(&self) -> usize {
        if self.head {
            return 6;
        }
        match self.kind {
            RefKind::RemoteBranch if self.name == "origin/master" || self.name == "origin/main" => 0,
            RefKind::RemoteBranch => 1,
            RefKind::LocalBranch if self.name == "master" || self.name == "main" => 2,
            RefKind::LocalBranch => 3,
            RefKind::Tag => 4,
        }
    }

    fn rank(&self) -> usize {
        if self.head {
            return 0;
        }
        match self.kind {
            RefKind::LocalBranch if self.current => 1,
            RefKind::LocalBranch if self.name == "master" || self.name == "main" => 2,
            RefKind::RemoteBranch if self.name == "origin/master" || self.name == "origin/main" => 3,
            RefKind::LocalBranch => 4,
            RefKind::RemoteBranch => 5,
            RefKind::Tag => 6,
        }
    }
}

/// `VcsUserUtil.isSamePerson`: the same name or the same email.
fn same_person(name: &str, email: &str, other_name: &str, other_email: &str) -> bool {
    name == other_name || (!email.is_empty() && email.eq_ignore_ascii_case(other_email))
}

/// `DateFormatUtil.formatDate` and `formatTime`.
fn date_and_time(time: i64) -> (String, String) {
    Local
        .timestamp_opt(time, 0)
        .single()
        .map(|moment| (moment.format("%d/%m/%Y").to_string(), moment.format(jolt_ui::date_format::TIME_FORMAT).to_string()))
        .unwrap_or_default()
}

/// Where the panel shows, whose background is that of the trees there (`getCommitDetailsBackground`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    ToolWindow,
    Editor,
    Dialog,
}

/// The panel for `details` in `width`, and its height. `scroll` is the pane it is in, and `open` follows its links.
pub fn render(
    details: &Details,
    refs: &RefsState,
    width: f32,
    pane: Pane,
    scroll: &gpui::ScrollHandle,
    open: &OpenLink,
    window: &Window,
    cx: &App,
) -> (AnyElement, f32) {
    render_in(details, refs, width, None, true, pane, scroll, open, window, cx)
}

/// The panel as a scroll pane shows it straight in its viewport (`ViewportLayout` stretches a
/// view shorter than the viewport to fill it): `viewport` tall at least, its rows sharing the
/// rest. Without `refs_set`, the references were never set (`setRefs`), so their panels stay
/// visible, empty.
#[allow(clippy::too_many_arguments)]
pub fn render_in(
    details: &Details,
    refs: &RefsState,
    width: f32,
    viewport: Option<f32>,
    refs_set: bool,
    pane: Pane,
    scroll: &gpui::ScrollHandle,
    open: &OpenLink,
    window: &Window,
    cx: &App,
) -> (AnyElement, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let foreground = theme.color_chain(&["EditorPane.foreground", "Label.foreground"], 0xD1D3D9);
    let link = theme.color_or("Link.activeForeground", 0x71A1FE);
    let gray = jolt_ui::color_util::gray();
    let background = match pane {
        Pane::ToolWindow => theme.color_or("ToolWindow.background", 0x191A1C),
        Pane::Editor | Pane::Dialog => jolt_ui::current_theme::tree::background(theme),
    };
    // `FontUtil.getCommitMessageFont`, the editor's, and `getCommitMetadataFont`, the label's;
    // Swing's text views lay them out with integer metrics.
    let editor_family = theme.editor_font().family;
    let editor_size = theme.editor_font_size;
    let message_font = jolt_ui::fonts::ui_font(&editor_family);
    let message_bold = gpui::Font { weight: gpui::FontWeight::BOLD, ..message_font.clone() };
    let label_font = jolt_ui::fonts::ui_font(&theme.ui_font_family);

    let (message_runs, message_links): (Vec<Run>, Vec<_>) = (details.message.0.iter())
        .map(|part| {
            let font = if part.is_bold { &message_bold } else { &message_font };
            let color = if part.link.is_some() { link } else { foreground };
            (Run::new(part.text.clone(), font.clone(), color), part.link.clone())
        })
        .unzip();

    // `formatCommitHashAndAuthor`: the short hash, the author with a link to the email, the date
    // and the time, and the committer on a gray line when another person committed it or later.
    let (date, time) = date_and_time(details.author_time);
    let short_hash: String = details.hash.chars().take(8).collect();
    let mut author_runs = vec![Run::new(format!("{short_hash} {} ", details.author), label_font.clone(), foreground)];
    // `getEmailLink`, by the run's place.
    let mut emails: HashMap<usize, SharedString> = HashMap::new();
    let mut add_email = |runs: &mut Vec<Run>, email: &str| {
        emails.insert(runs.len(), format!("mailto:{email}").into());
        runs.push(Run::new(format!("<{email}>"), label_font.clone(), link));
    };
    if !details.author_email.is_empty() {
        add_email(&mut author_runs, &details.author_email);
    }
    author_runs.push(Run::new(format!(" on {date} at {time}"), label_font.clone(), foreground));
    let git = &details.git;
    let committed_at = (git.commit_time != details.author_time).then(|| date_and_time(git.commit_time));
    if !same_person(&details.author, &details.author_email, &git.committer, &git.committer_email) {
        author_runs.push(Run::new(format!("\ncommitted by {}", git.committer), label_font.clone(), gray));
        if !git.committer_email.is_empty() {
            author_runs.push(Run::new(" ", label_font.clone(), gray));
            add_email(&mut author_runs, &git.committer_email);
        }
        if let Some((date, time)) = committed_at {
            author_runs.push(Run::new(format!(" on {date} at {time}"), label_font.clone(), gray));
        }
    } else if let Some((date, time)) = committed_at {
        author_runs.push(Run::new(format!("\ncommitted on {date} at {time}"), label_font.clone(), gray));
    }
    // `HashAndAuthorPanel.getBody`: its icon and what it is, in the color of context help.
    if let Some(signature) = &details.signature {
        let color = theme.color_or("Label.infoForeground", 0x808080);
        let text = format!(" \u{A0}{}", commit_signatures::text(signature, cx));
        author_runs.push(Run::new("\u{A0}\u{A0}\u{A0} ", label_font.clone(), color));
        author_runs.push(Run { icon: Some(ICON_SIZE), ..Run::new(ICON, label_font.clone(), color) });
        author_runs.push(Run::new(text, label_font.clone(), color));
    }

    let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
    let label_height = metrics.height as f32;
    // The message and the hash and author are `HtmlPanel`s: their text flows in the width less
    // their left border and the caret's margin.
    let message_width = (width - SIDE_BORDER - CARET_WIDTH).max(0.);
    let message_lines = wrapped_text::layout(&message_runs, message_width, editor_size, true, window, cx);
    let author_lines = wrapped_text::layout(&author_runs, message_width, size, true, window, cx);

    let selectable_as = |part: &str, kind: SelectableKind| {
        let id = gpui::SharedString::from(format!("commit-{}-{part}", details.hash));
        Selectable { scroll: Some(scroll.clone()), ..Selectable::new(id, kind) }
    };
    let selectable = |part: &str| selectable_as(part, SelectableKind::EditorPane);

    // The panel's rows, each with its preferred height (a MigLayout column, `flowY`).
    let mut rows: Vec<(AnyElement, f32)> = Vec::new();

    // `CommitMessagePanel`: (14, 14, 10, 0).
    let message_height = wrapped_text::height(&message_lines);
    rows.push((
        div()
            .pt(px(EXTERNAL_BORDER))
            .pl(px(SIDE_BORDER))
            .pb(px(INTERNAL_BORDER))
            .child(
                WrappedText::new(message_runs, message_width, editor_size)
                    .laid_out(message_lines)
                    .links(message_links, open.clone())
                    .selectable(selectable("message")),
            )
            .into_any_element(),
        EXTERNAL_BORDER + message_height + INTERNAL_BORDER,
    ));

    // The metadata panel: (10, 14, 10, 0), the root's color left of the hash with several roots.
    let author_height = wrapped_text::height(&author_lines);
    let author_links = (0..author_runs.len()).map(|run| emails.remove(&run)).collect();
    let signature_icons: Vec<_> = wrapped_text::icon_places(&author_runs, &author_lines, size)
        .into_iter()
        .zip(&details.signature)
        .map(|((_, x, y), signature)| {
            let icon = jolt_ui::icon(commit_signatures::icon(signature)).size(px(ICON_SIZE));
            let id = gpui::SharedString::from(format!("commit-signature-{}", details.hash));
            let place =
                div().id(id.clone()).absolute().left(px(SIDE_BORDER + x)).top(px(INTERNAL_BORDER + y)).size(px(ICON_SIZE)).child(icon);
            let description: gpui::SharedString = commit_signatures::description(signature, cx).into();
            HelpTooltip::by_place(move |_, _| Some(description.clone())).wrap(place, id)
        })
        .collect();
    rows.push((
        div()
            .relative()
            .pt(px(INTERNAL_BORDER))
            .pl(px(SIDE_BORDER))
            .pb(px(INTERNAL_BORDER))
            .child(
                WrappedText::new(author_runs, message_width, size)
                    .laid_out(author_lines)
                    .links(author_links, open.clone())
                    .selectable(selectable("author")),
            )
            .children(signature_icons)
            .into_any_element(),
        INTERNAL_BORDER + author_height + INTERNAL_BORDER,
    ));

    // `ReferencesPanel.createIcon`: the tags are filled with the panel's own background, although it isn't opaque.
    let tag_fill = theme.color_or("Panel.background", 0x191A1C);
    // The reference panels (`ReferencesPanel`): labels in a wrapping flow.
    let flow = |kind: &str, references: &[DetailsRef], bottom: f32| -> (AnyElement, f32) {
        let left = SIDE_BORDER - H_GAP;
        let room = width - left;
        let mut x = H_GAP;
        let mut rows = 1;
        let mut placed = Vec::new();
        for (icons, text) in reference_labels(references) {
            let colors: Vec<Hsla> = icons.iter().map(|color| color.color(theme)).collect();
            let icon_width = if colors.is_empty() { 0. } else { label_icon_width(label_height, colors.len()).ceil() + ICON_TEXT_GAP };
            // The labels are copyable (`JBLabel.setCopyable`): their text is a text component,
            // whose preferred width keeps a pixel for the caret.
            let text_width = f32::from(jolt_ui::text_metrics::java_string_width(&text, &label_font, size, window)) + CARET_WIDTH;
            let label_width = icon_width + text_width;
            if x > H_GAP && x + label_width > room {
                x = H_GAP;
                rows += 1;
            }
            placed.push((x, (rows - 1) as f32 * label_height, colors, text, icon_width));
            x += label_width + H_GAP;
        }
        let label_font = label_font.clone();
        let mut panel = div().relative().ml(px(left)).h(px(rows as f32 * label_height));
        for (x, y, colors, text, icon_width) in placed {
            if !colors.is_empty() {
                let icon_size = label_height;
                panel = panel.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| paint_label_icon(bounds.origin, icon_size, &colors, tag_fill, window, cx),
                    )
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(icon_width - ICON_TEXT_GAP))
                    .h(px(label_height)),
                );
            }
            // A text of its own each, so that one name is selected at a time.
            let label = selectable_as(&format!("{kind}-{text}"), SelectableKind::Label);
            let text = WrappedText::new(vec![Run::new(text, label_font.clone(), foreground)], f32::MAX, size);
            panel = panel.child(div().absolute().left(px(x + icon_width)).top(px(y)).child(text.selectable(label)));
        }
        let element = div().pb(px(bottom)).child(panel).into_any_element();
        (element, rows as f32 * label_height + bottom)
    };
    if !refs_set {
        // Two empty reference panels, branches and tags.
        rows.push((div().into_any_element(), 0.));
        rows.push((div().into_any_element(), 0.));
    }
    if !details.branches.is_empty() {
        rows.push(flow("branch", &details.branches, refs.branches_bottom));
    }
    if !details.tags.is_empty() {
        rows.push(flow("tag", &details.tags, INTERNAL_BORDER));
    }

    if details.containing_shown {
        let texts = [selectable("containing"), selectable("containing-branches")];
        rows.push(containing_row(details, width, &label_font, (foreground, link), texts, open, window, cx));
    }
    layout_rows(rows, width, background, viewport)
}

/// `CommitDetailsPanel`'s column: each row at least `INFO_PANEL_MIN_HEIGHT` tall, and the room a
/// taller viewport leaves shared among them (every row grows and pushes), each row's share the
/// rounded running total's step.
fn layout_rows(rows: Vec<(AnyElement, f32)>, width: f32, background: Hsla, viewport: Option<f32>) -> (AnyElement, f32) {
    const INFO_PANEL_MIN_HEIGHT: f32 = 17.;
    let heights: Vec<f32> = rows.iter().map(|(_, height)| height.max(INFO_PANEL_MIN_HEIGHT)).collect();
    let preferred: f32 = heights.iter().sum();
    let extra = viewport.map_or(0., |viewport| (viewport - preferred).max(0.));
    let count = rows.len().max(1) as f32;
    // Cut off beside a scroll bar over the panel, which leaves it its room (`OverlayScrollBarGapBorder`).
    let mut panel = div().relative().w(px(width)).overflow_hidden().bg(background).flex().flex_col();
    let mut total = 0.;
    for (index, ((element, _), height)) in rows.into_iter().zip(heights).enumerate() {
        let share = (extra * (index + 1) as f32 / count).round() - (extra * index as f32 / count).round();
        panel = panel.child(div().flex_none().h(px(height + share)).child(element));
        total += height + share;
    }
    (panel.into_any_element(), total)
}

/// `ContainingBranchesPanel`: (0, 14, 14, 0), a line (`getBranchesLinkText`), and all the branches below it once the link in it is
/// clicked, a line each.
#[allow(clippy::too_many_arguments)]
fn containing_row(
    details: &Details,
    width: f32,
    label_font: &gpui::Font,
    (foreground, link): (Hsla, Hsla),
    [text_selectable, branches_selectable]: [Selectable; 2],
    open: &OpenLink,
    window: &Window,
    cx: &App,
) -> (AnyElement, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let measure = |text: &str| f32::from(jolt_ui::text_metrics::java_string_width(text, label_font, size, window));
    let branches = details.containing.as_deref().unwrap_or_default();
    let is_expanded = details.containing_expanded && !branches.is_empty();
    let (text, link_text) = if is_expanded {
        // VcsLogBundle `vcs.log.details.in.branches.hide`.
        (branches_head(branches.len()).0, Some("Hide".to_owned()))
    } else {
        branches_text(details.containing.as_deref(), width - SIDE_BORDER, &measure)
    };
    let mut runs = vec![Run::new(text, label_font.clone(), foreground)];
    runs.extend(link_text.map(|text| Run::new(text, label_font.clone(), link)));
    // Folded it is one line (`nobr`).
    let room = if is_expanded { (width - SIDE_BORDER - CARET_WIDTH).max(0.) } else { f32::MAX };
    let lines = wrapped_text::layout(&runs, room, size, true, window, cx);
    let mut height = wrapped_text::height(&lines);
    let text = WrappedText::new(runs, room, size)
        .laid_out(lines)
        .links(vec![None, Some(SHOW_HIDE_BRANCHES.into())], open.clone())
        .selectable(text_selectable);
    let all_branches = is_expanded.then(|| {
        // The `JBTextArea`.
        let foreground = theme.color_chain(&["TextArea.foreground", "Label.foreground"], 0xDFE1E5);
        let runs = vec![Run::new(branches.join("\n"), label_font.clone(), foreground)];
        let lines = wrapped_text::layout(&runs, f32::MAX, size, false, window, cx);
        height += wrapped_text::height(&lines);
        WrappedText::new(runs, f32::MAX, size).laid_out(lines).selectable(branches_selectable)
    });
    let element = div().pl(px(SIDE_BORDER)).pb(px(EXTERNAL_BORDER)).overflow_hidden().child(text).children(all_branches).into_any_element();
    (element, height + EXTERNAL_BORDER)
}

/// VcsLogBundle `vcs.log.details.in.branches` and a space: its plural choice starts with a space, so the head has two after "In",
/// which the width rule counts (the second text) and the HTML shows as one.
fn branches_head(count: usize) -> (String, String) {
    match count {
        1 => ("In 1 branch: ".to_owned(), "In 1 branch: ".to_owned()),
        _ => (format!("In {count} branches: "), format!("In  {count} branches: ")),
    }
}

/// `CommitPresentationUtil.getBranchesLinkText`, collapsed: loading, none, or as many of the
/// branches as fit in `available` before an ellipsis and the "Show all" link, the last of them cut.
/// Returns the text and the link, if any.
fn branches_text(branches: Option<&[String]>, available: f32, measure: &dyn Fn(&str) -> f32) -> (String, Option<String>) {
    let branches = match branches {
        None => return ("In branches: loading\u{2026}".into(), None),
        Some([]) => return ("Not in any branch".into(), None),
        Some(branches) => branches,
    };
    let count = branches.len();
    let (head, measured_head) = branches_head(count);
    let show_all = "Show all".to_string();
    let tail = format!("\u{2026} {show_all}");
    let head_and_tail = measure(&measured_head) + measure(&tail);
    if available <= head_and_tail {
        return (format!("{head}\u{2026} "), Some(show_all));
    }
    let mut available = available - head_and_tail;
    let mut text = head;
    for (index, branch) in branches.iter().enumerate() {
        let branch = if index + 1 < count { format!("{branch}, ") } else { branch.clone() };
        let width = measure(&branch);
        if width < available {
            text.push_str(&branch);
            available -= width;
        } else {
            let mut shortened = String::new();
            for ch in branch.chars() {
                if measure(&format!("{shortened}{ch}")) >= available {
                    break;
                }
                shortened.push(ch);
            }
            text.push_str(&shortened);
            text.push_str("\u{2026} ");
            return (text, Some(show_all));
        }
    }
    (text, None)
}

/// `ContainerUtil.groupBy(references, VcsRef::getType)`: the references by type, in the order the
/// types first appear.
/// The labels of `ReferencesPanel.update`, each with the colors of its icon.
fn reference_labels(references: &[DetailsRef]) -> Vec<(Vec<RefColor>, String)> {
    let shown = references.len().min(MAX_REFERENCES);
    let mut labels = Vec::new();
    for (color, group) in group_by_color(&references[..shown]) {
        for (index, reference) in group.iter().enumerate() {
            let text = if index + 1 < group.len() { format!("{},", reference.name) } else { reference.name.clone() };
            // `createIcon`: the group's first label has the type's icon, doubled for a group of several.
            let icons = if index > 0 { 0 } else { group.len().min(2) };
            labels.push((vec![color; icons], text));
        }
    }
    // `createRestLabel`, with VcsLogBundle's `vcs.log.details.references.more.label`.
    if references.len() > shown {
        labels.push((Vec::new(), format!("... {} more", references.len() - shown)));
    }
    labels
}

fn group_by_color(references: &[DetailsRef]) -> Vec<(RefColor, Vec<DetailsRef>)> {
    let mut groups: Vec<(RefColor, Vec<DetailsRef>)> = Vec::new();
    for reference in references {
        match groups.iter_mut().find(|(color, _)| *color == reference.color) {
            Some((_, group)) => group.push(reference.clone()),
            None => groups.push((reference.color, vec![reference.clone()])),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn references(color: RefColor, count: usize) -> Vec<DetailsRef> {
        (1..=count).map(|number| DetailsRef { name: format!("name{number}"), color }).collect()
    }

    #[test]
    fn a_long_subject_goes_on_below() {
        let text = |message: &str, margin| {
            let MessageText(parts) = MessageText::of(message, &[], &HashMap::new(), margin);
            let (bold, rest): (Vec<_>, Vec<_>) = parts.into_iter().partition(|part| part.is_bold);
            let text = |parts: Vec<MessagePart>| parts.into_iter().map(|part| part.text).collect::<String>();
            (text(bold), text(rest))
        };
        let pair = |bold: &str, rest: &str| (bold.to_owned(), rest.to_owned());
        assert_eq!(text("A subject\n\nAnd more\nof it", Some(72)), pair("A subject", "\n\nAnd more\nof it"));
        assert_eq!(text("No subject\nas it goes on\n\nAnd more", Some(72)), pair("", "No subject\nas it goes on\n\nAnd more"));
        // The limit is one and a half times the margin.
        let words = "word ".repeat(9);
        let words = words.trim_end();
        assert_eq!(text(&words[..30], Some(20)).0, "word word word word word word\u{20}");
        assert_eq!(text(words, Some(20)), pair("word word word...", "\n\n... word word word word word word"));
        assert_eq!(text(&format!("{words}\n\nMore"), None), pair(words, "\n\nMore"));
        // After a comma there is no mark, and without a space it is cut anywhere.
        let subject = "one, two, three, four, five, six, seven";
        assert_eq!(text(subject, Some(20)), pair("one, two, three,", "\n\nfour, five, six, seven"));
        assert_eq!(text(&"x".repeat(40), Some(20)).0, format!("{}...", "x".repeat(17)));
        assert_eq!(text("a\tb  c   d", None).0, "a\u{A0}\u{A0}\u{A0}\u{A0}b\u{A0} c\u{A0}\u{A0} d");
    }

    #[test]
    fn links_are_parts_of_their_own() {
        let commits = HashMap::from([("abcdef1".to_owned(), "abcdef1234".to_owned())]);
        let prefixes = [(0..6, SharedString::from("a commit"))];
        let shown = MessageText::of("fixup! of abcdef1\n\nSee  www.example.com.", &prefixes, &commits, None);
        let parts: Vec<_> = shown.0.iter().map(|part| (part.text.as_str(), part.is_bold, part.link.as_deref())).collect();
        let expected = [
            ("fixup!", true, Some("a commit")),
            (" of ", true, None),
            ("abcdef1", true, Some("go-to-hash:abcdef1234")),
            ("\n\nSee\u{A0} ", false, None),
            ("www.example.com", false, Some("http://www.example.com")),
            (".", false, None),
        ];
        assert_eq!(parts, expected);
        // Where the subject is cut before its prefix ends, that is no link.
        let shown = MessageText::of("fixup! aaaaaaaa bbbbbbbb", &[(0..30, "a commit".into())], &commits, None);
        assert_eq!(shown.0.len(), 1);
    }

    #[test]
    fn a_huge_message_is_cut() {
        assert_eq!(trimmed_at(&"line\n".repeat(3000)), Some(3000 * 5 - 1));
        assert_eq!(trimmed_at(&"line\n".repeat(2999)), None);
        assert_eq!(trimmed_at(&"x".repeat(50050)), None);
        assert_eq!(trimmed_at(&"x".repeat(50051)), Some(50000));
    }

    #[test]
    fn a_group_has_one_icon_and_commas() {
        let mut names = references(RefColor::LocalBranch, 2);
        names.extend(references(RefColor::RemoteBranch, 1));
        let labels = reference_labels(&names);
        let (local, remote) = (RefColor::LocalBranch, RefColor::RemoteBranch);
        let expected = [(vec![local; 2], "name1,"), (Vec::new(), "name2"), (vec![remote], "name1")];
        assert_eq!(labels, expected.map(|(icons, text)| (icons, text.to_string())));
    }

    #[test]
    fn the_names_after_the_first_hundred_are_counted() {
        assert_eq!(reference_labels(&references(RefColor::Tag, 100)).len(), 100);
        let labels = reference_labels(&references(RefColor::Tag, 103));
        assert_eq!(labels.len(), 101);
        assert_eq!(labels[99].1, "name100");
        assert_eq!(labels[100], (Vec::new(), "... 3 more".to_string()));
    }
}
