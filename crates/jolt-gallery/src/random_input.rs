//! Any mouse and keyboard input on the pages: nothing panics. `ITERATIONS=500 cargo test -p jolt-gallery random_input` tries more,
//! `SEED` one of them again.

use std::rc::Rc;

use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext, px, size};
use jolt_ui::pipette::PipetteScreen;
use jolt_ui::random_input::{NoScreen, RandomInput};
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

use crate::gallery::Gallery;
use crate::pages::PAGES;
use crate::specimen::Specimens;

#[gpui::test(iterations = 10)]
fn does_not_panic(cx: &mut TestAppContext, mut random: StdRng) {
    cx.update(|cx| {
        jolt_ui::init(["Islands Dark", "Islands Light"].choose(&mut random).expect("a theme"), cx).expect("the theme");
        crate::actions::init(cx);
        jolt_ui::clipboard::keep_private(Some("pasted\n  text".into()), cx);
        cx.set_global(PipetteScreen(Rc::new(NoScreen)));
        cx.set_global(Specimens::recorded());
    });
    let page = PAGES.choose(&mut random).expect("a page");
    let gallery: AnyWindowHandle = cx.add_window(|window, cx| Gallery::new(page, false, window, cx)).into();
    VisualTestContext::from_window(gallery, cx).simulate_resize(size(px(1300.), px(2600.)));
    cx.run_until_parked_with_frame();
    let input = RandomInput {
        what: format!("page {}", page.id),
        steps: 60,
        // Right of the list of pages.
        left: px(230.),
        places: |cx| cx.global::<Specimens>().placed().into_iter().map(|specimen| specimen.bounds).collect(),
        widths: 300. ..1700.,
        heights: &[200., 700., 2600.],
        actions: Vec::new(),
    };
    input.run(gallery, cx, &mut random);
}
