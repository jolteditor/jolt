// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/MemoryDiskConflictResolver.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/LineSeparatorPanel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/EncodingPanel.java
// - platform/configuration-store-impl/src/SaveAndSyncHandlerImpl.kt
// - platform/platform-impl/src/com/intellij/ide/actions/SaveAllAction.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/ToggleReadOnlyAttributePanel.kt
// - platform/platform-impl/src/com/intellij/ui/docking/impl/DockWindow.kt

use super::*;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use storage::{Failure, FileState, Journal};

pub(super) fn recovery_dir(root: &Path) -> Option<PathBuf> {
    let mut hash = DefaultHasher::new();
    root.hash(&mut hash);
    Some(jolt_settings::config_dir()?.join("recovery").join(format!("{:016x}", hash.finish())))
}

impl EditorTab {
    pub(super) fn attach(&mut self, cx: &App) {
        if self.file.is_none()
            && let TabContent::Editor(ed) = &self.content
        {
            self.file = Some(FileState::new(ed.read(cx).document().clone()));
        }
    }
    pub(super) fn dirty(&self) -> bool {
        self.file.as_ref().is_some_and(|s| s.dirty)
    }
    pub(super) fn record(&mut self, dir: Option<&Path>, cx: &App) {
        let (Some(state), TabContent::Editor(ed)) = (&mut self.file, &self.content) else { return };
        let doc = ed.read(cx).document();
        state.changed(doc);
        if state.dirty
            && let Some(dir) = dir
        {
            let recovery = state.recovery.clone();
            let revision = recovery.next();
            let (dir, path, format, doc) = (dir.to_owned(), self.path.clone(), state.format, doc.clone());
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = recovery.store(revision, &dir, &path, format, &doc) {
                        log::warn!("Cannot save recovery snapshot: {e}");
                    }
                })
                .detach();
        }
    }
}

impl EditorArea {
    /// DockWindow creates a child status bar with its own currentFileEditorFlow.
    pub(crate) fn status_widgets(&self, side: Option<usize>, cx: &App) -> Vec<crate::status_bar::Widget> {
        use crate::status_bar::Widget;
        let index = match side {
            Some(n) => self.selected(n),
            None => self.active,
        };
        let Some(tab) = index.and_then(|i| self.tabs.get(i)) else { return vec![] };
        let content = side.and_then(|side| tab.mirrors.get(&side)).unwrap_or(&tab.content);
        let position = match content {
            TabContent::Editor(editor) => editor.read(cx).position_text(),
            TabContent::Notice(_) => String::new(),
        };
        let fmt = tab.file.as_ref().map(|s| s.format).unwrap_or_default();
        let mut widgets = vec![
            Widget::Position(position.into()),
            Widget::Endings(fmt.endings.label()),
            Widget::Encoding(fmt.encoding.label()),
            Widget::Indent("4 spaces"),
        ];
        if let Some(stamp) = tab.stamp {
            widgets.push(Widget::ReadOnly(stamp.readonly));
        }
        widgets
    }

    pub(crate) fn toggle_read_only(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.window_index(window) else { return };
        // ToggleReadOnlyAttributePanel saves pending edits before locking the file.
        if !self.save_all(false, window, cx) {
            return;
        }
        let tab = &mut self.tabs[index];
        if let Err(err) = storage::toggle_read_only(&tab.path) {
            AlertDialog::show(
                AlertOptions {
                    title: "Error".into(),
                    message: err.to_string().into(),
                    default: 0,
                    options: vec!["OK".into()],
                    icon: AlertIcon::Error,
                    help: false,
                    do_not_ask: None,
                },
                window,
                |_, _| {},
                cx,
            );
        }
        tab.stamp = stamp(&tab.path);
        cx.notify();
    }

