// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/ProjectViewDropTarget.java
// - platform/lang-impl/src/com/intellij/refactoring/copy/CopyFilesOrDirectoriesHandler.java
// - platform/diff-impl/src/com/intellij/diff/actions/CompareFilesAction.java
// - platform/diff-impl/src/com/intellij/openapi/diff/impl/dir/DirDiffTableModel.java

use super::*;
use jolt_ui::{
    input_popup::{InputMessage, InputPopup},
    list_popup::{ListEntry, ListItem},
    popup_menu::ContextMenu,
};
use std::{collections::BTreeMap, fs, io};

fn copy_tree(src: &Path, dest: &Path) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    if meta.is_file() {
        fs::copy(src, dest)?;
    } else if meta.is_dir() {
        fs::create_dir(dest)?;
        for entry in fs::read_dir(src)? {
            let e = entry?;
            copy_tree(&e.path(), &dest.join(e.file_name()))?;
        }
        fs::set_permissions(dest, meta.permissions())?;
    } else {
        return Err(io::Error::other("Cannot copy symbolic links or special files"));
    }
    Ok(())
}
fn transfer(src: &Path, dest: &Path, cut: bool) -> io::Result<()> {
    let parent = dest.parent().ok_or_else(|| io::Error::other("Missing destination directory"))?.canonicalize()?;
    if dest.try_exists()? || dest.is_symlink() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "Destination already exists"));
    }
    if src.is_dir() && parent.starts_with(src.canonicalize()?) {
        return Err(io::Error::other("Cannot put a folder inside itself"));
    }
    let stage;
    let source = if cut {
        src.to_owned()
    } else {
        stage = tempfile::tempdir_in(parent)?;
        let path = stage.path().join("copy");
        copy_tree(src, &path)?;
        path
    };
    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        renameat_with(CWD, source, CWD, dest, RenameFlags::NOREPLACE)?;
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    fs::rename(source, dest)?;
    Ok(())
}

fn directory_diff(left: &Path, right: &Path) -> io::Result<Vec<(String, PathBuf, PathBuf)>> {
    fn walk(root: &Path, here: &Path, side: usize, files: &mut BTreeMap<PathBuf, [bool; 2]>) -> io::Result<()> {
        for item in fs::read_dir(here)? {
            let entry = item?;
            let p = entry.path();
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let ty = entry.file_type()?;
            if ty.is_dir() {
                walk(root, &p, side, files)?;
            } else if ty.is_file() {
                files.entry(p.strip_prefix(root).unwrap().to_owned()).or_default()[side] = true;
            }
        }
        Ok(())
    }
    let mut files = BTreeMap::new();
    walk(left, left, 0, &mut files)?;
    walk(right, right, 1, &mut files)?;
    let mut result = vec![];
    for (rel, present) in files {
        let a = left.join(&rel);
        let b = right.join(&rel);
        let label = match present {
            [true, false] => "Only left",
            [false, true] => "Only right",
            _ => {
                if same(&a, &b)? {
                    continue;
                }
                "Changed"
            }
        };
        result.push((format!("{}   {label}", rel.display()), a, b));
    }
    Ok(result)
}
fn same(a: &Path, b: &Path) -> io::Result<bool> {
    use io::{BufRead, BufReader};
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (BufReader::new(fs::File::open(a)?), BufReader::new(fs::File::open(b)?));
    loop {
        let (x, y) = (a.fill_buf()?, b.fill_buf()?);
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.is_empty() && y.is_empty());
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}

