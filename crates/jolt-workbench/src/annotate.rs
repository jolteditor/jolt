// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateToggleAction.java (doAnnotate, computeBgColors, computeLineNumbers)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotationPresentation.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AspectAnnotationFieldGutter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotationsSettings.java (getAuthorsColors)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/HistoryIdColumn.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ExtraFieldGutter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/FillerColumn.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShortNameType.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/annotate/AnnotationTooltipBuilder.java
// - plugins/git4idea/backend/src/annotate/GitFileAnnotation.java
// - plugins/git4idea/backend/src/annotate/GitAnnotationProvider.java

//! "Annotate with Git Blame" (`AnnotateToggleAction` with Git's `GitFileAnnotation`): the columns in the gutter that tell each
//! line's commit, over the color of its age or author, the tooltip on them, and what they lead to.

mod line_changes;
pub(crate) mod menu;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use chrono::{DateTime, Local};
use gpui::{App, AppContext as _, Context, Entity, Hsla, SharedString, Window};
use jolt_editor::{AnnotationColumn, AnnotationProvider, Editor, GutterAnnotation, annotation_palette};
use jolt_git::{BlameCommit, BlameLine, BlameOptions, FileRevision};
use jolt_settings::{AnnotationColors, AnnotationSettings, LogOption, LogOptions, ShortNameType};
use jolt_ui::ActiveTheme as _;
use jolt_ui::date_format::{date_time, pretty_day};
use jolt_ui::editor_hint::GutterTooltip;
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::short_hash;
use crate::git::Repository;

const VCS_BUNDLE: &str = "messages.VcsBundle";
/// `FillerColumn.getWidth` in the New UI.
const FILLER_WIDTH: f32 = 8.;
/// `AnnotationsSettings.SHUFFLE_STEP`.
const SHUFFLE_STEP: usize = 4;
/// `GitCommitTooltipLinkHandler`'s prefix.
const COMMIT_LINK: &str = "#git_commit/";

/// Shows a commit in the Git log (`VcsLogNavigationUtil.jumpToRevisionAsync`).
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub(crate) struct ShowRevisionInLog {
    pub hash: String,
    /// The file to select among the commit's changes, from the repository's root.
    pub path: Option<MachinePathBuf>,
}

/// Opens the history of a file, from the current branch or from a commit, at a commit if there is one
/// (`VcsLogFileHistoryProvider.showFileHistory`).
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub(crate) struct ShowFileHistory {
    pub path: MachinePathBuf,
    pub revision: Option<String>,
    pub commit: Option<String>,
}

/// Opens a file as a commit has it, annotated, at the line that has `line` of `text`.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub(crate) struct AnnotateRevision {
    /// The repository's folder.
    pub root: MachinePathBuf,
    pub hash: String,
    /// Where the file is in that commit.
    pub path: MachinePathBuf,
    pub line: usize,
    pub text: Arc<str>,
}

/// Who changed the lines of a file, and when (`GitFileAnnotation`).
pub(crate) struct FileAnnotation {
    repository: Repository,
    file: MachinePathBuf,
    /// The file's path in the revision annotated, from the repository's root.
    path: MachinePathBuf,
    /// The commit whose text is annotated, if it isn't the file's last one.
    asked: Option<String>,
    /// That commit, or the file's last one (`getCurrentRevision`), whose lines show in a color of their own.
    revision: Option<String>,
    lines: Arc<Vec<Option<BlameLine>>>,
    history: Option<History>,
}

/// The file's commits, once they are read (`GitFileAnnotation.setRevisions`): each one's place among them and its message, those
/// of other commits that lines come from included.
struct History {
    places: HashMap<String, usize>,
    revisions: Vec<FileRevision>,
    messages: HashMap<String, String>,
}

impl History {
    async fn read(annotation: &Lines) -> Result<Self, jolt_git::Error> {
        let revision = annotation.revision.as_deref().filter(|_| annotation.asked.is_some()).unwrap_or("HEAD");
        let revisions = annotation.repository.file_history(&annotation.path, revision).await?;
        let places: HashMap<_, _> = revisions.iter().zip(0..).map(|(revision, place)| (revision.commit.hash.clone(), place)).collect();
        let others: BTreeSet<_> = annotation.lines.iter().flatten().map(|line| &line.commit.hash).collect();
        let others: Vec<String> = others.into_iter().filter(|hash| !places.contains_key(*hash)).cloned().collect();
        let messages = if others.is_empty() { HashMap::new() } else { annotation.repository.messages(&others).await? };
        Ok(Self { places, revisions, messages })
    }
}