    pub(crate) fn recover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = &self.recovery_dir else { return };
        for (path, doc, journal) in Journal::load(dir) {
            if storage::read(&path).ok().flatten().is_some_and(|bytes| bytes == doc.format.encode(&doc)) {
                journal.delete();
                continue;
            }
            if self.tabs.iter().any(|tab| tab.path == path && tab.dirty()) {
                continue;
            }
            self.open_at_path(path, OpenMode::Select, window, cx);
            let index = self.active.unwrap();
            let tab = &mut self.tabs[index];
            tab.content = Self::build_content(Opened::Text(doc.clone()), window, cx);
            for side in std::mem::take(&mut tab.mirrors).into_keys() {
                tab.mirror(side, window, cx);
            }
            let mut state = FileState::new(doc);
            state.recovered = true;
            state.dirty = true;
            state.recovery = Arc::new(storage::Recovery::resume(journal));
            tab.file = Some(state);
            if let TabContent::Editor(ed) = &tab.content {
                ed.update(cx, |ed, cx| ed.information_hint("Recovered unsaved changes. Review before saving.", cx));
            }
            self.activate(index, window, cx);
        }
    }

    /// The files whose editors have unsaved changes.
    pub(crate) fn unsaved_paths(&self) -> Vec<PathBuf> {
        self.tabs.iter().filter(|tab| tab.dirty()).map(|tab| tab.path.clone()).collect()
    }

    pub(crate) fn save_all(&mut self, automatic: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.prompting {
            return false;
        }
        let mut ok = true;
        for i in 0..self.tabs.len() {
            if automatic && self.tabs[i].file.as_ref().is_some_and(|s| s.recovered) {
                continue;
            }
            ok &= self.save_one(i, None, window, cx);
        }
        ok
    }

    // An explicit conflict resolution authorizes replacing only the version the user saw.
    pub(super) fn save_one(&mut self, i: usize, approved: Option<Option<Vec<u8>>>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get_mut(i) else { return false };
        if !tab.dirty() {
            return true;
        }
        let (Some(state), TabContent::Editor(ed)) = (&mut tab.file, &tab.content) else { return false };
        let doc = ed.read(cx).document().clone();
        let bytes = state.format.encode(&doc);
        let result = if state.recovered && approved.is_none() {
            storage::read(&tab.path).map_err(Failure::Write).and_then(|current| Err(Failure::Conflict(current)))
        } else {
            let expected = approved.unwrap_or_else(|| Some(state.original.encode(&state.saved)));
            storage::write(&tab.path, expected.as_deref(), &bytes)
        };
        if let Err(error) = result {
            self.warn(i, error, window, cx);
            return false;
        }
        state.saved = doc;
        state.original = state.format;
        state.recovered = false;
        state.dirty = false;
        state.clear();
        tab.stamp = stamp(&tab.path);
        cx.emit(EditorAreaEvent::Saved);
        cx.notify();
        true
    }

    fn warn(&mut self, i: usize, error: Failure, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        let tab = &self.tabs[i];
        let TabContent::Editor(ed) = &tab.content else { return };
        let snapshot = ed.read(cx).document().clone();
        let path = tab.path.clone();
        let (title, message, options, approved) = match error {
            Failure::Conflict(current) => {
                let (message, keep) = if current.is_none() {
                    ("The file has been deleted from disk.", "Recreate File")
                } else if tab.file.as_ref().unwrap().recovered {
                    ("The recovered document differs from the file on disk.", "Keep Memory Changes")
                } else {
                    ("Changes have been made to this file both in memory and on disk.", "Keep Memory Changes")
                };
                (
                    "File Cache Conflict",
                    message.to_owned(),
                    vec![if current.is_none() { "Discard Changes" } else { "Load File System Changes" }, keep, "Cancel"],
                    Some(current),
                )
            }
            Failure::Write(err) => ("Cannot Save File", err.to_string(), vec!["Discard Changes", "Cancel"], None),
        };
        let weak = cx.weak_entity();
        let handle = window.window_handle();
        self.prompting = true;
        AlertDialog::show(
            AlertOptions {
                title: title.into(),
                message: format!("{}\n{}", path.display(), message).into(),
                default: options.len() - 1,
                options: options.into_iter().map(Into::into).collect(),
                icon: AlertIcon::Warning,
                help: false,
                do_not_ask: None,
            },
            window,
            move |choice, cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.prompting = false;
                        let Some(index) = this.tabs.iter().position(|t| {
                            t.path == path && matches!(&t.content,TabContent::Editor(e) if Arc::ptr_eq(e.read(cx).document(),&snapshot))
                        }) else {
                            return;
                        };
                        match choice {
                            Some(0) => {
                                this.tabs[index].file.as_mut().unwrap().clear();
                                if !path.exists() {
                                    this.close(index, cx);
                                    this.focus_active(window, cx);
                                } else {
                                    this.replace(index, window, cx);
                                }
                            }
                            Some(1) if approved.is_some() => {
                                this.save_one(index, approved, window, cx);
                            }
                            _ => {}
                        }
                    })
                });
            },
            cx,
        );
    }

    fn replace(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[index];
        let (focused, offset) = match &tab.content {
            TabContent::Editor(ed) => (ed.focus_handle(cx).is_focused(window), ed.read(cx).caret_offset()),
            _ => (false, 0),
        };
        tab.stamp = stamp(&tab.path);
        tab.content = Self::load(&tab.path, window, cx);
        tab.file = None;
        tab.attach(cx);
        for side in std::mem::take(&mut tab.mirrors).into_keys() {
            tab.mirror(side, window, cx);
        }
        if let TabContent::Editor(ed) = &tab.content {
            if offset > 0 {
                ed.update(cx, |ed, cx| {
                    let pos = offset.min(ed.document().len_chars());
                    ed.select_range(pos, pos, cx);
                });
            }
            if focused {
                window.focus(&ed.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn synchronize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files(&[], true, window, cx);
    }

    pub(crate) fn reload(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_files(paths, false, window, cx);
    }

    fn refresh_files(&mut self, paths: &[PathBuf], force: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompting {
            return;
        }
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            if !paths.is_empty() && !paths.iter().any(|p| tab.path.starts_with(p)) {
                continue;
            }
            let current = stamp(&tab.path);
            if current.map(|s| s.readonly) != tab.stamp.map(|s| s.readonly) {
                cx.notify();
            }
            if !force && current == tab.stamp {
                continue;
            }
            if let Some(state) = &tab.file {
                let Ok(bytes) = storage::read(&tab.path) else { continue };
                if bytes.as_deref() == Some(&state.original.encode(&state.saved)) {
                    self.tabs[index].stamp = current;
                    continue;
                }
                if state.dirty {
                    self.tabs[index].stamp = current;
                    self.warn(index, Failure::Conflict(bytes), window, cx);
                    break;
                }
            }
            if current.is_some() {
                self.replace(index, window, cx);
            }
        }
        self.close_missing(cx);
    }
}

impl EditorArea {
    pub(crate) fn format_menu(&mut self, lines: bool, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_editor::document::{Encoding, Endings, FileFormat};
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
        let Some(index) = self.window_index(window) else { return };
        let tab = &self.tabs[index];
        let Some(file) = &tab.file else { return };
        let path = tab.path.clone();
        let fmt = file.format;
        // ChangeLineSeparators in PlatformActions.xml, with ApplicationBundle's combobox.crlf labels.
        let (title, options): (_, Vec<_>) = if lines {
            (
                "Line Separator",
                [
                    (Endings::Crlf, r"CRLF - Windows (\r\n)"),
                    (Endings::Lf, r"LF - Unix and macOS (\n)"),
                    (Endings::Cr, r"CR - Classic Mac OS (\r)"),
                ]
                .into_iter()
                .map(|(endings, label)| (label, FileFormat { endings, ..fmt }))
                .collect(),
            )
        } else {
            (
                "File Encoding",
                [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be]
                    .into_iter()
                    .map(|encoding| (encoding.label(), FileFormat { encoding, ..fmt }))
                    .collect(),
            )
        };
        let entries = options.iter().filter(|(_, f)| *f != fmt).map(|(label, _)| ListEntry::Item(ListItem::new(*label, *label))).collect();
        let style = ListStyle { above: Some(origin.y.into()), ..Default::default() };
        ContextMenu::show_list_with(
            self,
            |this| &mut this.context_menu,
            Some(title.into()),
            entries,
            origin,
            style,
            move |this, id, window, cx| {
                let Some((_, new)) = options.iter().find(|(label, _)| *label == id.as_ref()) else { return };
                let Some(tab) = this.tabs.get_mut(index).filter(|t| t.path == path) else { return };
                let Some(state) = &mut tab.file else { return };
                state.format = *new;
                tab.preview = false;
                tab.record(this.recovery_dir.as_deref(), cx);
                this.save_one(index, None, window, cx);
                cx.notify();
            },
            window,
            cx,
        );
    }
}
