//! Any actions, typing and mouse input, in texts of several languages: nothing panics, the carets stay inside of the text, and Undo
//! gets back to where it started. `ITERATIONS=500 cargo test -p jolt-editor random_input` tries more, `SEED` one of them again.

use std::time::Duration;

use gpui::{Modifiers, MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, size};
use rand::Rng;
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;

use super::*;

const STEPS: usize = 150;

const TEXTS: &[(&str, &str)] = &[
    ("a.txt", ""),
    ("a.txt", "one two. Three!\n\n\nFour"),
    ("a.txt", "é😀 日本\u{301}\n\t😀"),
    ("a.rs", "/* a\n\t*/ let x = {"),
    ("a.rs", "fn f() {\n    a(1, \"b\");\n\n    if x {\n    }\n}\n"),
    ("a.py", "if a:\n    b()\n\n\ndef c(:\n"),
    ("a.html", "<p a=\"1\"><b>x</p>\n"),
    ("a.json", "{\"a\": [1,\n2]}"),
    ("a.java", "class A {\n  int a, b;\n}\n"),
    ("a.md", "# a\n\n- b `c\n  - d\n"),
    ("a.toml", "[a]\nb = 'c'\n"),
    ("a.js", "f(() => {\n  g(`${a}`)\n})"),
    ("a.c", "#if A\nint a[] = {1};\n#endif"),
];

const TYPED: &[&str] = &[
    "x", "foo", "é", "日本", "😀", "e\u{301}", "\u{202e}", "{", "}", "(", ")", "[", "]", "\"", "'", "`", "<", ">", "/", "//", "*", "#",
    "\\", ";", ",", "-", "&", " ", "if ",
];

/// What was done, told if it ends in a panic.
#[derive(Default)]
struct Steps(Vec<String>);

impl Drop for Steps {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", self.0.join("\n"));
        }
    }
}

#[gpui::test(iterations = 12)]
fn leaves_a_sound_editor(cx: &mut TestAppContext, mut random: StdRng) {
    cx.update(|cx| {
        jolt_ui::init(["Islands Dark", "Islands Light"].choose(&mut random).expect("a theme"), cx).expect("the theme");
        jolt_ui::clipboard::keep_private(Some("pasted\n  text".into()), cx);
    });
    let (name, text) = TEXTS.choose(&mut random).expect("a text");
    let text = text.repeat(*[1, 1, 12].choose(&mut random).expect("a number"));
    let kind = *["", "", "", "", "", "", "", "", "a viewer", "one line"].choose(&mut random).expect("a kind");
    let text = if kind == "one line" { text.replace('\n', " ") } else { text };
    let mut steps = Steps(vec![format!("{name} {kind} {text:?}")]);
    let (editor, mut own) = cx.add_window_view(|window, cx| {
        let mut document = Document::from_text(&text);
        document.set_language(std::path::Path::new(name));
        document.parse(None);
        let mut editor = Editor::new(Arc::new(document), window, cx);
        match kind {
            "a viewer" => editor.set_viewer(true, cx),
            "one line" => editor.set_one_line(cx),
            _ => {}
        }
        editor
    });
    let cx: &mut VisualTestContext = &mut own;
    cx.simulate_resize(size(px(500.), px(300.)));
    cx.update(|window, cx| {
        window.activate_window();
        window.focus(&editor.read(cx).focus_handle.clone(), cx);
    });
    cx.run_until_parked_with_frame();
    for _ in 0..STEPS {
        let mut place = || point(px(random.random_range(0..500) as f32), px(random.random_range(0..300) as f32));
        let (at, to) = (place(), place());
        let modifiers = match random.random_range(0..8) {
            0 => Modifiers::shift(),
            1 => Modifiers::alt(),
            2 => Modifiers { alt: true, shift: true, ..Default::default() },
            3 => Modifiers { alt: true, shift: true, platform: true, ..Default::default() },
            _ => Modifiers::none(),
        };
        let down = |click_count| MouseDownEvent { button: MouseButton::Left, position: at, modifiers, click_count, first_mouse: false };
        let up = |position, click_count| MouseUpEvent { button: MouseButton::Left, position, modifiers, click_count };
        match random.random_range(0..100) {
            0..60 => {
                let id = *ACTIONS.choose(&mut random).expect("an action");
                steps.0.push(id.to_owned());
                editor.update_in(cx, |editor, window, cx| editor.perform(&PerformAction { id: id.into() }, window, cx));
            }
            60..80 => {
                let typed = *TYPED.choose(&mut random).expect("a text");
                steps.0.push(format!("types {typed:?}"));
                editor.update_in(cx, |editor, window, cx| editor.type_text(typed, window, cx));
            }
            80..88 => {
                let count = random.random_range(1..4);
                steps.0.push(format!("clicks {count} times at {at:?} with {modifiers:?}"));
                for click in 1..=count {
                    cx.simulate_event(down(click));
                    cx.simulate_event(up(at, click));
                }
            }
            88..93 => {
                steps.0.push(format!("drags from {at:?} to {to:?} with {modifiers:?}"));
                cx.simulate_event(down(1));
                cx.simulate_mouse_move(at + (to - at) * 0.5, Some(MouseButton::Left), modifiers);
                cx.simulate_mouse_move(to, Some(MouseButton::Left), modifiers);
                cx.simulate_event(up(to, 1));
            }
            93..95 => {
                steps.0.push(format!("scrolls by {:?}", to - at));
                cx.simulate_event(ScrollWheelEvent { position: at, delta: ScrollDelta::Pixels(to - at), modifiers, ..Default::default() });
            }
            95..97 => {
                let size = size(at.x + px(80.), at.y + px(40.));
                steps.0.push(format!("resizes to {size:?}"));
                cx.simulate_resize(size);
            }
            _ => {
                steps.0.push("waits".to_owned());
                cx.advance_clock(Duration::from_millis(700));
            }
        }
        cx.run_until_parked_with_frame();
        editor.update_in(cx, |editor, window, cx| {
            let length = editor.document.len_chars();
            let carets = editor.perform_all(&[], window, cx);
            assert!(carets.iter().flatten().all(|at| *at <= length), "{carets:?} in {length} characters");
            assert!(kind != "a viewer" || editor.text() == text, "a viewer's text has changed");
        });
    }
    let undone = editor.update_in(cx, |editor, window, cx| {
        for _ in 0..STEPS * 6 {
            editor.perform(&PerformAction { id: "$Undo".into() }, window, cx);
        }
        editor.text()
    });
    assert_eq!(undone, text, "after Undo");
}