/// What is read of a file at first.
#[derive(Clone)]
pub(crate) struct Lines {
    repository: Repository,
    path: MachinePathBuf,
    asked: Option<String>,
    revision: Option<String>,
    lines: Arc<Vec<Option<BlameLine>>>,
}

/// Reads who changed the lines of a file in a commit, or, without one, in the file's last commit. None if the lines
/// aren't known.
pub(crate) async fn read(
    repository: Repository,
    file: &MachinePath,
    asked: Option<String>,
    options: BlameOptions,
) -> Option<Result<Lines, jolt_git::Error>> {
    let lines = match repository.blame(file, asked.as_deref(), options).await {
        Ok(lines) => Arc::new(lines),
        Err(error) => return Some(Err(error)),
    };
    let (path, revision) = match &asked {
        Some(_) => (file.strip_prefix(repository.root()).unwrap_or(file).to_path_buf(), asked.clone()),
        None => (repository.last_commit_path(file).await, repository.last_revision(file).await),
    };
    Some(Ok(Lines { repository, path, asked, revision, lines }))
}

impl Lines {
    fn annotation(self, file: MachinePathBuf, history: Option<History>) -> Rc<FileAnnotation> {
        let Self { repository, path, asked, revision, lines } = self;
        Rc::new(FileAnnotation { repository, file, path, asked, revision, lines, history })
    }
}

/// Annotates an editor with the lines of a file in a commit, or, without one, in the file's last commit, off the main thread.
pub(crate) fn annotate(editor: &Entity<Editor>, file: MachinePathBuf, revision: Option<String>, cx: &mut App) {
    load(editor, file, revision, None, cx);
}

/// Annotates all annotated editors anew (`GitToggleAnnotationOptionsActionProvider.resetAllAnnotations`).
fn reload_all(cx: &mut App) {
    for editor in jolt_editor::annotated_editors(cx) {
        if let Some(shown) = editor.read(cx).annotated_by::<FileAnnotation>() {
            load(&editor, shown.file.clone(), shown.asked.clone(), Some(shown), cx);
        }
    }
}

/// Annotations show the dates that the log shows (`GitAnnotationsListener.LogSettingsListener`).
pub(crate) fn follow_log_options(cx: &mut App) {
    let mut commit_date = LogOption::CommitDate.is_on(cx);
    cx.observe_global::<LogOptions>(move |cx| {
        let now = LogOption::CommitDate.is_on(cx);
        if std::mem::replace(&mut commit_date, now) != now {
            reload_all(cx);
        }
    })
    .detach();
}

/// Closes the annotations of files whose last commit is another one now (`VcsAnnotationLocalChangesListenerImpl`).
pub(crate) fn close_outdated(cx: &mut App) {
    for editor in jolt_editor::annotated_editors(cx) {
        let Some(shown) = editor.read(cx).annotated_by::<FileAnnotation>().filter(|shown| shown.asked.is_none()) else { continue };
        let (repository, file, annotated) = (shown.repository.clone(), shown.file.clone(), shown.revision.clone());
        let last = cx.background_spawn(async move { repository.last_revision(&file).await });
        let editor = editor.downgrade();
        cx.spawn(async move |cx| {
            let last = last.await;
            if last.is_none() || last == annotated {
                return;
            }
            let still_shown = |editor: &Editor| {
                editor.annotated_by::<FileAnnotation>().is_some_and(|now| now.asked.is_none() && now.revision == annotated)
            };
            let close = |editor: &mut Editor, cx: &mut gpui::Context<Editor>| {
                if still_shown(editor) {
                    editor.set_annotation(None, cx);
                }
            };
            editor.update(cx, close).ok();
        })
        .detach();
    }
}

