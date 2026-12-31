//! Any mouse and keyboard input on the settings pages: nothing panics. `ITERATIONS=500 cargo test -p jolt-settings random_input` tries
//! more, `SEED` one of them again.

use std::rc::Rc;

use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext, px, size};
use jolt_ui::pipette::PipetteScreen;
use jolt_ui::random_input::{NoScreen, RandomInput};
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

use crate::dialog::SettingsDialog;
use crate::registry::{SettingsNode, build_tree, bundles};

fn ids(nodes: &[SettingsNode], into: &mut Vec<&'static str>) {
    for node in nodes {
        into.push(node.id);
        ids(&node.children, into);
    }
}

#[gpui::test(iterations = 10)]
fn does_not_panic(cx: &mut TestAppContext, mut random: StdRng) {
    let folder = tempfile::tempdir().expect("a folder");
    let project = folder.path().join("project");
    std::fs::create_dir(&project).expect("a project");
    crate::storage::use_test_folder(folder.path().join("settings"));
    cx.update(|cx| {
        jolt_ui::init(["Islands Dark", "Islands Light"].choose(&mut random).expect("a theme"), cx).expect("the theme");
        jolt_ui::clipboard::keep_private(Some("pasted\n  text".into()), cx);
        cx.set_global(PipetteScreen(Rc::new(NoScreen)));
        crate::dialog::bind_keys(cx);
        crate::storage::load(cx);
        cx.set_global(crate::ProjectRoot(Some(project.into())));
    });
    let mut pages = Vec::new();
    ids(&build_tree(&bundles()), &mut pages);
    let page = *pages.choose(&mut random).expect("a page");
    let dialog = cx.add_window(|window, cx| {
        let mut dialog = SettingsDialog::new(None, false, window, cx);
        dialog.select(page, cx);
        dialog
    });
    let dialog: AnyWindowHandle = dialog.into();
    VisualTestContext::from_window(dialog, cx).simulate_resize(size(px(1000.), px(750.)));
    cx.run_until_parked_with_frame();
    let input = RandomInput {
        what: format!("page {page}"),
        steps: 60,
        left: px(0.),
        places: |_| Vec::new(),
        widths: 500. ..1400.,
        heights: &[300., 700., 1200.],
        actions: Vec::new(),
    };
    input.run(dialog, cx, &mut random);
}
