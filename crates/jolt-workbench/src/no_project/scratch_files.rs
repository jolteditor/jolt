//! The scratch files on this computer's home: the last changed ones.

use std::time::UNIX_EPOCH;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Task, div, px,
};
use jolt_ui::link_label::LinkLabel;
use jolt_ui::{ActiveTheme as _, icon};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::rows::{self, HEADER_HEIGHT, ROW_HEIGHT, RowLook, USED_WIDTH, text};
use super::table::{BUTTONS_WIDTH, ICON, LEAST_NAME, used_text};
use super::{GAP, NoProject, PADDING};
use crate::project_files::Entry;
use crate::{projects_window, scratches};

/// How many show.
const SHOWN: usize = 3;

#[derive(Clone, Debug, PartialEq)]
struct ScratchFile {
    path: MachinePathBuf,
    /// The folder that it is in among the scratch files, if it is in one.
    folder: Option<SharedString>,
    /// In seconds since the epoch.
    changed: i64,
}

pub(super) struct ScratchFiles {
    last: Vec<ScratchFile>,
    _read: Task<()>,
}

impl Default for ScratchFiles {
    fn default() -> Self {
        Self { last: Vec::new(), _read: Task::ready(()) }
    }
}

/// The ones of `files` changed last, that first. They are under `root`.
fn last_changed(files: Vec<Entry>, root: &MachinePath) -> Vec<ScratchFile> {
    let changed = |file: &Entry| Some(file.details?.modified.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64);
    let mut files: Vec<_> = files.into_iter().filter_map(|file| Some((changed(&file)?, file.path))).collect();
    files.sort_by_key(|(changed, _)| std::cmp::Reverse(*changed));
    files.truncate(SHOWN);
    let folder =
        |path: &MachinePath| Some(path.parent()?.strip_prefix(root).ok()?.display().to_string()).filter(|folder| !folder.is_empty());
    files.into_iter().map(|(changed, path)| ScratchFile { folder: folder(&path).map(Into::into), path, changed }).collect()
}

impl NoProject {
    /// Looks for the scratch files again while they show.
    pub(super) fn read_scratches(&mut self, cx: &mut Context<Self>) {
        let Some(root) = crate::project_view::scratch_dir().filter(|_| self.shows_home()) else { return };
        let read = scratches::files(cx);
        self.scratches._read = cx.spawn(async move |this, cx| {
            let last = last_changed(read.await, &root);
            this.update(cx, |this, cx| {
                if this.scratches.last != last {
                    this.scratches.last = last;
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// How high they are, with the room before them.
    pub(super) fn scratches_height(&self) -> f32 {
        let count = self.scratches.last.len();
        if count == 0 { 0. } else { GAP + HEADER_HEIGHT + ROW_HEIGHT * count as f32 }
    }

    /// The files, `room` wide, if there are any.
    pub(super) fn render_scratches(&self, room: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.scratches.last.is_empty() {
            return None;
        }
        // As the table's columns.
        let mut room = room - 2. * PADDING - LEAST_NAME - rows::COLUMN_GAP - BUTTONS_WIDTH;
        let has_time = rows::takes_column(&mut room, USED_WIDTH);
        let theme = cx.theme();
        let look = RowLook::new(false, false, theme);
        let lines = self.scratches.last.iter().enumerate().map(|(index, file)| {
            let name: SharedString = file.path.file_name().unwrap_or_default().to_string_lossy().into_owned().into();
            let opened = file.path.clone();
            let picture = icon(crate::file_type::file_icon_for(&file.path)).size(px(16.));
            let name = div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().w(px(ICON as f32)).flex().justify_center().child(picture))
                .child(text(name))
                .children(file.folder.clone().map(|folder| text(folder).text_color(look.muted)));
            look.row(("scratch-row", index), theme)
                .on_click(move |_, _, cx| projects_window::show_scratch_file(opened.clone(), cx))
                .child(name)
                .when(has_time, |row| row.child(look.cell(USED_WIDTH).child(text(used_text(file.changed)))))
                .child(div().flex_none().w(px(BUTTONS_WIDTH)))
        });
        let head = div()
            .h(px(HEADER_HEIGHT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .justify_between()
            .child(div().font_weight(FontWeight::BOLD).child(scratches::PLACE))
            .child(LinkLabel::new("all-scratches", "Show All").action().on_click(|_, _, cx| projects_window::show_scratch(cx)));
        Some(div().flex().flex_col().child(head).children(lines).into_any_element())
    }

    /// The files, for the debug port.
    pub(super) fn describe_scratches(&self) -> impl Iterator<Item = String> + '_ {
        self.scratches.last.iter().map(|file| {
            let name = file.path.file_name().unwrap_or_default().to_string_lossy();
            let folder = file.folder.as_ref().map(|folder| format!(" {folder}")).unwrap_or_default();
            format!("scratch {name}{folder}\t{}", used_text(file.changed))
        })
    }
}

#[cfg(test)]
mod tests {
    use jolt_protocol::FileDetails;

    use super::*;

    #[test]
    fn the_last_changed_come_first() {
        let root = MachinePath::new("/scratches");
        let file = |name: &str, changed: Option<u64>| {
            let modified = |seconds| UNIX_EPOCH + std::time::Duration::from_secs(seconds);
            let details = changed.map(|seconds| FileDetails { size: 0, modified: modified(seconds) });
            Entry { path: root.join(name), is_folder: false, is_link: false, is_excluded: false, contents: None, details }
        };
        let files = vec![
            file("a.txt", Some(20)),
            file("b.py", Some(40)),
            file("sub/c.sh", Some(30)),
            file("d.md", Some(10)),
            file("unknown", None),
        ];
        let last = last_changed(files, root);
        let shown: Vec<_> = last.iter().map(|file| (file.path.file_name().unwrap().to_str().unwrap(), file.folder.as_deref())).collect();
        assert_eq!(shown, [("b.py", None), ("c.sh", Some("sub")), ("a.txt", None)]);
        assert_eq!(last[0].changed, 40);
    }
}