/// Reads and shows an annotation, in the place of `shown` if that is given and the editor still has it.
fn load(editor: &Entity<Editor>, file: MachinePathBuf, revision: Option<String>, shown: Option<Rc<FileAnnotation>>, cx: &mut App) {
    let options = AnnotationSettings::get(cx).blame;
    let Some(repository) = Repository::discover(&file, cx) else { return };
    let task = {
        let file = file.clone();
        cx.background_spawn(async move { read(repository, &file, revision, options).await })
    };
    let editor = editor.downgrade();
    cx.spawn(async move |cx| {
        let lines = match task.await {
            Some(Ok(lines)) => lines,
            Some(Err(error)) => return log::error!("cannot annotate: {error}"),
            None => return,
        };
        cx.update(|cx| {
            if let Some(editor) = editor.upgrade() {
                put(&editor, file, lines, shown, cx);
            }
        });
    })
    .detach();
}

/// Annotates an editor with what was read of a file.
pub(crate) fn show(editor: &Entity<Editor>, file: MachinePathBuf, lines: Lines, cx: &mut App) {
    put(editor, file, lines, None, cx);
}

/// Shows an annotation, then with the file's history too, in the place of `shown` if that is given and the editor still has it.
fn put(editor: &Entity<Editor>, file: MachinePathBuf, lines: Lines, shown: Option<Rc<FileAnnotation>>, cx: &mut App) {
    let editor = editor.downgrade();
    cx.spawn(async move |cx| {
        let put = |annotation: Rc<FileAnnotation>, instead_of: Option<Rc<FileAnnotation>>, cx: &mut gpui::AsyncApp| {
            editor.update(cx, |editor, cx| {
                let own = editor.annotated_by::<FileAnnotation>();
                let is_wanted = instead_of.is_none_or(|expected| own.is_some_and(|own| Rc::ptr_eq(&own, &expected)));
                if is_wanted {
                    editor.annotate(annotation, cx);
                }
                is_wanted
            })
        };
        let annotation = lines.clone().annotation(file.clone(), None);
        if !matches!(put(annotation.clone(), shown, cx), Ok(true)) {
            return;
        }
        // `loadFileHistoryInBackground`.
        let (history, lines) = cx.background_spawn(async move { (History::read(&lines).await, lines) }).await;
        match history {
            Ok(history) => _ = put(lines.annotation(file, Some(history)), Some(annotation), cx),
            Err(error) => log::warn!("cannot read the file's history: {error}"),
        }
    })
    .detach();
}

impl FileAnnotation {
    /// The commit a line comes from.
    fn commit(&self, line: usize) -> Option<&Arc<BlameCommit>> {
        Some(&self.lines.get(line)?.as_ref()?.commit)
    }

    /// The commit that a line's commit changed the file of, and its path there (`GitPreviousFileRevisionProvider`).
    fn previous_revision(&self, line: usize) -> Option<(String, MachinePathBuf)> {
        let commit = self.commit(line)?;
        commit.previous.clone().map(|(hash, path)| (hash, path.into())).or_else(|| {
            let history = self.history.as_ref()?;
            let before = history.revisions.get(history.places.get(&commit.hash)? + 1)?;
            Some((before.commit.hash.clone(), before.path.clone().into()))
        })
    }

    /// `getDate`.
    fn time(commit: &BlameCommit, cx: &App) -> i64 {
        if LogOption::CommitDate.is_on(cx) { commit.committer_time } else { commit.author_time }
    }

    /// Whether the commits can be numbered: `computeLineNumbers`, for more than one.
    fn has_numbers(&self) -> bool {
        self.history.as_ref().is_some_and(|history| history.places.len() > 1)
    }

    /// The commit's number, the first being 1 (`HistoryIdColumn.getLineText`).
    fn number(&self, commit: &BlameCommit) -> Option<String> {
        let places = &self.history.as_ref()?.places;
        let number = places.len() - places.get(&commit.hash)?;
        Some(format!("{number:>width$}", width = places.len().to_string().len()))
    }

    /// The whole message, or its first line until that is read.
    fn message(&self, commit: &BlameCommit) -> String {
        let history = self.history.as_ref();
        let known = history.and_then(|history| match history.places.get(&commit.hash) {
            Some(place) => Some(&history.revisions[*place].commit.message),
            None => history.messages.get(&commit.hash),
        });
        known.cloned().unwrap_or_else(|| format!("{}\n...", commit.summary))
    }

