// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/documentation/DocumentationManager.java (generateFileDoc).

//! What quick documentation tells of a file: its path, size, type and dates.

use std::time::SystemTime;

use gpui::{App, AppContext as _, Task};
use jolt_git::FileStatus;
use jolt_protocol::DescribeFile;
use jolt_ui::ActiveTheme as _;
use jolt_ui::documentation_pane::{Detail, Documentation, Location};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::MachinePath;

use crate::file_statuses::{self, FileStatuses, PathStatus};
use crate::workers;

/// The documentation of the file at `path` of the project in `root`; none of a folder.
pub(crate) fn of(path: &MachinePath, root: &MachinePath, cx: &mut App) -> Task<Option<Documentation>> {
    let label = |key: &str| ActionTexts::message("messages.CodeInsightBundle", &format!("documentation.file.{key}.label"), &[], cx);
    let detail = |key: &str, value: String| Detail { label: label(key).unwrap_or_default().to_string(), value, color: None };
    let kind = crate::file_type::of_file(path);
    let kind = if kind.is_binary() || kind.display_name == kind.language_name() {
        kind.display_name.to_owned()
    } else {
        format!("{} ({})", kind.display_name, kind.language_name())
    };
    // `getVcsStatus`.
    let status = FileStatuses::of(path, cx).map(|status| Detail {
        color: Some(file_statuses::status_color(status, cx.theme())),
        ..detail("vcs.status", status_name(status, cx))
    });
    let (size, kind) = (detail("size", String::new()), detail("type", kind));
    let (modified, created) = (detail("modification.datetime", String::new()), detail("creation.datetime", String::new()));
    let location = path.starts_with(root).then(|| Location {
        icon: "expui/nodes/module.svg".into(),
        text: root.file_name().unwrap_or_default().to_string_lossy().into_owned().into(),
    });
    let described = workers::ask(root, |_| DescribeFile { path: workers::folder(path) }, cx);
    let path = path.to_owned();
    cx.background_spawn(async move {
        let file = described.await??;
        let time = file.modified;
        // As Java has it where the system doesn't tell.
        let first = file.created.unwrap_or(time);
        let details = [
            status,
            Some(Detail { value: crate::project_view::file_size(file.size), ..size }),
            Some(kind),
            Some(Detail { value: date(time), ..modified }),
            Some(Detail { value: date(first), ..created }),
        ];
        let definition = Some(path.to_string_lossy().into_owned());
        Some(Documentation { definition, details: details.into_iter().flatten().collect(), location, ..Documentation::default() })
    })
}

/// `FileStatus.getText`.
fn status_name(status: PathStatus, cx: &App) -> String {
    let key = match status {
        PathStatus::Changed(FileStatus::Modified) => "modified",
        PathStatus::Changed(FileStatus::Added) => "added",
        PathStatus::Changed(FileStatus::Deleted) => "deleted",
        PathStatus::Changed(FileStatus::Conflict) => "merged.with.conflicts",
        PathStatus::Unversioned => "unknown",
        PathStatus::Ignored => "ignored",
    };
    ActionTexts::message("messages.PlatformEditorBundle", &format!("file.status.name.{key}"), &[], cx).unwrap_or_default().to_string()
}

fn date(time: SystemTime) -> String {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    jolt_ui::date_format::date_time(seconds)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use jolt_util::machine_path::MachinePathBuf;

    use super::*;

    #[gpui::test]
    async fn a_file_has_its_size_type_and_dates(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        let file = MachinePathBuf::from(folder.path().join("notes.txt"));
        std::fs::write(&file.as_local().unwrap(), "x".repeat(1234)).expect("a file");
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let found = cx.update(|cx| of(&file, MachinePath::new(folder.path()), cx)).await.expect("documentation");
        assert_eq!(found.definition.as_deref(), file.to_str());
        let values: Vec<_> = found.details.iter().map(|detail| detail.value.as_str()).collect();
        assert_eq!((values.len(), &values[..2]), (4, &["1.23 kB", "Plain text"][..]));
        assert_eq!(found.location.expect("a location").text.as_ref(), folder.path().file_name().unwrap().to_str().unwrap());
        assert_eq!(cx.update(|cx| of(MachinePath::new(folder.path()), MachinePath::new(folder.path()), cx)).await, None);
        let elsewhere = cx.update(|cx| of(&file, MachinePath::new("/elsewhere"), cx)).await;
        assert_eq!(elsewhere.expect("documentation").location, None);
    }
}
