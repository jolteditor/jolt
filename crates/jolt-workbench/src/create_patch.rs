// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/CreatePatchCommitExecutor.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/CreatePatchConfigurationPanel.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/PatchNameChecker.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/patch/PatchWriter.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/shelf/ShelveChangesManager.kt
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/IdeaTextPatchBuilder.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/TextPatchBuilder.java
// - platform/vcs-api/src/com/intellij/openapi/vcs/changes/ChangesUtil.java
// - platform/util-rt/src/com/intellij/util/PathUtilRt.java

//! Changes as a patch: what goes into it, and the dialog that asks where it goes ("Patch File Settings").

use std::collections::HashMap;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement, Render, Size, Styled, Window, div, size,
};
use jolt_diff::patch::{self, FilePatch, PatchContent, PatchStatus};
use jolt_editor::charset::Charset;
use jolt_protocol::FileOnDisk;
use jolt_settings::{AppProperties, ProjectProperties};
use jolt_ui::browse_field::{self, Browse, BrowseField};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::form::{self, FIELD_INSETS, Outline};
use jolt_ui::form_layout::{Cell, Row, SMALL_ROW_GAP, layout_dialog};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_util::home;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::change_diff::{ChangeRequest, Revision};
use crate::editor_area::Kinds;
use crate::files;
use crate::main_menu::{control_text, message};
use crate::project_files::Entry;
use crate::workers::{self, Order};

const VCS: &str = "messages.VcsBundle";
const IDE: &str = "messages.IdeBundle";

/// `CreatePatchCommitExecutor`'s keys.
const PATCH_PATH: &str = "vcs.patch.path";
const TO_CLIPBOARD: &str = "vcs.patch.to.clipboard";
/// `VcsApplicationSettings.PATCH_STORAGE_LOCATION`.
const STORAGE_LOCATION: &str = "PATCH_STORAGE_LOCATION";

/// `PatchNameChecker`: the length that names suggested are cut to, and the most that a path may have.
const MAX: usize = 100;
const MAX_PATH: usize = 255;
/// `ColumnsKt.COLUMNS_LARGE`.
const COLUMNS_LARGE: usize = 36;

/// What the patch is to be.
pub(crate) struct PatchTarget {
    /// The file to write, none for the clipboard.
    pub file: Option<MachinePathBuf>,
    pub base: MachinePathBuf,
    pub reverse: bool,
    pub charset: Charset,
}

/// Texts of files in the work tree that are other than on the disk: those of open documents, and what a commit takes of the files
/// that it takes a part of, which come first in a patch (`PartialChangesUtil.processPartialChanges`).
#[derive(Clone, Default)]
pub(crate) struct LocalTexts {
    pub open: HashMap<MachinePathBuf, String>,
    pub partial: HashMap<MachinePathBuf, String>,
}

/// One side of a change (`AirContentRevision`).
struct Side<'a> {
    path: &'a MachinePath,
    /// `getRevisionName`.
    version: Option<String>,
    /// Its text, unless it is a binary file.
    text: Option<String>,
    /// What the file has, which a patch takes where one of the sides is binary.
    bytes: Vec<u8>,
}

/// `TextPatchBuilder.buildPatch`: the patches of the changed files, with paths from `base`.
pub(crate) async fn build(
    repository: &crate::git::Repository,
    changes: &[ChangeRequest],
    texts: &LocalTexts,
    base: &MachinePath,
    reverse: bool,
) -> Result<Vec<FilePatch>, String> {
    let is_partial = |change: &&ChangeRequest| change.local_path().is_some_and(|path| texts.partial.contains_key(path));
    let (partial, whole): (Vec<_>, Vec<_>) = changes.iter().partition(is_partial);
    let paths = changes.iter().flat_map(|change| [&change.before, &change.after]).flatten().map(|(_, path)| path.clone());
    let kinds = repository.kinds(paths.collect()).await;
    let mut patches = Vec::new();
    for change in partial.into_iter().chain(whole) {
        // A submodule is a folder.
        if [&change.before, &change.after].into_iter().flatten().any(|(_, path)| kinds.is_folder(path)) {
            continue;
        }
        let sides = if reverse { [&change.after, &change.before] } else { [&change.before, &change.after] };
        let [mut before, mut after] = [None, None];
        for (read, side) in [&mut before, &mut after].into_iter().zip(sides) {
            if let Some(side) = side {
                *read = Some(read_side(repository, side, change.staging, texts).await?);
            }
        }
        patches.extend(file_patch(repository, before, after, base).await?);
    }
    Ok(patches)
}