    /// The text of a tooltip (`GitFileAnnotation.getToolTip`).
    fn describe(&self, commit: &BlameCommit, cx: &App) -> GutterTooltip {
        let message = |key: &str, arg: &str| ActionTexts::message(VCS_BUNDLE, key, &[arg], cx).unwrap_or_default();
        let mut text = message("commit.description.tooltip.commit", &commit.hash).to_string();
        let mut links = Vec::new();
        if let Some(at) = text.find(&commit.hash) {
            links.push((at..at + commit.hash.len(), format!("{COMMIT_LINK}{}", commit.hash).into()));
        }
        let author = exact_name(commit);
        let date = date_time(Self::time(commit, cx));
        let mut lines = vec![message("commit.description.tooltip.author", &author), message("commit.description.tooltip.date", &date)];
        if commit.path != self.path {
            lines.push(message("commit.description.tooltip.path", &commit.path.to_string_lossy()));
        }
        for line in lines {
            text.push('\n');
            text.push_str(&line);
        }
        text.push_str("\n\n");
        // `IssueLinkHtmlRenderer.formatTextWithLinks`.
        let (start, message) = (text.len(), self.message(commit));
        links.extend(jolt_editor::links_in(&message).into_iter().map(|(range, address)| {
            let range: Range<usize> = start + range.start..start + range.end;
            (range, address.into())
        }));
        text.push_str(&message);
        GutterTooltip { text: text.into(), links, appendix: None }
    }
}

impl AnnotationProvider for FileAnnotation {
    fn annotation(&self, cx: &App) -> GutterAnnotation {
        columns(self, &Local::now(), cx)
    }

    fn tooltip(&self, line: usize, cx: &App) -> Option<GutterTooltip> {
        Some(self.describe(self.commit(line)?, cx))
    }

    /// `GitAnnotationAspect.showAffectedPaths`.
    fn click(&self, line: usize, window: &mut Window, cx: &mut App) {
        if let Some(commit) = self.commit(line) {
            let (hash, path) = (commit.hash.clone(), Some(commit.path.clone()));
            window.dispatch_action(Box::new(ShowRevisionInLog { hash, path: path.map(Into::into) }), cx);
        }
    }

    fn open_link(&self, link: &str, window: &mut Window, cx: &mut App) {
        match link.strip_prefix(COMMIT_LINK) {
            Some(hash) => window.dispatch_action(Box::new(ShowRevisionInLog { hash: hash.to_owned(), path: None }), cx),
            None => cx.open_url(link),
        }
    }

    fn hover(&self, shown: usize, annotated: usize, cx: &mut Context<Editor>) {
        if let Some(line) = self.lines.get(annotated).and_then(Option::as_ref).filter(|_| AnnotationSettings::get(cx).diff_on_hover) {
            line_changes::show(&self.repository, line.clone(), shown, cx);
        }
    }
}

/// The columns, as the settings have them.
fn columns(annotation: &FileAnnotation, now: &DateTime<Local>, cx: &App) -> GutterAnnotation {
    let (settings, theme) = (&AnnotationSettings::get(cx), cx.theme());
    let color = |key: &str, fallback: u32| theme.scheme_color(key).unwrap_or_else(|| gpui::rgb(fallback).into());
    let normal = color("ANNOTATIONS_COLOR", 0x8D9199);
    let last = color("ANNOTATIONS_LAST_COMMIT_COLOR", 0xCED0D6);
    let palette = annotation_palette(theme.editor_scheme());
    let lines = annotation.lines.as_slice();
    let backgrounds = match settings.colors {
        AnnotationColors::Author => author_colors(lines, &palette),
        AnnotationColors::Order => order_colors(lines, &palette),
        AnnotationColors::None => None,
    };
    // A line not committed yet has no annotation (`UpToDateLineNumberProvider` maps it to none).
    let commits = || lines.iter().map(|line| line.as_ref().map(|line| &line.commit));
    let is_last = |commit: Option<&Arc<BlameCommit>>| commit.is_some_and(|commit| annotation.revision.as_ref() == Some(&commit.hash));
    let foreground = commits().map(|commit| if is_last(commit) { last } else { normal }).collect();
    let background = commits().map(|commit| backgrounds.as_ref()?.get(&commit?.hash).copied()).collect();
    // The texts are made once for each commit.
    let column = |text: &dyn Fn(&BlameCommit) -> String| {
        let mut texts: HashMap<*const BlameCommit, SharedString> = HashMap::new();
        let mut text_of = |commit: &Arc<BlameCommit>| texts.entry(Arc::as_ptr(commit)).or_insert_with(|| text(commit).into()).clone();
        let lines = commits().map(|commit| commit.map(&mut text_of).unwrap_or_default()).collect();
        AnnotationColumn { lines, margin: true, ..Default::default() }
    };
    let mut columns = vec![AnnotationColumn { lines: Vec::new(), filler: Some(FILLER_WIDTH), ..Default::default() }];
    if settings.revision {
        columns.push(column(&|commit| short_hash(&commit.hash).to_owned()));
    }
    if settings.date {
        columns.push(column(&|commit| pretty_day(FileAnnotation::time(commit, cx), now)));
    }
    if settings.author {
        columns.push(column(&|commit| shorten(&exact_name(commit), settings.names)));
    }
    let numbered = settings.commit_number && annotation.has_numbers();
    if numbered {
        let numbers = column(&|commit| annotation.number(commit).unwrap_or_default());
        columns.push(AnnotationColumn { is_inert: true, ..numbers });
    }
    // `ExtraFieldGutter`: something is left to click with all the others hidden.
    if !settings.revision && !settings.date && !settings.author && !numbered {
        let lines = vec![SharedString::from(" "); lines.len()];
        columns.push(AnnotationColumn { lines, margin: true, is_inert: true, ..Default::default() });
    }
    GutterAnnotation { columns, foreground, background }
}