impl Workbench {
    pub(super) fn drop_path(&mut self, src: &Path, target: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if src == self.root || !src.is_absolute() || !target.is_absolute() {
            return;
        }
        let dir = if target.is_dir() { target } else { target.parent().unwrap_or(target) };
        let Some(name) = src.file_name() else { return };
        let dest = dir.join(name);
        if dest == src {
            return;
        }
        let src = src.to_owned();
        let handle = window.window_handle();
        let weak = cx.weak_entity();
        use jolt_ui::alert_dialog::*;
        AlertDialog::show(
            AlertOptions {
                title: "Move".into(),
                message: format!("Move {} to {}?", name.to_string_lossy(), dir.display()).into(),
                options: vec!["Move".into(), "Cancel".into()],
                default: 0,
                icon: AlertIcon::Question,
                help: false,
                do_not_ask: None,
            },
            window,
            move |choice, cx| {
                if choice == Some(0) {
                    let _ = handle.update(cx, |_, window, cx| weak.update(cx, |this, cx| this.transfer_path(src, dest, true, window, cx)));
                }
            },
            cx,
        );
    }
    fn transfer_path(&mut self, src: PathBuf, dest: PathBuf, cut: bool, window: &mut Window, cx: &mut Context<Self>) {
        if src == self.root || !src.is_absolute() || !dest.is_absolute() {
            return;
        }
        if !self.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Asked, window, cx)) {
            return;
        }
        if cut && !dest.starts_with(&src) && src.starts_with(&self.root) && dest.starts_with(&self.root) {
            self.file_clipboard = None;
            // RefactoringBundle `move.title`.
            return self.relocate(src, dest, false, "Move".into(), window, cx);
        }
        let task = cx.background_spawn(async move {
            let result = transfer(&src, &dest, cut);
            (src, dest, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (src, dest, result) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(err) = result {
                    notify_error(window, "file.operation", "File operation failed", &err.to_string(), cx);
                    return;
                }
                if cut {
                    this.file_clipboard = None;
                    this.editors.update(cx, |ed, cx| ed.renamed(&src, &dest, cx));
                }
                this.project_view.update(cx, |view, cx| {
                    view.refresh(cx);
                    view.select(&dest, cx);
                });
                this.refresh_vcs(cx);
            });
        })
        .detach();
    }
    pub(super) fn file_operation(&mut self, id: &str, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let src = path.to_owned();
        match id {
            "$Copy" | "$Cut" => {
                self.file_clipboard = Some((src, id == "$Cut"));
            }
            "PasteGroup" | "$Paste" => {
                let Some((src, cut)) = self.file_clipboard.clone() else { return false };
                let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
                if let Some(name) = src.file_name() {
                    let dest = dir.join(name);
                    if dest == src && !cut {
                        return self.file_operation("CopyElement", &src, window, cx);
                    }
                    self.transfer_path(src, dest, cut, window, cx);
                }
            }
            "CopyElement" | "Move" | "CompareTwoFiles" => {
                let compare = id == "CompareTwoFiles";
                let cut = id == "Move";
                let title = if compare {
                    "Compare With"
                } else if cut {
                    "Move To"
                } else {
                    "Copy To"
                };
                let base = src.parent().unwrap_or(&self.root).to_owned();
                let source = src.clone();
                let target = move |value: &str| {
                    let p = base.join(value);
                    if !compare && p.is_dir() { p.join(source.file_name().unwrap_or_default()) } else { p }
                };
                let check = target.clone();
                let folder = src.is_dir();
                let popup = cx.new(|cx| {
                    InputPopup::new(
                        title,
                        false,
                        move |value| {
                            let p = check(value);
                            if value.trim().is_empty() {
                                Some(InputMessage::Error("Enter a path".into()))
                            } else if compare && !(if folder { p.is_dir() } else { p.is_file() }) {
                                Some(InputMessage::Error("Choose an existing path of the same type".into()))
                            } else if !compare && p.exists() {
                                Some(InputMessage::Error("Destination already exists".into()))
                            } else {
                                None
                            }
                        },
                        cx,
                    )
                });
                ContextMenu::show_input(
                    self,
                    |a| &mut a.context_menu,
                    popup,
                    move |this, value, window, cx| {
                        let dest = target(value.as_ref());
                        if compare {
                            this.compare_paths(src.clone(), dest, window, cx);
                        } else {
                            this.transfer_path(src.clone(), dest, cut, window, cx);
                        }
                    },
                    window,
                    cx,
                );
            }
            _ => return false,
        }
        true
    }
    fn compare_paths(&mut self, left: PathBuf, right: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !left.is_dir() {
            self.editors.update(cx, |ed, cx| ed.compare(left, right, window, cx));
            return;
        }
        let task = cx.background_spawn(async move { directory_diff(&left, &right) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let rows = match result {
                    Ok(rows) => rows,
                    Err(e) => {
                        notify_error(window, "diff.directory", "Cannot compare directories", &e.to_string(), cx);
                        return;
                    }
                };
                let mut entries: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .map(|(i, (label, _, _))| ListEntry::Item(ListItem::new(i.to_string(), label.clone())))
                    .collect();
                if rows.is_empty() {
                    entries.push(ListEntry::Item(ListItem::new("empty", "Contents are identical").enabled(false)))
                }
                let size = window.viewport_size();
                ContextMenu::show_list(
                    this,
                    |a| &mut a.context_menu,
                    Some("Compare Directories".into()),
                    entries,
                    gpui::point(size.width / 2., size.height / 2.),
                    move |this, id, window, cx| {
                        if let Ok(i) = id.parse::<usize>()
                            && let Some((_, a, b)) = rows.get(i)
                        {
                            if a.is_file() && b.is_file() {
                                this.compare_paths(a.clone(), b.clone(), window, cx);
                            } else {
                                this.open_file(if a.is_file() { a.clone() } else { b.clone() }, window, cx);
                            }
                        }
                    },
                    window,
                    cx,
                );
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_move_and_compare() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::write(a.join("f"), "one").unwrap();
        assert!(transfer(&a, &a.join("nested"), false).is_err());
        transfer(&a, &b, false).unwrap();
        assert!(directory_diff(&a, &b).unwrap().is_empty());
        fs::write(b.join("f"), "two").unwrap();
        assert_eq!(directory_diff(&a, &b).unwrap().len(), 1);
        assert!(transfer(&a, &b, true).is_err());
        assert_eq!(fs::read(b.join("f")).unwrap(), b"two");
        transfer(&a.join("f"), &b.join("new"), true).unwrap();
        assert_eq!(directory_diff(&a, &b).unwrap().len(), 2);
    }
}