async fn read_side<'a>(
    repository: &crate::git::Repository,
    (revision, path): &'a (Revision, MachinePathBuf),
    is_staging: bool,
    texts: &LocalTexts,
) -> Result<Side<'a>, String> {
    let git = |error: jolt_git::Error| error.0;
    let (name, bytes) = match revision {
        Revision::Commit(hash) => {
            // `GitUtil.HEAD`: `HeadContentRevision` doesn't tell which commit it is.
            let name = if is_staging { "HEAD" } else { hash };
            (Some(name), repository.file_content(hash, path).await.map_err(git)?)
        }
        // GitBundle `stage.content.staged`.
        Revision::Staged => (Some("Staged"), repository.file_content("", path).await.map_err(git)?),
        Revision::Local => {
            let (bytes, stamp) = match repository.local_file(path).await {
                Some(FileOnDisk::Content { content, stamp }) => (Ok(content), Some(stamp)),
                Some(FileOnDisk::TooLarge(stamp)) => (Err("The file is too large".to_owned()), Some(stamp)),
                Some(FileOnDisk::Missing) => (Err("The file does not exist".to_owned()), None),
                Some(FileOnDisk::Failed(error)) => (Err(error), None),
                None => (Err("No answer from the project's worker".to_owned()), None),
            };
            // `getRevisionTimestamp`.
            let version = stamp.map(|stamp| format!("(date {})", stamp.modified));
            let bytes = bytes.map_err(|error| format!("{}: {error}", path.display()));
            if let Some(text) = texts.partial.get(path).or_else(|| texts.open.get(path)) {
                return Ok(Side { path, version, text: Some(text.clone()), bytes: bytes.unwrap_or_default() });
            }
            let bytes = bytes?;
            return Ok(Side { path, version, text: text_of(repository, &bytes, path).await, bytes });
        }
    };
    let text = text_of(repository, &bytes, path).await;
    Ok(Side { path, version: name.map(|name| format!("(revision {name})")), text, bytes })
}

/// `IdeaTextPatchBuilder.isBinaryRevision`.
pub(crate) async fn text_of(repository: &crate::git::Repository, bytes: &[u8], path: &MachinePath) -> Option<String> {
    if !jolt_editor::charset::is_text(bytes) {
        return None;
    }
    Some(crate::encodings::text_of_revision(repository, bytes, path).await)
}