/// `VcsUserUtil.toExactString`.
fn exact_name(commit: &BlameCommit) -> String {
    match (commit.author.as_str(), commit.author_mail.as_str()) {
        ("", mail) => mail.to_owned(),
        (name, "") => name.to_owned(),
        (name, mail) => format!("{name} <{mail}>"),
    }
}

/// `computeBgColors` by order: the revisions from the newest commit date down (`GitRevisionsOrderProvider`, revisions of one date
/// together), each group taking its place's share of the palette; none with fewer than two revisions.
fn order_colors(lines: &[Option<BlameLine>], palette: &[Hsla]) -> Option<HashMap<String, Hsla>> {
    if palette.is_empty() {
        return None;
    }
    let mut by_date: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
    for BlameLine { commit, .. } in lines.iter().flatten() {
        let revisions = by_date.entry(commit.committer_time).or_default();
        if !revisions.contains(&commit.hash.as_str()) {
            revisions.push(&commit.hash);
        }
    }
    let groups: Vec<&Vec<&str>> = by_date.values().rev().collect();
    let mut colors = HashMap::new();
    for (index, revisions) in groups.iter().enumerate() {
        let color = palette[palette.len() * index / groups.len()];
        for revision in revisions.iter() {
            colors.insert((*revision).to_owned(), color);
        }
    }
    (colors.len() > 1).then_some(colors)
}

/// `computeBgColors` by author: the authors in the order of their names, over the palette's colors in steps
/// (`getAuthorsColors`); none with fewer than two revisions.
fn author_colors(lines: &[Option<BlameLine>], palette: &[Hsla]) -> Option<HashMap<String, Hsla>> {
    let shuffled: Vec<Hsla> = (0..SHUFFLE_STEP).flat_map(|from| palette.iter().skip(from).step_by(SHUFFLE_STEP)).copied().collect();
    if shuffled.is_empty() {
        return None;
    }
    let commits = || lines.iter().flatten().map(|line| &line.commit);
    let authors: BTreeSet<Vec<u16>> = commits().map(|commit| commit.author.encode_utf16().collect()).collect();
    let authors: HashMap<_, _> = authors.into_iter().zip(shuffled.iter().cycle()).collect();
    let color_of = |commit: &BlameCommit| *authors[&commit.author.encode_utf16().collect::<Vec<_>>()];
    let colors: HashMap<_, _> = commits().map(|commit| (commit.hash.clone(), color_of(commit))).collect();
    (colors.len() > 1).then_some(colors)
}

