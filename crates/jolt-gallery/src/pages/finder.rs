//! Lists side by side.

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Context, Entity, Focusable as _, Render, SharedString, Task, Window, div, px};
use jolt_ui::finder_panel::{FinderItem, FinderPanel, FinderPart, FinderSource};
use jolt_ui::grid_layout_manager::Rectangle;
use jolt_ui::gui_form;
use jolt_ui::text_metrics::centered;

use crate::gallery::{Content, say};
use crate::specimen::{Specimen, focusable, hovered, section, still};

const SIZE: gpui::Size<f32> = gpui::Size { width: 700., height: 180. };

/// What is in a folder of the example. The names of folders end in a slash.
fn names(folder: &str) -> &'static [&'static str] {
    match folder {
        "" => &["src/", "docs/", "empty/", "a folder with a name too long for the list/", "Cargo.toml", "README.md"],
        "src/" => &["bin/", "lib.rs", "main.rs"],
        "src/bin/" => &["gallery.rs", "jolt.rs"],
        "docs/" => &["architecture.md", "features.md"],
        "a folder with a name too long for the list/" => &["file.txt"],
        _ => &[],
    }
}

/// The folder at a path, and how high its rows are.
struct Folder(SharedString, Option<f32>);

/// A file's name in the middle.
struct File(SharedString);

impl Render for File {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = self.0.clone();
        jolt_ui::size_aware(move |size, window, cx| {
            let label = gui_form::label_size(&text, window, cx);
            let x = centered(size.width.into(), label.width as f32) as i32;
            let bounds = Rectangle { x, y: 0, width: label.width, height: f32::from(size.height) as i32 };
            gui_form::label(text.clone(), Some(bounds), cx).unwrap_or_else(|| gpui::Empty.into_any_element())
        })
    }
}

impl FinderSource for Folder {
    fn items(&self, _: &mut App) -> Task<Vec<FinderItem>> {
        let item = |name: &&'static str| {
            let is_folder = name.ends_with('/');
            FinderItem {
                id: (*name).into(),
                text: name.trim_end_matches('/').into(),
                icon: Some(if is_folder { "expui/nodes/folder.svg" } else { "expui/fileTypes/text.svg" }.into()),
                icon_tooltip: is_folder.then(|| "Folder".into()),
                tooltip: Some(format!("The file {name}").into()),
                has_children: is_folder,
                ..Default::default()
            }
        };
        Task::ready(names(&self.0).iter().map(item).collect())
    }

    fn right_component(&self, item: &FinderItem, _: &mut Window, cx: &mut App) -> FinderPart {
        if item.has_children {
            return FinderPart::List(Rc::new(Folder(format!("{}{}", self.0, item.id).into(), self.1)));
        }
        FinderPart::Component(cx.new(|_| File(item.text.clone())).into(), 0.)
    }

    fn row_height(&self, _: &App) -> Option<f32> {
        self.1
    }

    fn edit(&self, item: &FinderItem, _: &mut Window, cx: &mut App) {
        say(format!("Opened {}", item.text), cx);
    }
}

/// A panel with an item chosen in each of its first lists.
fn panel(path: &'static [usize], row_height: Option<f32>, window: &mut Window, cx: &mut App) -> Entity<FinderPanel> {
    let panel = cx.new(|cx| FinderPanel::new(Rc::new(Folder("".into(), row_height)), window, cx));
    let first = panel.downgrade();
    cx.spawn(async move |cx| {
        let mut next = first.upgrade()?;
        for &item in path {
            while next.read_with(cx, |panel, cx| panel.list().read(cx).row_count() == 0) {
                cx.background_executor().timer(Duration::from_millis(10)).await;
                first.upgrade()?;
            }
            next.update(cx, |panel, cx| panel.select(item, cx));
            if let Some(child) = next.read_with(cx, |panel, _| panel.child().cloned()) {
                next = child;
            }
        }
        Some(())
    })
    .detach();
    panel
}

pub fn finder(window: &mut Window, cx: &mut App) -> Content {
    let shown: [(&str, &'static [usize], Option<f32>); 8] = [
        ("Nothing chosen", &[], None),
        ("A folder", &[0], None),
        ("A folder in it", &[0, 0], None),
        ("A file in it", &[0, 1], None),
        ("An empty folder", &[2], None),
        ("A long name", &[3], None),
        ("Rows as high as a list's", &[0], Some(0.)),
        ("Higher rows", &[0], Some(31.)),
    ];
    let panels = shown.map(|(name, path, row_height)| (name, panel(path, row_height, window, cx)));
    Content::new(move |_, cx| {
        let specimen = |(name, panel): &(&'static str, Entity<FinderPanel>), cx: &App| -> Specimen {
            let element = div().w(px(SIZE.width)).h(px(SIZE.height)).child(panel.clone());
            // The last list with something chosen has the focus.
            let mut last = panel.clone();
            while let Some(child) = last.read(cx).child().filter(|child| child.read(cx).selected(cx).is_some()).cloned() {
                last = child;
            }
            match *name {
                "A folder" | "A file in it" => focusable(*name, element).focused_by(last.focus_handle(cx)),
                // The rest of the row is in a hint of its own.
                "A long name" => hovered(*name, element).mouse_at(60., 75.),
                _ => still(*name, element),
            }
        };
        vec![section("Lists side by side", panels.iter().map(|panel| specimen(panel, cx)).collect()).note(
            "Each list shows what is in the item chosen in the one before. The left and right arrow keys go between them, typing \
             filters a list, and Enter or a double click opens an item. A right click shows a menu.",
        )]
    })
}