/// `TextPatchBuilder.createPatch`: nothing for a file with neither text nor name changed.
async fn file_patch(
    repository: &crate::git::Repository,
    before: Option<Side<'_>>,
    after: Option<Side<'_>>,
    base: &MachinePath,
) -> Result<Option<FilePatch>, String> {
    let is_binary = [&before, &after].into_iter().flatten().any(|side| side.text.is_none());
    // `buildPatchHeading`: a file that is on one side only gives the names of both.
    let (Some(first), Some(last)) = (before.as_ref().or(after.as_ref()), after.as_ref().or(before.as_ref())) else { return Ok(None) };
    let names = [relative_path(base, first.path), relative_path(base, last.path)];
    let versions = [first.version.clone(), last.version.clone()];
    let status = match (&before, &after) {
        // `GitPatchWriter.writeGitHeader`.
        (None, _) => {
            let path = base.join(&names[1]);
            PatchStatus::Added { is_executable: repository.kinds(vec![path.clone()]).await.is_executable(&path) }
        }
        (_, None) => PatchStatus::Deleted,
        _ => PatchStatus::Modified,
    };
    let content = if is_binary {
        // `BlobIndexUtil.NOT_COMMITTED_HASH`.
        let mut hashes = ["0".repeat(40), "0".repeat(40)];
        for (hash, side) in hashes.iter_mut().zip([&before, &after]) {
            if let Some(side) = side {
                *hash = repository.blob_hash(&side.bytes).await.map_err(|error| error.0)?;
            }
        }
        PatchContent::Binary { after: after.map(|side| side.bytes), hashes }
    } else {
        let text = |side: &Option<Side>| side.as_ref().and_then(|side| side.text.clone());
        match (text(&before), text(&after)) {
            (Some(before), Some(after)) => {
                let hunks = patch::hunks(&before, &after, patch::CONTEXT_LINES);
                if hunks.is_empty() && first.path == last.path {
                    return Ok(None);
                }
                PatchContent::Text(hunks)
            }
            (Some(before), None) => patch::deleted(&before),
            (_, after) => patch::added(&after.unwrap_or_default()),
        }
    };
    Ok(Some(FilePatch { names, versions, status, content }))
}

fn relative_path(base: &MachinePath, path: &MachinePath) -> String {
    jolt_git::with_slashes(&crate::git::plain(path.strip_prefix(base).unwrap_or(path)))
}

/// `ChangesUtil.findCommonAncestor`: the folder with all the files of the changes; of one file, the file.
fn common_ancestor(changes: &[ChangeRequest]) -> Option<MachinePathBuf> {
    let paths = changes.iter().flat_map(|change| [&change.before, &change.after]).flatten().map(|(_, path)| path.as_path());
    let common = |ancestor: &'_ MachinePath, path: &MachinePath| {
        ancestor.ancestors().find(|folder| path.starts_with(folder)).map(MachinePath::to_path_buf)
    };
    paths.fold(None, |ancestor: Option<Option<MachinePathBuf>>, path| match ancestor {
        None => Some(Some(path.to_path_buf())),
        Some(ancestor) => Some(ancestor.and_then(|ancestor| common(&ancestor, path))),
    })?
}

/// `PatchWriter.calculateBaseDirForWritingPatch`: the repository of the changes, or else the project's folder.
pub(crate) fn base_folder(project: &MachinePath, changes: &[ChangeRequest]) -> MachinePathBuf {
    match changes.first() {
        Some(first) if changes.iter().all(|change| change.root == first.root) => first.root.clone(),
        _ => project.to_path_buf(),
    }
}

/// `PathUtilRt.suggestFileName`: `text` with what a file name can't have, dots and blanks replaced.
fn file_name_of(text: &str) -> String {
    let mut name = String::new();
    for char in text.chars() {
        // `Character.isWhitespace` leaves out the spaces that don't break.
        let is_blank = char.is_whitespace() && !['\u{85}', '\u{a0}', '\u{2007}', '\u{202f}'].contains(&char);
        if char < ' ' || "/\\<>:\"|?*;.".contains(char) || is_blank {
            name.push('_');
        } else if char.len_utf16() > 1 {
            // It looks at each half of such a character, which has no encoding.
            name.push_str("__");
        } else {
            name.push(char);
        }
    }
    name
}

/// `ShelveChangesManager.suggestPatchName`: a file that isn't there yet.
fn suggested_file(folder: &MachinePath, message: &str, is_there: impl Fn(&MachinePath) -> bool) -> MachinePathBuf {
    let name = file_name_of(message);
    let name: String = if name.is_empty() { "unnamed".to_owned() } else { name.chars().take(MAX - 10).collect() };
    let numbered = (1..).map(|number| folder.join(format!("{name}{number}.patch")));
    let mut files = std::iter::once(folder.join(format!("{name}.patch"))).chain(numbered);
    files.find(|file| !is_there(file)).unwrap_or_default()
}