/// `ShortNameType.shorten`.
fn shorten(input: &str, kind: ShortNameType) -> String {
    let raw = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let (mut name, mut from_mail) = (raw.clone(), false);
    if let (Some(start), Some(end), Some(at)) = (raw.find('<'), raw.find('>'), raw.find('@'))
        && start < at
        && at < end
    {
        let mail = raw[start + 1..end].trim();
        if kind == ShortNameType::Email {
            return mail.to_owned();
        }
        name = match (raw[..start].trim(), raw[end + 1..].trim()) {
            ("", "") => {
                from_mail = true;
                mail.to_owned()
            }
            ("", part) | (part, "") => part.to_owned(),
            (prefix, suffix) => format!("{prefix} {suffix}"),
        };
    }
    if kind == ShortNameType::FullName {
        return name;
    }
    if kind == ShortNameType::Email {
        let Some(at) = name.find('@') else { return name };
        // With the space before the address.
        let start = name[..at].rfind(' ').unwrap_or(0);
        let end = name[at..].find(' ').map_or(name.len(), |space| at + space);
        return name[start..end].to_owned();
    }
    let is_delimiter = |ch: char| ".,<>()\":_-".contains(ch);
    if let Some(at) = name.find('@').filter(|at| *at > 0)
        && !name.contains(' ')
    {
        from_mail = true;
        name = name[..at].replace(is_delimiter, " ");
    }
    let mut parts = name.split(' ').filter(|part| !part.trim().is_empty());
    if kind == ShortNameType::Initials {
        let initials: String = parts
            .flat_map(|part| part.split(is_delimiter))
            .filter_map(|part| part.chars().next())
            .flat_map(|initial| initial.to_uppercase())
            .collect();
        return if name.trim().is_empty() { raw } else { initials };
    }
    let part = if kind == ShortNameType::FirstName { parts.next() } else { parts.next_back() };
    let Some(part) = part else { return raw };
    let mut letters = part.chars();
    match letters.next() {
        // Names in addresses are usually in lower case.
        Some(first) if from_mail && first.is_lowercase() => first.to_uppercase().chain(letters).collect(),
        _ => part.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_names() {
        use ShortNameType::*;
        let hopper = "Grace  Brewster Hopper <grace.hopper@example.com>";
        let kinds = [Initials, LastName, FirstName, FullName, Email];
        assert_eq!(
            kinds.map(|kind| shorten(hopper, kind)),
            ["GBH", "Hopper", "Grace", "Grace Brewster Hopper", "grace.hopper@example.com"]
        );
        assert_eq!(kinds.map(|kind| shorten("alan.turing@example.com", kind))[..3], ["AT", "Turing", "Alan"]);
        assert_eq!(kinds.map(|kind| shorten("linus", kind)), ["L", "linus", "linus", "linus", "linus"]);
        assert_eq!(shorten("<ada@example.com> Lovelace", FirstName), "Lovelace");
        assert_eq!(shorten("Jean-Luc O_Neill", Initials), "JLON");
        assert_eq!(shorten("Ada ada@example.com Lovelace", Email), " ada@example.com");
        assert_eq!(shorten("", LastName), "");
    }

    fn line(hash: &str, author: &str, time: i64) -> Option<BlameLine> {
        let (hash, author) = (hash.to_owned(), author.to_owned());
        let commit = BlameCommit { hash, author, author_time: time, committer_time: time, ..Default::default() };
        Some(BlameLine { commit: Arc::new(commit), original_line: 0 })
    }

    fn palette() -> Vec<Hsla> {
        (0..21).map(|i| gpui::rgb(i << 16).into()).collect()
    }

    #[test]
    fn colors_revisions_by_their_order() {
        let lines = [line("old", "A", 1), line("new", "A", 2), line("old", "A", 1)];
        let colors = order_colors(&lines, &palette()).unwrap();
        // The newest takes the first color, the other of two the palette's middle (21 / 2).
        assert_eq!(colors["new"], Hsla::from(gpui::rgb(0x000000)));
        assert_eq!(colors["old"], Hsla::from(gpui::rgb(0x0A0000)));
        assert!(order_colors(&lines[..1], &palette()).is_none());
    }

    #[test]
    fn colors_revisions_by_their_authors() {
        let lines = [line("1", "Grace", 1), None, line("2", "Ada", 2), line("3", "Grace", 3)];
        let colors = author_colors(&lines, &palette()).unwrap();
        // The palette's colors 0, 4, 8 and so on.
        assert_eq!(colors["2"], Hsla::from(gpui::rgb(0x000000)));
        assert_eq!(colors["1"], Hsla::from(gpui::rgb(0x040000)));
        assert_eq!(colors["3"], colors["1"]);
    }
}
