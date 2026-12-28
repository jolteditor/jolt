//! Lists side by side.

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Entity, Focusable as _, SharedString, Task, Window, div, px};
use jolt_ui::finder_panel::{FinderItem, FinderPanel, FinderPart, FinderSource};

use super::CenteredText;
use crate::gallery::{Content, say};
use crate::specimen::{Specimen, focusable, hovered, opened, section, still};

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

/// How high the rows of folders and of files are, where they aren't the usual height.
type Heights = Option<[f32; 2]>;

/// The folder at a path.
struct Folder(SharedString, Heights);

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
        FinderPart::Component(cx.new(|_| CenteredText(item.text.clone(), false)).into(), 0.)
    }

    fn row_height(&self, _: &App) -> Option<f32> {
        self.1.map(|[folder, _]| folder)
    }

    fn item_height(&self, item: &FinderItem, _: &App) -> Option<f32> {
        self.1.map(|[folder, file]| if item.has_children { folder } else { file })
    }

    fn edit(&self, item: &FinderItem, _: &mut Window, cx: &mut App) {
        say(format!("Opened {}", item.text), cx);
    }
}

/// A panel with an item chosen in each of its first lists.
fn panel(path: &'static [usize], heights: Heights, window: &mut Window, cx: &mut App) -> Entity<FinderPanel> {
    let panel = cx.new(|cx| FinderPanel::new(Rc::new(Folder("".into(), heights)), window, cx));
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
    let shown: [(&str, &'static [usize], Heights); 9] = [
        ("Nothing chosen", &[], None),
        ("A folder", &[0], None),
        ("A folder in it", &[0, 0], None),
        ("A file in it", &[0, 1], None),
        ("An empty folder", &[2], None),
        ("A long name", &[3], None),
        ("Rows as high as a list's", &[0], Some([0.; 2])),
        ("Higher rows", &[0], Some([31.; 2])),
        ("Rows of several heights", &[0], Some([31., 47.])),
    ];
    let panels = shown.map(|(name, path, heights)| (name, panel(path, heights, window, cx)));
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
        let (_, with_menu) = panels.iter().find(|(name, _)| *name == "A folder").expect("it is there").clone();
        let menu = opened("The menu", move |bounds, window, cx| {
            with_menu.update(cx, |panel, cx| panel.show_menu(bounds.bottom_left(), window, cx));
        });
        let specimens = panels.iter().map(|panel| specimen(panel, cx)).chain([menu]).collect();
        vec![section("Lists side by side", specimens).note(
            "Each list shows what is in the item chosen in the one before. The left and right arrow keys go between them, typing \
             filters a list, and Enter or a double click opens an item. A right click shows a menu.",
        )]
    })
}