/// Where the last patch was written, in this project or in another.
pub(crate) fn patch_folder(project: &MachinePath) -> MachinePathBuf {
    let folder = |value: Option<serde_json::Value>| value?.as_str().filter(|path| !path.is_empty()).map(MachinePathBuf::from);
    folder(ProjectProperties::get(project, PATCH_PATH))
        .or_else(|| folder(AppProperties::get(STORAGE_LOCATION)))
        .unwrap_or_else(|| project.to_path_buf())
}

pub(crate) fn remember_patch_folder(project: &MachinePath, folder: &MachinePath) {
    let value = if folder == project { serde_json::Value::Null } else { folder.to_stored().into() };
    ProjectProperties::set(project, PATCH_PATH, value.clone());
    AppProperties::set(STORAGE_LOCATION, value);
}

pub(crate) fn remember_to_clipboard(project: &MachinePath, to_clipboard: bool) {
    ProjectProperties::set(project, TO_CLIPBOARD, to_clipboard.into());
}

/// What is wrong with a field, and whether that is only a warning.
type Problem = Option<(String, bool)>;

/// `PatchNameChecker.validateName`, and whether the file is there.
fn name_problem(name: &str, is_there: bool, cx: &App) -> Problem {
    let last = name.trim_end_matches(std::path::is_separator).rsplit(std::path::is_separator).next().unwrap_or_default();
    if last.trim().is_empty() {
        return Some((message(IDE, "error.name.cannot.be.empty", &[], cx), false));
    }
    if name.encode_utf16().count() > MAX_PATH {
        return Some((message(VCS, "patch.creation.name.too.long.error", &[], cx), false));
    }
    is_there.then(|| (message(IDE, "error.file.with.name.already.exists", &[name], cx), true))
}

/// `validateBaseDirPath`; `parent` is the folder with all the files.
fn base_problem(base: &str, is_there: bool, parent: Option<&MachinePath>, cx: &App) -> Problem {
    let error = |key: &str, args: &[&str]| Some((message(VCS, key, args, cx), false));
    if base.is_empty() {
        return error("patch.creation.empty.base.path.error", &[]);
    }
    if !is_there {
        return error("patch.creation.base.dir.does.not.exist.error", &[]);
    }
    let parent = parent.filter(|parent| !parent.starts_with(base))?;
    error("patch.creation.wrong.base.path.for.changes.error", &[&parent.display().to_string()])
}

/// `CreatePatchConfigurationPanel`.
pub(crate) struct PatchSettings {
    project: MachinePathBuf,
    to_clipboard: bool,
    /// The focus of the first radio button, which has it at first.
    to_file: FocusHandle,
    file: Entity<TextField>,
    base: Entity<TextField>,
    /// The folder with all the files.
    parent: Option<MachinePathBuf>,
    reverse: bool,
    charset: Entity<ComboBox>,
    problems: [Problem; 2],
    checks: Order,
    tooltips: [ValidationTooltip; 2],
}

