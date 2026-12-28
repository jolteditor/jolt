// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/GraphCommitCellRenderer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogNewUiCellWrapper.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogStringCellRenderer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogIconCellRenderer.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/VcsCommitExternalStatusProvider.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/column/VcsLogDefaultColumn.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/frame/CommitPresentationUtil.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/highlighters/MergeCommitsHighlighter.java

//! The cells of the commits table: what each column shows of a commit, and how it is drawn.

use std::borrow::Cow;
use std::ops::Range;

use chrono::Local;
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, App, FontWeight, Hsla, IntoElement as _, ParentElement as _, SharedString, Styled as _, canvas, div, px};
use jolt_git::{Commit, Signature};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::current_theme::tree;
use jolt_ui::date_format::pretty_date;
use jolt_ui::{ActiveTheme as _, FontMetrics};

use super::graph_painter::{GraphMetrics, element_width, paint_graph_row};
use super::labels::{Labels, RIGHT_PADDING};
use crate::log_graph::Row as GraphRow;

/// `VcsLogGraphTable`'s row height (`GraphCommitCellRenderer.calculateHeight`). The labels, 3 pixels taller than the text, never
/// need more.
pub(crate) fn row_height(cx: &App) -> f32 {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    let padding = theme.int("VersionControl.Log.Commit.verticalPadding", 7);
    (metrics.height + padding).max(theme.int("VersionControl.Log.Commit.rowHeight", 26)) as f32
}

/// The text inset of a cell: `SimpleColoredComponent`'s 1 pixel border and 2 pixel ipad.
const CELL_INSET: f32 = 3.;
const TEXT_IPAD: f32 = 2.;

/// What `SimpleColoredComponent.getPreferredSize` adds to the commits' text: its ipad and its border at both sides, though the
/// graph's padding places the text.
pub(crate) const COLORED_BORDERS: f32 = 2. * (jolt_ui::colored_text::IPAD_LEFT + jolt_ui::colored_text::TEXT_BORDER);

/// `VcsLogUiUtil.getHorizontalTextPadding`: those on both sides.
pub(crate) const CELL_PADDING: f32 = 6.;

/// `VcsLogIconCellRenderer.PADDING`, left and right of an icon alone in its cell, and the width of such a column with it
/// (`getPreferredWidth`).
const ICON_PADDING: (f32, f32) = (7., 13.);
pub(crate) const ICON_COLUMN_WIDTH: f32 = ICON_PADDING.0 + jolt_ui::colored_text::ICON_SIZE + ICON_PADDING.1;

/// `VcsLogNewUiCellWrapper.INSETS`: the selection's inset from the row's outer sides.
pub(crate) const SELECTION_INSET: f32 = 4.;

/// `VcsLogNewUiCellWrapper.additionalGap`: the room the New UI adds to the outer columns.
pub(crate) const ADDITIONAL_GAP: f32 = 8.;

/// The table's columns after its root column (`VcsLogDefaultColumn`): the commit with the graph, its author, its hash and its
/// date; and git's own (`GitCommitSignatureStatusProvider`), whether its signature is good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LogColumn {
    Commit,
    Author,
    Hash,
    Date,
    Signature,
}

impl LogColumn {
    /// `VcsLogDefaultColumn.id`.
    pub(crate) fn id(self) -> &'static str {
        match self {
            LogColumn::Commit => "Default.Subject",
            LogColumn::Author => "Default.Author",
            LogColumn::Hash => "Default.Hash",
            LogColumn::Date => "Default.Date",
            LogColumn::Signature => "Git.CommitSignature",
        }
    }

    /// `VcsLogColumnManager.defaultColumns`, without the root column, and git's.
    pub(crate) const ALL: [Self; 5] = [LogColumn::Commit, LogColumn::Author, LogColumn::Date, LogColumn::Hash, LogColumn::Signature];

    pub(crate) fn by_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.id() == id)
    }

    /// `isDynamic`: sized from its data, and resizable to a stored width.
    pub(crate) fn is_dynamic(self) -> bool {
        self != LogColumn::Commit
    }

    pub(crate) fn is_resizable(self) -> bool {
        self != LogColumn::Signature
    }

    /// `VcsLogCellRenderer.PreferredWidth.Fixed`: its width doesn't come from the rows. It is worked out with each layout, as a gap
    /// comes with the column's place.
    pub(crate) fn has_fixed_width(self) -> bool {
        matches!(self, Self::Hash | Self::Signature)
    }
}

/// `VcsCommitMetadata`'s time the Date column shows, the commit's own with `PREFER_COMMIT_DATE`.
pub(crate) fn shown_time(commit: &Commit, prefer_commit_date: bool) -> i64 {
    if prefer_commit_date { commit.commit_time } else { commit.author_time }
}

/// `RealCommitRendererComponent.appendText`: a commit's subject as its cell shows it.
pub(crate) fn shown_subject(commit: &Commit) -> Cow<'_, str> {
    let subject = commit.subject.trim_matches(|c| c <= ' ');
    if subject.contains('\t') { subject.replace('\t', " ").into() } else { subject.into() }
}

