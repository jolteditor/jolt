// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/actions/ShowFilePathAction.java.

//! Navigate | File Path: a file and the folders it is in, any of which the system's file manager can show.

use gpui::{Context, Pixels, Point, SharedString, Window};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ContextMenu;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

pub(crate) const ACTION: &str = "ShowFilePath";

/// Where a popup about a file goes, in the window (`JBPopupFactory.guessBestPopupLocation`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PopupPlace {
    pub position: Point<Pixels>,
    /// Its bottom where it doesn't fit below `position`.
    pub above: Option<f32>,
}

impl PopupPlace {
    pub fn at(position: Point<Pixels>) -> Self {
        Self { position, above: None }
    }

    /// Below the caret, else above its line.
    pub fn at_caret(editor: &jolt_editor::Editor, cx: &gpui::App) -> Self {
        Self { position: editor.popup_position(cx), above: Some(editor.popup_line_top(cx).into()) }
    }
}

/// `VirtualFile.getPresentableName`: a root's is its path.
fn presentable_name(path: &MachinePath) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// For a tab without a file, `name` is all there is to show.
pub(crate) fn show<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut ContextMenu,
    path: &MachinePath,
    name: Option<&SharedString>,
    place: PopupPlace,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    // The system's file manager doesn't show the folders of a server.
    if path.as_local().is_none() {
        return;
    }
    let paths: Vec<MachinePathBuf> = path.ancestors().filter(|_| name.is_none()).map(MachinePath::to_path_buf).collect();
    let entry = |(index, path): (usize, &MachinePathBuf)| {
        let icon = if crate::files::is_folder(path, cx) { jolt_icons::expui::nodes::FOLDER } else { crate::file_type::file_icon_for(path) };
        ListEntry::Item(ListItem::new(index.to_string(), presentable_name(path)).icon(icon))
    };
    // `EmptyIcon.ICON_16`.
    let of_tab = name.map(|name| ListEntry::Item(ListItem::new("tab", name.clone()).icon(jolt_ui::list_popup::EMPTY_ICON)));
    let entries = of_tab.into_iter().chain(paths.iter().enumerate().map(entry)).collect();
    let title = Some(crate::context_menus::reveal_text().into());
    let style = ListStyle { above: place.above, ..Default::default() };
    let choose = move |_: &mut V, id: SharedString, _: &mut Window, cx: &mut Context<V>| {
        if let Some(path) = id.parse().ok().and_then(|index: usize| paths.get(index)) {
            crate::context_menus::reveal(path, cx);
        }
    };
    ContextMenu::show_list_with(view, menu, title, entries, place.position, style, choose, window, cx);
}