impl PatchSettings {
    /// `getAdditionalConfigurationUI`.
    /// `taken` has the files in the folder that the patch goes to.
    pub fn new(project: &MachinePath, changes: &[ChangeRequest], message: &str, taken: &[Entry], cx: &mut Context<Self>) -> Self {
        let is_taken = |path: &MachinePath| taken.iter().any(|entry| entry.path == path);
        let file = suggested_file(&patch_folder(project), message, is_taken);
        let base = base_folder(project, changes);
        let mut field = |path: &MachinePath| {
            let field = cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&path.display().to_string(), cx);
                field.move_to_end(cx);
                field
            });
            cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.validate(cx)).detach();
            field
        };
        let (file, base) = (field(&file), field(&base));
        let to_clipboard = ProjectProperties::get(project, TO_CLIPBOARD).and_then(|value| value.as_bool()).unwrap_or_default();
        file.update(cx, |file, cx| file.set_enabled(!to_clipboard, cx));
        let charsets = Charset::all();
        let default = jolt_settings::encodings::of(project);
        let charset = cx.new(|cx| {
            let selected = charsets.iter().position(|charset| *charset == default).unwrap_or_default();
            let mut combo = ComboBox::new(charsets.iter().map(|charset| charset.name().into()).collect(), selected, cx);
            combo.set_default_renderer();
            combo
        });
        // The fields' popups go with the dialog.
        cx.on_release(|this, cx| this.tooltips.iter().for_each(|tooltip| tooltip.close(cx))).detach();
        // `setCommonParentPath`.
        let parent =
            common_ancestor(changes).and_then(|path| if files::is_folder(&path, cx) { Some(path) } else { path.parent().map(Into::into) });
        Self {
            project: project.to_path_buf(),
            to_clipboard,
            to_file: cx.focus_handle(),
            file,
            base,
            parent,
            reverse: false,
            charset,
            problems: Default::default(),
            checks: Order::default(),
            tooltips: Default::default(),
        }
    }

    pub fn focus(&self) -> FocusHandle {
        self.to_file.clone()
    }

    /// `getFileName` and `getBaseDirName`.
    fn path(field: &Entity<TextField>, project: &MachinePath, cx: &App) -> String {
        home::typed(field.read(cx).text().trim(), project).display().to_string()
    }

    fn validate(&mut self, cx: &mut Context<Self>) {
        let (file, base) = (Self::path(&self.file, &self.project, cx), Self::path(&self.base, &self.project, cx));
        let paths = [&file, &base].map(|path| self.project.join(path));
        let kinds = Kinds::read(&self.project, paths.to_vec(), cx);
        let number = self.checks.next();
        workers::detach(workers::then(kinds, self, cx, move |this, kinds, cx| {
            if this.checks.is_current(number) {
                let [has_file, has_base] = paths.map(|path| kinds.exists(&path));
                this.problems = [name_problem(&file, has_file, cx), base_problem(&base, has_base, this.parent.as_deref(), cx)];
                cx.notify();
            }
        }));
    }

    /// `isOkToExecute`: also what is wrong with the file's name counts when the patch goes to the clipboard.
    pub fn is_valid(&self) -> bool {
        self.problems.iter().flatten().all(|(_, is_warning)| *is_warning)
    }

    pub fn target(&self, cx: &App) -> PatchTarget {
        let charset = Charset::named(&self.charset.read(cx).item(cx)).unwrap_or(Charset::UTF_8);
        PatchTarget {
            file: (!self.to_clipboard).then(|| Self::path(&self.file, &self.project, cx).into()),
            base: Self::path(&self.base, &self.project, cx).into(),
            reverse: self.reverse,
            charset,
        }
    }

    fn set_to_clipboard(&mut self, to_clipboard: bool, cx: &mut Context<Self>) {
        self.to_clipboard = to_clipboard;
        self.file.update(cx, |file, cx| file.set_enabled(!to_clipboard, cx));
        cx.notify();
    }

    /// The rows, `field_width` for the fields, which fill them, and the most for the combo box.
    fn rows(&self, field_width: f32, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let this = cx.weak_entity();
        let group = RadioGroup::default();
        let radio = |id: &'static str, key: &str, to_clipboard: bool, cx: &App| {
            let (this, label) = (this.clone(), control_text(VCS, key, &[], cx));
            let button = CheckBox::radio(id, label.clone(), self.to_clipboard == to_clipboard).in_group(&group);
            let button = if to_clipboard { button } else { button.focus_handle(self.to_file.clone()) };
            let button = button.on_toggle(move |_, _, cx| _ = this.update(cx, |this, cx| this.set_to_clipboard(to_clipboard, cx)));
            Cell::checkbox(button, CheckBox::width(&label, window, cx))
        };
        let field = |index: usize, field: &Entity<TextField>, browse: Browse, cx: &App| {
            let problem = self.problems[index].clone();
            // `validateFileName` and `validateBaseDirPath` give errors the component around the field, which draws no outline, and
            // the warning none, so that it gets the field.
            let warns = problem.as_ref().is_some_and(|(_, is_warning)| *is_warning);
            let outline = warns.then_some(Outline::Warning);
            let enabled = field.read(cx).is_enabled();
            // An error's popup is over that component too, which has no insets.
            let inset = if warns { FIELD_INSETS } else { 0. };
            let tooltip = self.tooltips[index].over(problem.filter(|_| enabled), field.focus_handle(cx), field.read(cx).text(), inset);
            (BrowseField::new(field.clone(), field_width, browse).near(&self.project).outline(outline), tooltip)
        };
        let cell = |(field, tooltip)| Cell::field(div().relative().child(field).child(tooltip), field_width);
        // `TextFieldWithBrowseButton` completes any path before it gets a chooser of its own.
        let (file, tooltip) = field(0, &self.file, Browse::Any, cx);
        let (name, project) = (self.file.clone(), self.project.clone());
        let file = file.on_browse(move |window, cx| browse_field::choose_new_path(&name, &project, window, cx));
        let base = field(1, &self.base, Browse::Folder, cx);
        let reverse = {
            let (this, label) = (this.clone(), control_text(VCS, "create.patch.reverse.checkbox", &[], cx));
            let width = CheckBox::width(&label, window, cx);
            let toggled = move |checked, _: &mut Window, cx: &mut App| {
                let set = |this: &mut Self, cx: &mut Context<Self>| {
                    this.reverse = checked;
                    cx.notify();
                };
                this.update(cx, set).ok();
            };
            Cell::checkbox(CheckBox::new("patch-reverse", label, self.reverse).on_toggle(toggled), width)
        };
        let charset_width = self.charset.read(cx).natural_width(window, cx).min(field_width);
        self.charset.update(cx, |charset, _| charset.set_width(charset_width));
        vec![
            Row::headed(radio("patch-to-file", "create.patch.file.path", false, cx), vec![cell((file, tooltip))]),
            Row::new(vec![radio("patch-to-clipboard", "create.patch.to.clipboard", true, cx)]),
            Row::labeled(control_text(VCS, "patch.creation.base.path.field", &[], cx), vec![cell(base)]).top_gap(SMALL_ROW_GAP),
            Row::new(vec![reverse]),
            Row::labeled(control_text(VCS, "create.patch.encoding", &[], cx), vec![Cell::combo(self.charset.clone(), charset_width)]),
        ]
    }

    fn size_with(&self, field_width: f32, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let (_, width, height) = layout_dialog(self.rows(field_width, window, cx), window, cx);
        size(width, height)
    }

    pub fn preferred_size(&self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        self.size_with(form::field_width(COLUMNS_LARGE, window, cx), window, cx)
    }

    pub fn minimum_size(&self, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        self.size_with(combo_box::minimum_width(cx), window, cx)
    }
}

