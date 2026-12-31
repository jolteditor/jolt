//! Any actions, typing and mouse input, in texts of several languages: nothing panics, the carets stay inside of the text, and Undo
//! gets back to where it started. `ITERATIONS=500 cargo test -p jolt-editor random_input` tries more, `SEED` one of them again.

use std::time::Duration;

use gpui::{Modifiers, MouseDownEvent, MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, size};
use rand::rngs::StdRng;
use rand::seq::IndexedRandom;
use rand::{Rng, SeedableRng as _};

use super::*;

const STEPS: usize = 150;

const TEXTS: &[(&str, &str)] = &[
    ("a.txt", ""),
    ("a.txt", "one two. Three!\n\n\nFour"),
    ("a.txt", "é😀 日本\u{301}\n\t😀"),
    ("a.txt", "one\r\ntwo\n  three\r\n\r\nfour\rfive\r\n"),
    ("a.rs", "fn f() {\r\n    a();\n    b();\r\n}\r\n"),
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

/// What a file's owner puts into an editor, anew after each edit: bookmarks, changed lines, marks, problems, gaps and folds.
fn decorate(editor: &mut Editor, seed: u64, cx: &mut Context<Editor>) {
    use crate::line_status::LineStatusRange;
    use crate::markup::{GutterIcon, RangeHighlighter, TargetArea};
    use crate::{Diagnostic, GutterBookmark, LineGap, Severity};

    let mut random = StdRng::seed_from_u64(seed);
    let random = &mut random;
    let (lines, length) = (editor.document.line_count(), editor.document.len_chars());
    let two = |random: &mut StdRng, most: usize| {
        let (one, other) = (random.random_range(0..=most), random.random_range(0..=most));
        one.min(other)..one.max(other)
    };
    if random.random_bool(0.5) {
        let line = |_| GutterBookmark { line: random.random_range(0..lines), sign: None, tooltip: "a bookmark".into() };
        let mut bookmarks: Vec<_> = (0..3).map(line).collect();
        bookmarks.sort_by_key(|bookmark| bookmark.line);
        bookmarks.dedup_by_key(|bookmark| bookmark.line);
        editor.set_bookmarks(bookmarks, cx);
    }
    if random.random_bool(0.5) {
        let (own, before) = (two(random, lines), two(random, 20));
        let range = LineStatusRange { line1: own.start, line2: own.end, vcs_line1: before.start, vcs_line2: before.end };
        editor.set_line_status(Some(vec![range.into()]), cx);
    }
    if random.random_bool(0.5) {
        let color = Some(gpui::red());
        let in_lines = two(random, lines);
        let mut marked = RangeHighlighter::new(TargetArea::Lines { start_line: in_lines.start, end_line: in_lines.end }, 1);
        (marked.background, marked.stripe_color) = (color, color);
        let line = random.random_range(0..lines);
        let mut icon = RangeHighlighter::new(TargetArea::Lines { start_line: line, end_line: line + 1 }, 2);
        let path = "expui/general/add.svg".into();
        icon.gutter_icon = Some(GutterIcon { path, size: 16., tooltip: None, on_click: Rc::new(|_, _| {}), unported: false });
        let found = two(random, length);
        let mut exact = RangeHighlighter::new(TargetArea::Exact { start: found.start, end: found.end }, 3);
        (exact.background, exact.stripe_color) = (color, color);
        editor.set_highlighters(vec![marked, icon, exact], cx);
    }
    if random.random_bool(0.5) {
        let severities = Severity::DESCENDING;
        let problem = |_| Diagnostic {
            range: two(random, length),
            severity: *severities.choose(random).expect("a severity"),
            tag: None,
            tooltip: "a <b>problem</b>".into(),
            message: "a problem".into(),
        };
        let mut problems: Vec<_> = (0..3).map(problem).collect();
        problems.sort_by_key(|problem| problem.range.start);
        editor.set_diagnostics(problems, cx);
    }
    if random.random_bool(0.2) {
        let gap = |_| LineGap { line: random.random_range(0..=lines), rows: random.random_range(1..4), color: None };
        let mut gaps: Vec<_> = (0..2).map(gap).collect();
        gaps.sort_by_key(|gap| gap.line);
        editor.set_line_gaps(&gaps, cx);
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
        document.set_language(jolt_util::machine_path::MachinePath::new(name));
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
    let decorated = Rc::new(std::cell::Cell::new(None));
    cx.update(|_, cx| {
        let decorated = decorated.clone();
        // A language server's copy of the text, which is told lines and columns.
        let mut copy = editor.read(cx).document.rope().clone();
        cx.subscribe(&editor, move |editor, event, cx| {
            if let EditorEvent::DocumentChanged(change) = event {
                let end_of = |line: usize| copy.line(line).chars().take_while(|char| !matches!(char, '\n' | '\r')).count();
                let place = |at: usize| {
                    let line = copy.char_to_line(at);
                    copy.line_to_char(line) + (at - copy.line_to_char(line)).min(end_of(line))
                };
                assert_eq!(place(change.range.start)..place(change.range.end), change.range, "half a line break");
                copy.remove(change.range.clone());
                copy.insert(change.range.start, &change.text);
            }
            if let (EditorEvent::DocumentChanged(_), Some(seed)) = (event, decorated.get()) {
                editor.update(cx, |editor, cx| decorate(editor, seed, cx));
            }
        })
        .detach();
    });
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
                cx.simulate_event(ScrollEvent { position: at, delta: ScrollDelta::Pixels(to - at), modifiers, ..Default::default() });
            }
            95 => {
                let size = size(at.x + px(80.), at.y + px(40.));
                steps.0.push(format!("resizes to {size:?}"));
                cx.simulate_resize(size);
            }
            // What the popups of the main window do.
            96 => {
                let number = random.random_range(0..usize::MAX);
                steps.0.push(format!("surrounds or unwraps by {number}"));
                editor.update_in(cx, |editor, _, cx| {
                    let (surroundings, unwrappings) = (editor.surroundings(cx), editor.unwrappings());
                    let templates = editor.templates_around(cx);
                    editor.template_of_selection();
                    let of_all = number % (surroundings.len() + unwrappings.len() + templates.len() + 1);
                    if let Some(with) = surroundings.get(of_all) {
                        editor.surrounded(with);
                        editor.surround(with, cx);
                    } else if let Some(of) = unwrappings.get(of_all - surroundings.len()) {
                        editor.show_unwrapping(Some(of), cx);
                        editor.unwrap(of, cx);
                    } else if let Some(template) = templates.get(of_all - surroundings.len() - unwrappings.len()) {
                        editor.surround_with_template(template, cx);
                    } else {
                        editor.forget_surroundings(cx);
                    }
                });
            }
            97 => {
                let seed = random.random();
                steps.0.push(format!("decorates by {seed}"));
                decorated.set(Some(seed));
                editor.update_in(cx, |editor, _, cx| decorate(editor, seed, cx));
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