/// The parts of a commit's subject, of which `links` are drawn as such (`IssueLinkRenderer.getLinkAttributes`), in a selected row
/// with its text's colour (`TableCellState.modifyAttributes`).
fn subject_fragments(data: &CellData, color: Hsla, cx: &App) -> Vec<Fragment> {
    let (subject, links, is_bold) = (shown_subject(&data.commit), &data.subject_links, data.is_bold);
    let link_color = match data.is_selected {
        true => color,
        false => Hsla { a: color.a, ..cx.theme().color_or("Link.activeForeground", 0x71A1FE) },
    };
    let fragment = |range: Range<usize>, is_link: bool| {
        let (text, color) = (subject[range].to_owned(), if is_link { link_color } else { color });
        if is_bold { Fragment::bold(text, color) } else { Fragment::new(text, color) }.underline(is_link)
    };
    let mut fragments = Vec::new();
    let mut at = 0;
    for link in links {
        fragments.push(fragment(at..link.start, false));
        fragments.push(fragment(link.clone(), true));
        at = link.end;
    }
    fragments.push(fragment(at..subject.len(), false));
    fragments.retain(|fragment| !fragment.text.is_empty());
    fragments
}

/// A cell's content, as `CommitTable::cell_data` takes it.
#[derive(Clone)]
pub(crate) struct CellData {
    pub(crate) view: usize,
    pub(crate) count: usize,
    pub(crate) column: LogColumn,
    pub(crate) commit: Commit,
    pub(crate) graph: Option<GraphRow>,
    pub(crate) graph_selected: (bool, Vec<bool>),
    pub(crate) graph_width: f32,
    pub(crate) is_head: bool,
    pub(crate) row_background: Hsla,
    pub(crate) is_bold: bool,
    pub(crate) is_selected: bool,
    /// A merge commit, unless its row is selected.
    pub(crate) is_gray: bool,
    /// What the text filter matches in the subject, and the links there.
    pub(crate) subject_matches: Vec<Range<usize>>,
    pub(crate) subject_links: Vec<Range<usize>>,
    pub(crate) labels: Labels,
    pub(crate) labels_on_the_left: bool,
    pub(crate) prefer_commit_date: bool,
    pub(crate) signature: Option<Signature>,
}

/// `CommitTable::render_cell` for a cell's data.
pub(crate) fn render_cell_data(data: &CellData, width: f32, cx: &App) -> AnyElement {
    {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let baseline = metrics.colored_component_baseline(row_height(cx) as i32);
        let foreground = tree::foreground(theme);
        let merge_foreground = theme.color_or("VersionControl.Log.Commit.unmatchedForeground", 0x606060);
        let saturation = theme.float("VersionControl.Log.Graph.saturation", 0.4).clamp(0., 1.);
        let brightness = theme.float("VersionControl.Log.Graph.brightness", 0.65).clamp(0., 1.);
        let now = Local::now();
        let (view, count, commit) = (data.view, data.count, &data.commit);
        let graph = data.graph.clone();
        let graph_selected = data.graph_selected.clone();
        // `SimpleGraphCellPainter.MARK_COLOR`: `JBColor.BLACK`, the label's foreground in dark themes.
        let mark = if theme.is_dark() { theme.color_or("Label.foreground", 0xBBBBBB) } else { gpui::black() };
        let (graph_width, is_head, row_background, is_bold) = (data.graph_width, data.is_head, data.row_background, data.is_bold);
        let labels_width = data.labels.width();
        let labels_before_text = data.labels_on_the_left && labels_width > 0.;
        let text_x = graph_width + if labels_before_text { labels_width + RIGHT_PADDING } else { 0. };
        let row_foreground = if data.is_gray { merge_foreground } else { foreground };
        let has_plain_subject = data.subject_matches.is_empty() && data.subject_links.is_empty();

        let left_pad = if view == 0 { ADDITIONAL_GAP } else { 0. };
        let right_pad = if view + 1 == count { ADDITIONAL_GAP } else { 0. };
        let text = |value: SharedString| {
            div()
                .absolute()
                .left(px(CELL_INSET))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(row_foreground)
                .when(is_bold, |text| text.font_weight(FontWeight::SEMIBOLD))
                .child(value)
                .into_any_element()
        };
        // The renderer between the gaps (`createWrappablePanel`'s `BorderLayout`).
        let width = (width - left_pad - right_pad).max(0.);
        let inner = div().absolute().top_0().bottom_0().left(px(left_pad)).w(px(width)).overflow_hidden();
        // `SimpleColoredComponent.doPaintText`: no text that would start in the padding at the right.
        let has_subject = text_x < width - TEXT_IPAD;
        match data.column {
            // `GraphCommitCellRenderer`: the graph, the subject after it, the labels at
            // the end or between the two.
            LogColumn::Commit => inner
                .children(has_subject.then(|| {
                    match has_plain_subject {
                        // `SpeedSearchUtil.applySpeedSearchHighlighting` with the text
                        // filter's matches (`vcs.log.filter.text.highlight.matches`).
                        false => {
                            let fragments = subject_fragments(data, row_foreground, cx);
                            let cell = ColoredCell::new(row_height(cx)).ipad(0., 0.).append_all(fragments);
                            div()
                                .absolute()
                                .left(px(text_x - jolt_ui::colored_text::TEXT_BORDER))
                                .right_0()
                                .top_0()
                                .bottom_0()
                                .overflow_hidden()
                                .child(cell.highlight_matches(usize::MAX, &data.subject_matches))
                                .into_any_element()
                        }
                        true => div()
                            .absolute()
                            .left(px(text_x))
                            .right_0()
                            .top(metrics.top_for_baseline(baseline))
                            .line_height(metrics.line_height())
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_color(row_foreground)
                            .when(is_bold, |subject| subject.font_weight(FontWeight::SEMIBOLD))
                            .child(shown_subject(commit).into_owned())
                            .into_any_element(),
                    }
                }))
                .children({
                    let x = if labels_before_text { graph_width } else { graph_width.max(width - labels_width) };
                    data.labels.render(x, row_background, cx)
                })
                // Over the text and the labels, whose room it can reach into.
                .children(graph.clone().map(|graph| {
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            let m = GraphMetrics::new(window.scale_factor(), row_height(cx));
                            paint_graph_row(
                                &graph,
                                is_head,
                                &graph_selected,
                                mark,
                                bounds,
                                row_background,
                                saturation,
                                brightness,
                                &m,
                                window,
                            )
                        },
                    )
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(element_width(row_height(cx)) * 8.))
                    .h_full()
                }))
                .into_any_element(),
            LogColumn::Author => inner.child(text(author_presentation(commit).into())).into_any_element(),
            LogColumn::Hash => inner.child(text(crate::change_diff::short_hash(&commit.hash).to_owned().into())).into_any_element(),
            LogColumn::Date => {
                let time = shown_time(commit, data.prefer_commit_date);
                inner.child(text(pretty_date(time, &now).into())).into_any_element()
            }
            LogColumn::Signature => {
                let cell = |signature| {
                    let (left, right) = ICON_PADDING;
                    ColoredCell::new(row_height(cx)).ipad(left, right).icon(crate::commit_signatures::icon(signature))
                };
                inner.children(data.signature.as_ref().map(cell)).into_any_element()
            }
        }
    }
}