impl Render for PatchSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: Size<gpui::Pixels>, window, cx| {
            // The fields take what the window has more or less than its content wants.
            let preferred = this.preferred_size(window, cx);
            let width = form::field_width(COLUMNS_LARGE, window, cx) + f32::from(area.width) - preferred.width;
            let (form, _, _) = layout_dialog(this.rows(width, window, cx), window, cx);
            div().size_full().child(form)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_changes::{self, CommitChanges};
    use std::process::Command;

    struct TestRepository {
        folder: tempfile::TempDir,
        repository: crate::git::Repository,
        executor: gpui::ForegroundExecutor,
    }

    impl TestRepository {
        fn new(cx: &mut gpui::TestAppContext) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let git = |args: &[&str]| assert!(Command::new("git").current_dir(folder.path()).args(args).status().unwrap().success());
            git(&["init", "-q", "-b", "main"]);
            for (key, value) in [
                ("user.name", "T"),
                ("user.email", "t@example.com"),
                ("commit.gpgsign", "false"),
                ("core.hooksPath", "/dev/null"),
                ("core.autocrlf", "false"),
            ] {
                git(&["config", key, value]);
            }
            let repository = cx.update(|cx| crate::git::Repository::in_folder(MachinePath::new(folder.path()), cx));
            Self { folder, repository, executor: cx.foreground_executor().clone() }
        }

        fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git").current_dir(self.folder.path()).args(args).output().unwrap();
            assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        fn put(&self, path: &str, content: impl AsRef<[u8]>) {
            let path = self.repository.root().join(path);
            std::fs::create_dir_all(path.parent().unwrap().as_local().unwrap()).unwrap();
            std::fs::write(path.as_local().unwrap(), content).unwrap();
        }

        fn remove(&self, path: &str) {
            std::fs::remove_file(self.repository.root().join(path).as_local().unwrap()).unwrap();
        }

        fn commit(&self, message: &str) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", message]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// The changes of commits, the newest first, as the log gives them.
        fn changes(&self, commits: &[&str]) -> Vec<ChangeRequest> {
            let changes = commits.iter().map(|hash| {
                let parents: Vec<String> = self.git(&["log", "-1", "--format=%P", hash]).split_whitespace().map(str::to_owned).collect();
                self.executor.block_on(CommitChanges::read(&self.repository, hash, &parents)).unwrap().own
            });
            let changes = log_changes::collect_changes(&changes.collect::<Vec<_>>());
            changes.iter().map(|change| ChangeRequest::revisions(self.repository.root(), change)).collect()
        }

        fn patch(&self, changes: &[ChangeRequest], reverse: bool) -> String {
            let root = self.repository.root();
            patch::write(
                &self.executor.block_on(build(&self.repository, changes, &LocalTexts::default(), root, reverse)).unwrap(),
                Some("A message"),
            )
        }