/// `VcsLogGraphTable.getHoveredBackgroundColor`: the theme's hovered background, an opaque one as
/// it is, else its color mixed with the row's by its alpha (`ColorUtil.mix`).
pub(crate) fn hovered_background(hovered: Option<Hsla>, background: Hsla) -> Hsla {
    let Some(hovered) = hovered else { return background };
    if hovered.a >= 1. {
        return hovered;
    }
    let (from, to) = (hovered.to_rgb(), background.to_rgb());
    let balance = hovered.a;
    let mix = |a: f32, b: f32| a + (b - a) * balance;
    gpui::Rgba { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: 1. }.into()
}

/// `CommitPresentationUtil.getAuthorPresentation`: the author's name, with an asterisk when
/// someone else committed it (`vcs.log.git.committers.robots`, empty by default, would exempt
/// robots).
pub(crate) fn author_presentation(commit: &jolt_git::Commit) -> String {
    let author = user_name(&commit.author, &commit.author_email);
    let same = name_in_standard_form(&author) == name_in_standard_form(&user_name(&commit.committer, &commit.committer_email));
    if same { author } else { format!("{author}*") }
}

/// `VcsUserUtil.getUserName`: the name, or else the email's part before the `@`.
fn user_name(name: &str, email: &str) -> String {
    if !name.is_empty() {
        return name.to_owned();
    }
    match email.find('@') {
        Some(at) if at > 0 => email[..at].to_owned(),
        _ => email.to_owned(),
    }
}

/// `VcsUserUtil.getNameInStandardForm`: "first last" in lower case when the name is two words
/// joined by punctuation or a space (`(\w+)[\p{Punct}\s](\w+)`), else lower case when it is
/// printable ASCII.
fn name_in_standard_form(name: &str) -> String {
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_');
    let split = name.char_indices().find_map(|(i, c)| {
        (c.is_ascii_punctuation() || c.is_whitespace()).then(|| (&name[..i], &name[i + c.len_utf8()..])).filter(|(a, b)| word(a) && word(b))
    });
    match split {
        Some((first, last)) => format!("{} {}", first.to_lowercase(), last.to_lowercase()),
        None if name.chars().all(|c| (' '..='~').contains(&c)) => name.to_lowercase(),
        None => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asterisk_marks_another_committer() {
        let commit = |committer: &str| jolt_git::Commit {
            hash: String::new(),
            parents: Vec::new(),
            author: "Chandler Newman".into(),
            author_email: "a@example.com".into(),
            author_time: 0,
            committer: committer.into(),
            committer_email: "c@example.com".into(),
            commit_time: 0,
            subject: String::new(),
            message: String::new(),
        };
        assert_eq!(author_presentation(&commit("GitHub")), "Chandler Newman*");
        assert_eq!(author_presentation(&commit("chandler.newman")), "Chandler Newman");
    }
}