        /// The tree that git makes of a commit's files with a patch.
        fn applied(&self, commit: &str, text: &str) -> String {
            self.git(&["reset", "-q", "--hard", commit]);
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), text).unwrap();
            self.git(&["apply", "--index", file.path().to_str().unwrap()]);
            self.git(&["write-tree"])
        }

        fn tree(&self, commit: &str) -> String {
            self.git(&["rev-parse", &format!("{commit}^{{tree}}")])
        }
    }

    #[gpui::test]
    fn git_applies_the_patches(cx: &mut gpui::TestAppContext) {
        let test = TestRepository::new(cx);
        let rows: String = (1..=30).map(|row| format!("row {row}\n")).collect();
        test.put("changed.txt", &rows);
        test.put("old name.txt", &rows);
        test.put("moved.txt", rows.replace("row", "line"));
        test.put("gone.txt", "one\ntwo\n");
        test.put("empty.txt", "");
        test.put("end.txt", "a\nb");
        test.put("a.bin", (0..=255).cycle().take(700).collect::<Vec<u8>>());
        test.put("gone.bin", [0, 1, 2]);
        let first = test.commit("First");
        test.put("changed.txt", rows.replace("row 4\n", "row four\nmore\n").replace("row 25\n", ""));
        test.remove("old name.txt");
        test.put("folder/new name.txt", rows.replace("row 9\n", "row nine\n"));
        test.remove("moved.txt");
        test.put("folder/moved.txt", rows.replace("row", "line"));
        test.remove("gone.txt");
        test.remove("empty.txt");
        test.put("end.txt", "a\nb\nc");
        test.put("new.txt", "é 漢字\nlast");
        test.put("new empty.txt", "");
        test.put("a.bin", (0..=255).rev().cycle().take(500).collect::<Vec<u8>>());
        test.remove("gone.bin");
        test.put("new.bin", [3, 0, 4]);
        let second = test.commit("Second");

        let changes = test.changes(&[&second]);
        // The empty file is renamed too, as git sees it.
        assert_eq!(changes.len(), 10);
        assert_eq!(test.applied(&first, &test.patch(&changes, false)), test.tree(&second));
        assert_eq!(test.applied(&second, &test.patch(&changes, true)), test.tree(&first));
    }

    #[gpui::test]
    fn several_commits_make_one_patch(cx: &mut gpui::TestAppContext) {
        let test = TestRepository::new(cx);
        test.put("a.txt", "1\n2\n3\n");
        test.put("b.txt", "b\n");
        let base = test.commit("Base");
        test.git(&["checkout", "-q", "-b", "side"]);
        test.put("side.txt", "side\n");
        let side = test.commit("Side");
        test.git(&["checkout", "-q", "main"]);
        test.put("a.txt", "1\ntwo\n3\n");
        test.put("passing.txt", "gone soon\n");
        let one = test.commit("One");
        test.remove("passing.txt");
        test.put("a.txt", "1\ntwo\n3\n4\n");
        let two = test.commit("Two");
        test.git(&["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
        let merge = test.git(&["rev-parse", "HEAD"]);

        // The merge itself changes nothing, and its branch isn't taken twice.
        assert!(test.changes(&[&merge]).is_empty());
        let changes = test.changes(&[&merge, &two, &one, &side]);
        assert_eq!(changes.len(), 2);
        assert_eq!(test.applied(&base, &test.patch(&changes, false)), test.tree(&merge));
    }

    #[gpui::test]
    fn local_changes_take_the_texts_of_documents(cx: &mut gpui::TestAppContext) {
        let test = TestRepository::new(cx);
        let root = test.repository.root().to_path_buf();
        test.put("a.txt", "1\n2\n");
        test.put("b.txt", "b\n");
        test.commit("First");
        test.put("a.txt", "1\n2\n3\n");
        let head = test.repository.here().resolve("HEAD").unwrap();
        let change = |name: &str| ChangeRequest {
            before: Some((Revision::Commit(head.clone()), root.join(name))),
            after: Some((Revision::Local, root.join(name))),
            ..ChangeRequest::unversioned(&root, &root.join(name))
        };
        let changes = [change("a.txt"), change("b.txt")];
        let mut texts = LocalTexts::default();
        texts.open.insert(root.join("a.txt"), "1\n2\n3\nnot saved\n".to_owned());
        let build = |texts: &LocalTexts| test.executor.block_on(build(&test.repository, &changes, texts, &root, false)).unwrap();
        // A file without changes has no patch.
        assert_eq!(build(&texts).len(), 1);
        let text = patch::write(&build(&texts), None);
        assert!(text.contains("+3\n+not saved\n"), "{text}");
        assert!(text.contains(&format!("--- a/a.txt\t(revision {head})\n+++ b/a.txt\t(date ")), "{text}");
        // What is ticked goes before the whole file, and first.
        texts.partial.insert(root.join("b.txt"), "b\nticked\n".to_owned());
        let patches = build(&texts);
        assert_eq!(patches.iter().map(|patch| patch.names[1].as_str()).collect::<Vec<_>>(), ["b.txt", "a.txt"]);
    }

    #[test]
    fn names_for_the_file() {
        assert_eq!(file_name_of("Add files: of *all* kinds?"), "Add_files__of__all__kinds_");
        let folder = tempfile::tempdir().unwrap();
        let name = |message: &str| {
            suggested_file(MachinePath::new(folder.path()), message, crate::test_support::is_there)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(name(""), "unnamed.patch");
        std::fs::write(folder.path().join("Fix_it.patch"), "").unwrap();
        assert_ne!(name("Fix it"), "Fix_it.patch");
        assert!(name(&"long ".repeat(50)).len() <= MAX);
    }
}
